//! AI models: the built-in list of tested models, the models you have, and finding
//! models other apps already downloaded.
//!
//! Models live in one folder for the whole app, `~/Library/Application Support/Patoboard/models/`,
//! listed in `models.json`. A model found elsewhere (Ollama, Atomic Chat, a `.gguf` you picked)
//! is used where it is, never copied.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::util;

/// A tested model from Hugging Face. Size and SHA-256 come from Hugging Face's own file records.
#[derive(Clone, Serialize)]
pub struct CatalogModel {
    pub id: &'static str,
    pub name: &'static str,
    pub repo: &'static str,
    pub file: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    /// The Mac's memory (GB) this model needs to run well.
    pub min_ram_gb: u64,
    pub note: &'static str,
    /// Vision models: the image encoder ("mmproj") file, its size and SHA-256.
    pub mmproj: Option<(&'static str, u64, &'static str)>,
}

impl CatalogModel {
    pub fn url(&self) -> String {
        format!("https://huggingface.co/{}/resolve/main/{}", self.repo, self.file)
    }
}

pub const CATALOG: &[CatalogModel] = &[
    CatalogModel {
        id: "qwen3-4b",
        name: "Qwen3 4B",
        repo: "Qwen/Qwen3-4B-GGUF",
        file: "Qwen3-4B-Q4_K_M.gguf",
        size: 2_497_280_256,
        sha256: "7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5",
        min_ram_gb: 8,
        note: "Fast and small. Good for questions; basic at editing boards.",
        mmproj: None,
    },
    CatalogModel {
        id: "qwen3-8b",
        name: "Qwen3 8B",
        repo: "Qwen/Qwen3-8B-GGUF",
        file: "Qwen3-8B-Q4_K_M.gguf",
        size: 5_027_783_488,
        sha256: "d98cdcbd03e17ce47681435b5150e34c1417f50b5c0019dd560e4882c5745785",
        min_ram_gb: 16,
        note: "The best balance. Answers well in Arabic and English and can edit boards.",
        mmproj: None,
    },
    CatalogModel {
        id: "qwen3-14b",
        name: "Qwen3 14B",
        repo: "Qwen/Qwen3-14B-GGUF",
        file: "Qwen3-14B-Q4_K_M.gguf",
        size: 9_001_752_960,
        sha256: "500a8806e85ee9c83f3ae08420295592451379b4f8cf2d0f41c15dffeb6b81f0",
        min_ram_gb: 32,
        note: "Smartest, slower. For computers with 32 GB of memory or more.",
        mmproj: None,
    },
    CatalogModel {
        id: "qwen25-vl-3b",
        name: "Qwen2.5-VL 3B",
        repo: "ggml-org/Qwen2.5-VL-3B-Instruct-GGUF",
        file: "Qwen2.5-VL-3B-Instruct-Q4_K_M.gguf",
        size: 1_929_901_056,
        sha256: "d02fe9b69ad8cadbbd228e387667af66612c44bed29ffc8eb1e7caf9ac486c12",
        min_ram_gb: 8,
        note: "Sees images: reads screenshots, photos and your board. Small and quick.",
        mmproj: Some(("mmproj-Qwen2.5-VL-3B-Instruct-Q8_0.gguf", 844_757_728, "980c9b2f78c04e6cff93d277ada09e768394f112d75db3b4e9dea8a69f9fb904")),
    },
    CatalogModel {
        id: "qwen25-vl-7b",
        name: "Qwen2.5-VL 7B",
        repo: "ggml-org/Qwen2.5-VL-7B-Instruct-GGUF",
        file: "Qwen2.5-VL-7B-Instruct-Q4_K_M.gguf",
        size: 4_683_072_032,
        sha256: "9258bf05b12686d097ff3b6b18d968ab393649780aa2b3cd67fec43d50554392",
        min_ram_gb: 16,
        note: "Sees images and answers well. Best for reading screenshots and diagrams.",
        mmproj: Some(("mmproj-Qwen2.5-VL-7B-Instruct-Q8_0.gguf", 853_119_712, "2ddb555391bae966e412deab9e07b58afa18bcc06930ba0f1c78a3695ab9e506")),
    },
];

pub fn catalog(id: &str) -> Option<&'static CatalogModel> {
    CATALOG.iter().find(|m| m.id == id)
}

/// The tested model that fits this Mac best.
pub fn recommended(ram_gb: u64) -> &'static CatalogModel {
    CATALOG.iter().filter(|m| m.mmproj.is_none()).rev().find(|m| ram_gb >= m.min_ram_gb).unwrap_or(&CATALOG[0])
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    /// "download", "file", "ollama", "atomic-chat" or "huggingface".
    pub source: String,
    pub size: u64,
    #[serde(default)]
    pub catalog: Option<String>,
    pub added: u64,
    /// For vision models: the image encoder file next to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mmproj: Option<PathBuf>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelsFile {
    pub models: Vec<Model>,
    pub default: Option<String>,
    /// The model that looks at pictures for a main model that can't: a model id, "off",
    /// or none for automatic (the first model that can see).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vision: Option<String>,
}

