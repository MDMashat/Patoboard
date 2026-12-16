//! The project's files for the AI: listing them, getting their text, and keyword search.
//!
//! Text comes from code, Markdown and text files as they are, and from PDFs through
//! `pdf-extract`. It is cut into passages and kept in `.pboard/index/index.json`, keyed by
//! each file's size and modification time, so only changed files are read again.
//! Search ranks passages with BM25. Words are normalized so Arabic matches with or without
//! diacritics and with any form of alef, and English case doesn't matter.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::{files, util};

/// Folders never listed: Patoboard's own data, version control, dependencies, builds.
const SKIP_DIRS: &[&str] = &[".pboard", ".board", ".git", "node_modules", "target", ".venv", "venv", "__pycache__", "dist", "build", ".next", "Pods", "DerivedData"];
const MAX_FILES: usize = 5000;
/// Files bigger than this are listed but not read for search.
const MAX_INDEX_BYTES: u64 = 20 * 1024 * 1024;
/// Text kept per file at most (a long book is searchable by its first part).
const MAX_TEXT_CHARS: usize = 400_000;
const PASSAGE_CHARS: usize = 900;

#[derive(Clone, Debug, Serialize)]
pub struct Listed {
    pub rel: String,
    pub name: String,
    pub kind: &'static str,
    pub size: u64,
}

/// Every file in the project (relative paths), skipping hidden and generated folders.
pub fn list(root: &Path) -> Vec<Listed> {
    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    out.sort_by(|a, b| a.rel.to_lowercase().cmp(&b.rel.to_lowercase()));
    out
}

fn walk(root: &Path, dir: &Path, depth: u32, out: &mut Vec<Listed>) {
    if depth > 12 || out.len() >= MAX_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.ends_with(".tmp") || name.ends_with(".part") {
            continue;
        }
        let Ok(ft) = e.file_type() else { continue };
        let path = e.path();
        if ft.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) && !name.ends_with(".app") {
                walk(root, &path, depth + 1, out);
            }
        } else if ft.is_file() {
            let Ok(rel) = path.strip_prefix(root) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("").to_lowercase();
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(Listed { rel, name, kind: files::kind_of(&ext), size });
            if out.len() >= MAX_FILES {
                return;
            }
        }
    }
}

/// The text of a file, for the AI: code and text as they are, PDFs extracted.
/// `None` for files without text (images, audio…).
pub fn extract(path: &Path) -> io::Result<Option<String>> {
    let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("").to_lowercase();
    let kind = files::kind_of(&ext);
    let text = match kind {
        "markdown" | "text" | "code" => {
            let bytes = std::fs::read(path)?;
            if bytes.iter().take(4096).any(|&b| b == 0) {
                return Ok(None); // binary after all
            }
            String::from_utf8_lossy(&bytes).to_string()
        }
        "pdf" => {
            let bytes = std::fs::read(path)?;
            // pdf-extract can panic on unusual PDFs; one bad file must not take the app down.
            match std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(&bytes)) {
                Ok(Ok(t)) => tidy_pdf(&t),
                _ => return Ok(Some(String::new())),
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(cut(&text, MAX_TEXT_CHARS)))
}

/// PDF text comes with ragged spacing; this keeps paragraphs and drops the noise.
fn tidy_pdf(t: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in t.lines() {
        let l = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() {
            blank += 1;
            continue;
        }
        if blank > 0 && !out.is_empty() {
            out.push_str("\n\n");
        } else if !out.is_empty() {
            out.push('\n');
        }
        blank = 0;
        out.push_str(&l);
    }
    out
}

/// At most `max` characters, cut at a character boundary.
pub fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => text[..i].to_string(),
        None => text.to_string(),
    }
}

