//! The user's files inside a project folder: putting them on the board, reading them for
//! previews, and Markdown notes. Every path from the UI is relative to the project folder
//! and is checked so it can never point outside it (or into `.pboard/`).

use std::io;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::util;

/// Biggest text file the preview reads (bigger files show their size and "Open").
pub const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct FileInfo {
    /// Path relative to the project folder, with `/` separators.
    pub rel: String,
    pub name: String,
    /// "pdf", "image", "markdown", "code", "text", "audio", "video" or "other".
    pub kind: &'static str,
    pub ext: String,
    pub exists: bool,
    pub size: u64,
    /// Absolute path, for the webview's asset URLs and "Open with default app".
    pub abs: String,
}

pub fn kind_of(ext: &str) -> &'static str {
    match ext {
        "pdf" => "pdf",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "heic" | "tif" | "tiff" => "image",
        "md" | "markdown" => "markdown",
        "txt" | "log" | "csv" | "tsv" => "text",
        "rs" | "js" | "mjs" | "ts" | "tsx" | "jsx" | "py" | "rb" | "go" | "java" | "kt" | "swift" | "c" | "h"
        | "cpp" | "hpp" | "cc" | "cs" | "php" | "sh" | "zsh" | "bash" | "sql" | "html" | "css" | "scss"
        | "json" | "yaml" | "yml" | "toml" | "xml" | "ini" | "lua" | "dart" | "r" | "m" | "vue" | "svelte" => "code",
        "mp3" | "wav" | "m4a" | "aac" | "ogg" | "flac" => "audio",
        "mp4" | "mov" | "m4v" | "webm" => "video",
        _ => "other",
    }
}

fn ext_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Turns a project-relative path from the UI into an absolute path inside the project.
/// Rejects absolute paths, `..`, and anything in `.pboard/`.
pub fn resolve(root: &Path, rel: &str) -> io::Result<PathBuf> {
    let rel_path = Path::new(rel);
    let mut out = root.to_path_buf();
    let mut first = true;
    for comp in rel_path.components() {
        match comp {
            Component::Normal(c) => {
                if first && c == ".pboard" {
                    return Err(bad("Patoboard's own folder can't be used here"));
                }
                out.push(c);
                first = false;
            }
            Component::CurDir => {}
            _ => return Err(bad("The path must stay inside the project folder")),
        }
    }
    if first {
        return Err(bad("Empty path"));
    }
    // A symlink inside the project could still point elsewhere.
    if let Ok(real) = out.canonicalize() {
        if !real.starts_with(root) {
            return Err(bad("The path must stay inside the project folder"));
        }
    }
    Ok(out)
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

fn rel_string(root: &Path, abs: &Path) -> Option<String> {
    let rel = abs.strip_prefix(root).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if parts.is_empty() || parts[0] == ".pboard" {
        return None;
    }
    Some(parts.join("/"))
}

pub fn info(root: &Path, rel: &str) -> io::Result<FileInfo> {
    let abs = resolve(root, rel)?;
    let meta = std::fs::metadata(&abs).ok();
    let ext = ext_of(&abs);
    Ok(FileInfo {
        rel: rel.to_string(),
        name: abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        kind: kind_of(&ext),
        ext,
        exists: meta.as_ref().is_some_and(|m| m.is_file()),
        size: meta.map(|m| m.len()).unwrap_or(0),
        abs: abs.display().to_string(),
    })
}

/// Makes dropped or picked files part of the project. A file already inside the folder is
/// linked where it is; a file from elsewhere is copied into the folder (never moved).
pub fn bring_in(root: &Path, sources: &[PathBuf]) -> io::Result<Vec<FileInfo>> {
    let mut out = Vec::new();
    for src in sources {
        let src = src.canonicalize()?;
        if !src.is_file() {
            continue; // folders are handled by the caller (they become projects)
        }
        let rel = match rel_string(root, &src) {
            Some(rel) => rel,
            None => {
                let name = src.file_name().ok_or_else(|| bad("No file name"))?.to_string_lossy().into_owned();
                let dest = unique_path(root, &name);
                std::fs::copy(&src, &dest)?;
                rel_string(root, &dest).ok_or_else(|| bad("Could not copy the file"))?
            }
        };
        out.push(info(root, &rel)?);
    }
    Ok(out)
}

/// `name`, or `name 2`, `name 3`… so an existing file is never overwritten.
fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..)
        .map(|n| dir.join(format!("{stem} {n}{ext}")))
        .find(|c| !c.exists())
        .expect("some name is free")
}