pub struct Models {
    pub dir: PathBuf,
    pub data: ModelsFile,
}

impl Models {
    /// `dir` is the app's data folder; models go in its `models/` folder.
    pub fn load(app_dir: &Path) -> io::Result<Self> {
        let dir = app_dir.join("models");
        std::fs::create_dir_all(&dir)?;
        let data = util::read_json(&app_dir.join("models.json"))?.unwrap_or_default();
        Ok(Self { dir, data })
    }

    fn file(&self) -> PathBuf {
        self.dir.parent().unwrap_or(&self.dir).join("models.json")
    }

    pub fn save(&self) -> io::Result<()> {
        util::write_json(&self.file(), &self.data)
    }

    pub fn get(&self, id: &str) -> Option<&Model> {
        self.data.models.iter().find(|m| m.id == id)
    }

    /// The model the chat uses: the chosen default if its file is still there,
    /// else the first model whose file is there.
    pub fn default_model(&self) -> Option<&Model> {
        let ok = |m: &&Model| m.path.is_file();
        self.data
            .default
            .as_deref()
            .and_then(|id| self.get(id))
            .filter(ok)
            .or_else(|| self.data.models.iter().find(ok))
    }

    /// The model that describes pictures for the main model, if any (see `ModelsFile::vision`).
    pub fn vision_model(&self) -> Option<&Model> {
        let sees = |m: &&Model| m.path.is_file() && m.mmproj.as_ref().is_some_and(|p| p.is_file());
        match self.data.vision.as_deref() {
            Some("off") => None,
            Some(id) => self.get(id).filter(sees).or_else(|| self.data.models.iter().find(sees)),
            None => self.data.models.iter().find(sees),
        }
    }

    /// Chooses the image model: a model id, "off", or None for automatic.
    pub fn set_vision(&mut self, choice: Option<&str>) -> io::Result<()> {
        if let Some(id) = choice.filter(|c| *c != "off") {
            if self.get(id).is_none() {
                return Err(io::Error::new(io::ErrorKind::NotFound, "unknown model"));
            }
        }
        self.data.vision = choice.map(String::from);
        self.save()
    }

    /// Adds a model (or returns the one already using that file) and makes it the default
    /// when there was none.
    pub fn add(&mut self, name: &str, path: &Path, source: &str, catalog: Option<&str>) -> io::Result<Model> {
        if let Some(m) = self.data.models.iter().find(|m| m.path == path) {
            return Ok(m.clone());
        }
        let size = std::fs::metadata(path)?.len();
        let had_default = self.default_model().is_some();
        let model = Model {
            id: util::short_id(),
            name: name.trim().to_string(),
            path: path.to_path_buf(),
            source: source.into(),
            size,
            catalog: catalog.map(String::from),
            added: util::now_ms(),
            mmproj: None,
        };
        self.data.models.push(model.clone());
        if !had_default {
            self.data.default = Some(model.id.clone());
        }
        self.save()?;
        Ok(model)
    }

    /// Forgets a model. Its file is deleted only if Patoboard downloaded it.
    pub fn remove(&mut self, id: &str) -> io::Result<()> {
        if let Some(m) = self.get(id).cloned() {
            if m.source == "download" && m.path.starts_with(&self.dir) {
                for p in std::iter::once(&m.path).chain(m.mmproj.iter()) {
                    match std::fs::remove_file(p) {
                        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                        _ => {}
                    }
                }
            }
        }
        self.data.models.retain(|m| m.id != id);
        if self.data.default.as_deref() == Some(id) {
            let next = self.data.models.iter().find(|m| m.path.is_file()).or(self.data.models.first());
            self.data.default = next.map(|m| m.id.clone());
        }
        self.save()
    }

    /// Gives a model its image encoder (it can then see images).
    pub fn set_mmproj(&mut self, id: &str, mmproj: &Path) -> io::Result<()> {
        if let Some(m) = self.data.models.iter_mut().find(|m| m.id == id) {
            m.mmproj = Some(mmproj.to_path_buf());
        }
        self.save()
    }

    pub fn set_default(&mut self, id: &str) -> io::Result<()> {
        if self.get(id).is_none() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown model"));
        }
        self.data.default = Some(id.into());
        self.save()
    }

    /// Where a download of `file` goes while it is in progress, and when it is done.
    pub fn download_paths(&self, file: &str) -> (PathBuf, PathBuf) {
        (self.dir.join(format!("{file}.part")), self.dir.join(file))
    }
}

/// A model another app already downloaded.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Found {
    pub name: String,
    pub path: PathBuf,
    pub source: String,
    pub size: u64,
}