/// Lowercases, removes Arabic diacritics and tatweel, unifies alef/yeh/teh marbuta forms.
pub fn normalize(word: &str) -> String {
    word.chars()
        .filter(|c| !('\u{064B}'..='\u{065F}').contains(c) && *c != '\u{0670}' && *c != '\u{0640}')
        .map(|c| match c {
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ى' => 'ي',
            'ة' => 'ه',
            'ؤ' => 'و',
            'ئ' => 'ي',
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// Words of a text, normalized; very short and very common words are left out.
pub fn words(text: &str) -> Vec<String> {
    const STOP: &[&str] = &["the", "and", "for", "are", "with", "this", "that", "from", "you", "was", "not", "but", "have", "has", "its", "into", "will", "can",
        "في", "من", "علي", "الي", "عن", "ان", "هذا", "هذه", "التي", "الذي", "مع", "او", "ما", "لا", "كان"];
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(normalize)
        .filter(|w| !STOP.contains(&w.as_str()))
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Passage {
    /// 1-based passage number in the file.
    n: usize,
    text: String,
    /// Normalized word counts.
    tf: HashMap<String, u32>,
    len: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Doc {
    size: u64,
    modified: u64,
    passages: Vec<Passage>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Index {
    docs: HashMap<String, Doc>,
}

/// Cuts text into passages of about `PASSAGE_CHARS`, at paragraph or line ends.
fn passages(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for para in text.split("\n\n").flat_map(|p| {
        // Very long paragraphs (code, PDFs without breaks) are cut at line ends.
        if p.chars().count() > PASSAGE_CHARS * 2 { p.lines().map(String::from).collect::<Vec<_>>() } else { vec![p.to_string()] }
    }) {
        if !cur.is_empty() && cur.chars().count() + para.chars().count() > PASSAGE_CHARS {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push_str("\n\n");
        }
        cur.push_str(&para);
        while cur.chars().count() > PASSAGE_CHARS * 2 {
            let head = cut(&cur, PASSAGE_CHARS);
            cur = cur[head.len()..].to_string();
            out.push(head);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn stamp(path: &Path) -> (u64, u64) {
    let m = std::fs::metadata(path).ok();
    let size = m.as_ref().map(|m| m.len()).unwrap_or(0);
    let modified = m
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    (size, modified)
}

#[derive(Clone, Debug, Serialize)]
pub struct Hit {
    pub rel: String,
    pub passage: usize,
    pub score: f32,
    pub text: String,
}

impl Index {
    fn file(root: &Path) -> PathBuf {
        root.join(".pboard/index/index.json")
    }

    pub fn load(root: &Path) -> Self {
        util::read_json(&Self::file(root)).ok().flatten().unwrap_or_default()
    }

    /// Brings the index up to date with the folder: reads new and changed files,
    /// forgets deleted ones. Returns how many files were (re)read.
    pub fn refresh(&mut self, root: &Path) -> usize {
        let listed = list(root);
        let mut read = 0;
        let keep: std::collections::HashSet<&str> = listed.iter().map(|l| l.rel.as_str()).collect();
        self.docs.retain(|rel, _| keep.contains(rel.as_str()));
        for l in &listed {
            if !matches!(l.kind, "markdown" | "text" | "code" | "pdf") || l.size > MAX_INDEX_BYTES {
                continue;
            }
            let path = root.join(&l.rel);
            let (size, modified) = stamp(&path);
            if self.docs.get(&l.rel).is_some_and(|d| d.size == size && d.modified == modified) {
                continue;
            }
            let text = extract(&path).ok().flatten().unwrap_or_default();
            let ps = passages(&text)
                .into_iter()
                .enumerate()
                .map(|(i, t)| {
                    let ws = words(&t);
                    let mut tf = HashMap::new();
                    for w in &ws {
                        *tf.entry(w.clone()).or_insert(0) += 1;
                    }
                    Passage { n: i + 1, len: ws.len() as u32, text: t, tf }
                })
                .collect();
            self.docs.insert(l.rel.clone(), Doc { size, modified, passages: ps });
            read += 1;
        }
        read
    }

    pub fn save(&self, root: &Path) -> io::Result<()> {
        // Compact JSON: the index can be large.
        let text = serde_json::to_string(self).map_err(io::Error::other)?;
        util::write_atomic(&Self::file(root), text.as_bytes())
    }

    /// The best passages for a query (BM25). A file's name also counts as a match.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Hit> {
        let q = words(query);
        if q.is_empty() {
            return Vec::new();
        }
        let all: Vec<(&String, &Passage)> = self.docs.iter().flat_map(|(rel, d)| d.passages.iter().map(move |p| (rel, p))).collect();
        let n = all.len().max(1) as f32;
        let avg = all.iter().map(|(_, p)| p.len as f32).sum::<f32>() / n;
        let df = |w: &str| all.iter().filter(|(_, p)| p.tf.contains_key(w)).count() as f32;
        let idf: Vec<f32> = q.iter().map(|w| ((n - df(w) + 0.5) / (df(w) + 0.5) + 1.0).ln()).collect();
        let (k1, b) = (1.2f32, 0.75f32);
        let mut hits: Vec<Hit> = all
            .iter()
            .filter_map(|(rel, p)| {
                let name = normalize(rel);
                let mut score = 0.0;
                for (w, idf) in q.iter().zip(&idf) {
                    let f = *p.tf.get(w).unwrap_or(&0) as f32;
                    if f > 0.0 {
                        score += idf * f * (k1 + 1.0) / (f + k1 * (1.0 - b + b * p.len as f32 / avg.max(1.0)));
                    }
                    if name.contains(w.as_str()) {
                        score += 0.5 * idf;
                    }
                }
                (score > 0.0).then(|| Hit { rel: (*rel).clone(), passage: p.n, score, text: p.text.clone() })
            })
            .collect();
        hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        // Not more than two passages from one file, so results cover several files.
        let mut per: HashMap<String, usize> = HashMap::new();
        hits.retain(|h| {
            let c = per.entry(h.rel.clone()).or_insert(0);
            *c += 1;
            *c <= 2
        });
        hits.truncate(limit);
        hits
    }

    #[cfg(test)]
    pub fn files(&self) -> usize {
        self.docs.len()
    }
}

/// Finds the file a mention or a tool call means: an exact project path, else a unique
/// file name (case doesn't matter), else a unique path ending.
pub fn find_file<'a>(listed: &'a [Listed], reference: &str) -> Result<&'a Listed, String> {
    let r = reference.trim().trim_start_matches('@').trim_matches('"').trim_start_matches("./");
    if let Some(l) = listed.iter().find(|l| l.rel == r) {
        return Ok(l);
    }
    let low = r.to_lowercase();
    let by_name: Vec<_> = listed.iter().filter(|l| l.name.to_lowercase() == low).collect();
    if by_name.len() == 1 {
        return Ok(by_name[0]);
    }
    let by_end: Vec<_> = listed.iter().filter(|l| l.rel.to_lowercase().ends_with(&low)).collect();
    match (by_name.len(), by_end.len()) {
        (_, 1) => Ok(by_end[0]),
        (0, 0) => Err(format!("There is no file \"{r}\" in the project.")),
        _ => Err(format!(
            "Several files match \"{r}\": {}.",
            by_end.iter().take(5).map(|l| l.rel.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// The `@mentions` in a message: `@spec.pdf`, `@notes/pricing.md` or `@"my file.pdf"`.
pub fn mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // An @ at the start or after a space or bracket (not inside an e-mail address).
        if chars[i] == '@' && (i == 0 || chars[i - 1].is_whitespace() || "([{\"'".contains(chars[i - 1])) {
            let (start, quoted) = if chars.get(i + 1) == Some(&'"') { (i + 2, true) } else { (i + 1, false) };
            let mut j = start;
            while j < chars.len() && (if quoted { chars[j] != '"' } else { !chars[j].is_whitespace() }) {
                j += 1;
            }
            let mut m: String = chars[start..j].iter().collect();
            if !quoted {
                m = m.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"', '،', '؟']).to_string();
            }
            if !m.is_empty() && !out.contains(&m) {
                out.push(m);
            }
            i = j + 1;
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let root = std::env::temp_dir().join(format!("patoboard-index-{}", util::short_id()));
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::create_dir_all(root.join(".pboard")).unwrap();
        std::fs::write(root.join("notes/pricing.md"), "# Pricing\n\nThe Pro plan costs 12 dollars a month.\n\nStudents get a discount.").unwrap();
        std::fs::write(root.join("api.rs"), "fn verify_email(token: &str) -> bool { token.len() == 32 }").unwrap();
        std::fs::write(root.join("ar.md"), "رابط التحقق ينتهي بعد أربع وعشرين ساعة.").unwrap();
        std::fs::write(root.join("node_modules/x/big.js"), "ignored").unwrap();
        std::fs::write(root.join(".pboard/secret.md"), "ignored").unwrap();
        std::fs::write(root.join("logo.png"), [0u8, 1, 2]).unwrap();
        root
    }

    #[test]
    fn lists_files_without_generated_folders() {
        let root = folder();
        let rels: Vec<_> = list(&root).into_iter().map(|l| l.rel).collect();
        assert_eq!(rels, vec!["api.rs", "ar.md", "logo.png", "notes/pricing.md"]);
    }

    #[test]
    fn searches_english_and_arabic() {
        let root = folder();
        let mut idx = Index::default();
        assert_eq!(idx.refresh(&root), 3);
        assert_eq!(idx.refresh(&root), 0, "unchanged files are not read again");
        let hits = idx.search("how much does the pro plan cost", 5);
        assert_eq!(hits[0].rel, "notes/pricing.md");
        // Hamza on the alef, and no diacritics, still match.
        let hits = idx.search("أربع ساعة التحقق", 5);
        assert_eq!(hits[0].rel, "ar.md");
        assert_eq!(idx.search("verify_email", 5)[0].rel, "api.rs");
        assert!(idx.search("zebra", 5).is_empty());
        idx.save(&root).unwrap();
        assert_eq!(Index::load(&root).files(), 3);
        std::fs::remove_file(root.join("api.rs")).unwrap();
        idx.refresh(&root);
        assert_eq!(idx.files(), 2, "deleted files are forgotten");
    }

    #[test]
    fn finds_mentions_and_files() {
        assert_eq!(mentions("the file @spec.pdf is not correct, see @notes/pricing.md."), vec!["spec.pdf", "notes/pricing.md"]);
        assert_eq!(mentions("ask me@example.com"), Vec::<String>::new());
        assert_eq!(mentions("check @\"my plan.pdf\" please"), vec!["my plan.pdf"]);
        assert_eq!(mentions("ملف @spec.pdf، شكرا"), vec!["spec.pdf"]);
        let root = folder();
        let l = list(&root);
        assert_eq!(find_file(&l, "pricing.md").unwrap().rel, "notes/pricing.md");
        assert_eq!(find_file(&l, "@notes/pricing.md").unwrap().rel, "notes/pricing.md");
        assert!(find_file(&l, "nope.md").is_err());
    }

    #[test]
    fn normalizes_arabic() {
        assert_eq!(normalize("أَرْبَع"), "اربع");
        assert_eq!(normalize("مدرسة"), "مدرسه");
        assert_eq!(normalize("Verify"), "verify");
    }

    /// Reads a real PDF from this Mac, if there is one: `PATOBOARD_TEST_PDF=… cargo test pdf -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn reads_a_real_pdf() {
        let path = std::env::var("PATOBOARD_TEST_PDF").expect("PATOBOARD_TEST_PDF");
        let t = std::time::Instant::now();
        let text = extract(Path::new(&path)).unwrap().unwrap();
        eprintln!("{} chars in {:?}\n{}", text.chars().count(), t.elapsed(), cut(&text, 600));
        assert!(!text.trim().is_empty());
    }
}