pub fn read_text(root: &Path, rel: &str) -> io::Result<String> {
    let abs = resolve(root, rel)?;
    let len = std::fs::metadata(&abs)?.len();
    if len > MAX_TEXT_BYTES {
        return Err(bad("This file is too big to preview"));
    }
    let bytes = std::fs::read(&abs)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Saves a note. Only Markdown and plain-text files can be written from the app.
pub fn write_text(root: &Path, rel: &str, text: &str) -> io::Result<()> {
    let abs = resolve(root, rel)?;
    if !matches!(ext_of(&abs).as_str(), "md" | "markdown" | "txt") {
        return Err(bad("Only notes (.md or .txt) can be edited in Patoboard"));
    }
    util::write_atomic(&abs, text.as_bytes())
}

/// Creates `notes/<title>.md` with the title as its heading.
pub fn create_note(root: &Path, title: &str) -> io::Result<FileInfo> {
    let title = title.trim();
    let base = util::slug(title);
    let base = if base.is_empty() { format!("note-{}", util::short_id()) } else { base };
    let dir = root.join("notes");
    std::fs::create_dir_all(&dir)?;
    let path = unique_path(&dir, &format!("{base}.md"));
    std::fs::write(&path, format!("# {title}\n\n"))?;
    info(root, &rel_string(root, &path).ok_or_else(|| bad("Could not create the note"))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("patoboard-files-{}", util::short_id())).join("projectA");
        std::fs::create_dir_all(dir.join(".pboard")).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn paths_stay_inside_the_project() {
        let root = project();
        assert!(resolve(&root, "spec.pdf").is_ok());
        assert!(resolve(&root, "docs/spec.pdf").is_ok());
        assert!(resolve(&root, "../secret.txt").is_err());
        assert!(resolve(&root, "/etc/passwd").is_err());
        assert!(resolve(&root, ".pboard/project.json").is_err());
        assert!(resolve(&root, "").is_err());
    }

    #[test]
    fn files_inside_are_linked_and_outside_are_copied() {
        let root = project();
        std::fs::write(root.join("spec.pdf"), b"%PDF").unwrap();
        let outside = root.parent().unwrap().join("logo.png");
        std::fs::write(&outside, b"png").unwrap();
        std::fs::write(root.join("logo.png"), b"older").unwrap();

        let got = bring_in(&root, &[root.join("spec.pdf"), outside.clone()]).unwrap();
        assert_eq!(got[0].rel, "spec.pdf");
        assert_eq!(got[0].kind, "pdf");
        assert_eq!(got[1].rel, "logo 2.png"); // the existing logo.png is not overwritten
        assert_eq!(got[1].kind, "image");
        assert_eq!(std::fs::read(root.join("logo.png")).unwrap(), b"older");
        assert!(outside.exists()); // copied, not moved
    }

    #[test]
    fn notes_can_be_created_read_and_saved() {
        let root = project();
        let note = create_note(&root, "Pricing ideas").unwrap();
        assert_eq!(note.rel, "notes/pricing-ideas.md");
        assert_eq!(read_text(&root, &note.rel).unwrap(), "# Pricing ideas\n\n");
        write_text(&root, &note.rel, "# Pricing\n\n- free tier").unwrap();
        assert!(read_text(&root, &note.rel).unwrap().contains("free tier"));
        assert_eq!(create_note(&root, "Pricing ideas").unwrap().rel, "notes/pricing-ideas 2.md");

        std::fs::write(root.join("api.rs"), "fn main() {}").unwrap();
        assert!(write_text(&root, "api.rs", "oops").is_err());
        assert!(!info(&root, "missing.pdf").unwrap().exists);
    }
}