/// Looks for models Ollama, Atomic Chat, Hugging Face's cache and LM Studio already have.
pub fn find_on_mac(home: &Path) -> Vec<Found> {
    let mut out = Vec::new();
    find_ollama(&home.join(".ollama/models"), &mut out);
    find_atomic_chat(&home.join("Library/Application Support/Atomic Chat/data"), &mut out);
    for (dir, source) in [
        (home.join(".cache/huggingface/hub"), "huggingface"),
        (home.join(".lmstudio/models"), "lm-studio"),
    ] {
        let mut files = Vec::new();
        find_gguf(&dir, 5, &mut files);
        for path in files {
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("model").to_string();
            push_found(&mut out, name, path, source);
        }
    }
    out
}

fn push_found(out: &mut Vec<Found>, name: String, path: PathBuf, source: &str) {
    // Folders often hold symlinks to the same file.
    let real = path.canonicalize().unwrap_or(path.clone());
    if out.iter().any(|f| f.path.canonicalize().unwrap_or(f.path.clone()) == real) {
        return;
    }
    let Ok(meta) = std::fs::metadata(&path) else { return };
    // Under 200 MB is a helper file (an embedding model or image projector), not a chat model.
    if meta.len() < 200_000_000 {
        return;
    }
    out.push(Found { name, path, source: source.into(), size: meta.len() });
}

/// Models that turn text into numbers for search, not chat models.
fn is_embedding(name: &str) -> bool {
    let n = name.to_lowercase();
    ["embed", "bge", "nomic", "minilm", "e5-", "gte-"].iter().any(|k| n.contains(k))
}

/// Ollama keeps GGUF files as blobs named by hash, listed in manifests.
fn find_ollama(models: &Path, out: &mut Vec<Found>) {
    let lib = models.join("manifests/registry.ollama.ai/library");
    let Ok(names) = std::fs::read_dir(&lib) else { return };
    for name in names.flatten() {
        let model = name.file_name().to_string_lossy().to_string();
        if is_embedding(&model) {
            continue;
        }
        let Ok(tags) = std::fs::read_dir(name.path()) else { continue };
        for tag in tags.flatten() {
            let Ok(text) = std::fs::read_to_string(tag.path()) else { continue };
            let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
            let layer = json["layers"].as_array().and_then(|ls| {
                ls.iter().find(|l| l["mediaType"] == "application/vnd.ollama.image.model")
            });
            if let Some(digest) = layer.and_then(|l| l["digest"].as_str()) {
                let blob = models.join("blobs").join(digest.replace(':', "-"));
                let tag = tag.file_name().to_string_lossy().to_string();
                push_found(out, format!("{model}:{tag}"), blob, "ollama");
            }
        }
    }
}

/// Atomic Chat keeps a `model.yml` next to each model.
fn find_atomic_chat(data: &Path, out: &mut Vec<Found>) {
    let Ok(dirs) = std::fs::read_dir(data.join("llamacpp/models")) else { return };
    for dir in dirs.flatten() {
        let Ok(yml) = std::fs::read_to_string(dir.path().join("model.yml")) else { continue };
        let field = |key: &str| {
            yml.lines()
                .find_map(|l| l.strip_prefix(key))
                .map(|v| v.trim().trim_matches('"').to_string())
        };
        if field("embedding:").as_deref() == Some("true") {
            continue;
        }
        let Some(rel) = field("model_path:") else { continue };
        let name = field("name:").unwrap_or_else(|| dir.file_name().to_string_lossy().to_string());
        push_found(out, name, data.join(rel), "atomic-chat");
    }
}

fn find_gguf(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if path.is_dir() && depth > 0 && !name.starts_with('.') {
            find_gguf(&path, depth - 1, out);
        } else if name.ends_with(".gguf")
            && !name.contains("mmproj")
            && !is_embedding(&name)
            // Of a model split into parts, only the first part is loaded.
            && (!name.contains("-of-") || name.contains("00001-of-"))
        {
            out.push(path);
        }
    }
}

/// Reads a Hugging Face file link: `https://huggingface.co/<owner>/<repo>/blob|resolve/<rev>/<file>.gguf`.
/// Returns (repo, revision, file, download URL).
pub fn parse_hf_link(link: &str) -> Option<(String, String, String, String)> {
    let rest = link.trim().strip_prefix("https://huggingface.co/")?;
    let rest = rest.split(['?', '#']).next()?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.len() < 5 || !matches!(parts[2], "blob" | "resolve") {
        return None;
    }
    let file = parts[4..].join("/");
    if !file.to_lowercase().ends_with(".gguf") || file.contains("..") {
        return None;
    }
    let repo = format!("{}/{}", parts[0], parts[1]);
    let url = format!("https://huggingface.co/{repo}/resolve/{}/{file}", parts[3]);
    Some((repo, parts[3].to_string(), file, url))
}

/// This computer's memory in GB (8 when it can't be read).
pub fn ram_gb() -> u64 {
    let bytes: Option<u64> = if cfg!(target_os = "macos") {
        command_output("sysctl", &["-n", "hw.memsize"]).and_then(|s| s.trim().parse().ok())
    } else if cfg!(windows) {
        command_output("powershell", &["-NoProfile", "-Command", "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory"])
            .and_then(|s| s.trim().parse().ok())
    } else {
        // Linux: "MemTotal:       16318764 kB"
        std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| {
            let line = m.lines().find(|l| l.starts_with("MemTotal:"))?;
            line.split_whitespace().nth(1)?.parse::<u64>().ok().map(|kb| kb * 1024)
        })
    };
    bytes.map(|b| (b + 536_870_912) / 1_073_741_824).unwrap_or(8)
}

fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommends_by_memory() {
        assert_eq!(recommended(8).id, "qwen3-4b");
        assert_eq!(recommended(4).id, "qwen3-4b");
        assert_eq!(recommended(24).id, "qwen3-8b");
        assert_eq!(recommended(64).id, "qwen3-14b");
    }

    #[test]
    fn reads_hugging_face_links() {
        let (repo, rev, file, url) =
            parse_hf_link("https://huggingface.co/Qwen/Qwen3-8B-GGUF/blob/main/Qwen3-8B-Q4_K_M.gguf?download=true").unwrap();
        assert_eq!(repo, "Qwen/Qwen3-8B-GGUF");
        assert_eq!(rev, "main");
        assert_eq!(file, "Qwen3-8B-Q4_K_M.gguf");
        assert_eq!(url, "https://huggingface.co/Qwen/Qwen3-8B-GGUF/resolve/main/Qwen3-8B-Q4_K_M.gguf");
        assert!(parse_hf_link("https://huggingface.co/Qwen/Qwen3-8B-GGUF").is_none());
        assert!(parse_hf_link("https://example.com/a/b/blob/main/x.gguf").is_none());
        assert!(parse_hf_link("https://huggingface.co/a/b/blob/main/readme.md").is_none());
    }

    #[test]
    fn finds_ollama_and_atomic_chat_models() {
        let home = std::env::temp_dir().join(format!("patoboard-home-{}", util::short_id()));
        let ollama = home.join(".ollama/models");
        std::fs::create_dir_all(ollama.join("manifests/registry.ollama.ai/library/qwen2.5")).unwrap();
        std::fs::create_dir_all(ollama.join("manifests/registry.ollama.ai/library/bge-m3")).unwrap();
        std::fs::create_dir_all(ollama.join("blobs")).unwrap();
        let manifest = r#"{"layers":[{"mediaType":"application/vnd.ollama.image.model","digest":"sha256:abc"}]}"#;
        std::fs::write(ollama.join("manifests/registry.ollama.ai/library/qwen2.5/7b"), manifest).unwrap();
        std::fs::write(ollama.join("manifests/registry.ollama.ai/library/bge-m3/latest"), manifest).unwrap();
        let blob = ollama.join("blobs/sha256-abc");
        // Sparse files: big enough to count as models, without using disk space.
        std::fs::File::create(&blob).unwrap().set_len(300_000_000).unwrap();

        let atomic = home.join("Library/Application Support/Atomic Chat/data");
        let dir = atomic.join("llamacpp/models/qwen-coder");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.yml"), "embedding: false\nmodel_path: llamacpp/models/qwen-coder/model.gguf\nname: qwen-coder\n").unwrap();
        let f = std::fs::File::create(dir.join("model.gguf")).unwrap();
        f.set_len(300_000_000).unwrap();

        let found = find_on_mac(&home);
        let names: Vec<_> = found.iter().map(|f| (f.name.as_str(), f.source.as_str())).collect();
        // bge-m3 is an embedding model and its blob is the same file: listed once, as qwen2.5.
        assert_eq!(names, vec![("qwen2.5:7b", "ollama"), ("qwen-coder", "atomic-chat")]);

        let mut models = Models::load(&home.join("app")).unwrap();
        let m = models.add("qwen2.5:7b", &found[0].path, "ollama", None).unwrap();
        assert_eq!(models.default_model().unwrap().id, m.id);
        let again = models.add("other name", &found[0].path, "ollama", None).unwrap();
        assert_eq!(again.id, m.id, "same file is one model");
        let reloaded = Models::load(&home.join("app")).unwrap();
        assert_eq!(reloaded.data.models.len(), 1);
        models.remove(&m.id).unwrap();
        assert!(blob.exists(), "a model found elsewhere is never deleted");
        assert!(models.default_model().is_none());
        std::fs::remove_dir_all(home).unwrap();
    }
}
