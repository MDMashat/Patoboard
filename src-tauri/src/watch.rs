//! Watches the open project folder and tells the UI about changes made outside Patoboard:
//! a board file rewritten by git, Dropbox or another editor, or project files that were
//! added, renamed or deleted (so file icons can show "missing").

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use notify::{RecursiveMode, Watcher};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

/// What each board file held when Patoboard last read or wrote it.
#[derive(Clone, Default)]
pub struct Known(Arc<Mutex<HashMap<PathBuf, u64>>>);

pub fn hash(text: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

impl Known {
    pub fn set(&self, path: &Path, content: &[u8]) {
        self.0.lock().unwrap().insert(path.to_path_buf(), hash(content));
    }

    /// True if the file on disk is not what Patoboard last read or wrote.
    fn changed_outside(&self, path: &Path) -> bool {
        let Ok(bytes) = std::fs::read(path) else { return false };
        match self.0.lock().unwrap().get(path) {
            Some(h) => *h != hash(&bytes),
            None => false, // a board we never showed; nothing on screen to protect
        }
    }
}

#[derive(Clone, Serialize)]
struct BoardChanged {
    project: String,
    board: String,
}

#[derive(Clone, Serialize)]
struct FilesChanged {
    project: String,
    paths: Vec<String>,
}

/// Which board a path belongs to: `.pboard/boards/<id>.patoboard/diagram.drawio` → `<id>`.
fn board_of(rel: &Path) -> Option<String> {
    let parts: Vec<_> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    match parts.as_slice() {
        [dot, boards, pkg, file] if dot == ".pboard" && boards == "boards" && file == "diagram.drawio" => {
            pkg.strip_suffix(".patoboard").map(str::to_string)
        }
        _ => None,
    }
}

pub fn start(app: AppHandle, project_id: String, root: PathBuf, known: Known) -> notify::Result<notify::RecommendedWatcher> {
    let root_for_cb = root.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        if event.kind.is_access() {
            return;
        }
        let mut files = Vec::new();
        for path in &event.paths {
            let Ok(rel) = path.strip_prefix(&root_for_cb) else { continue };
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.ends_with(".tmp") || name == ".DS_Store" {
                continue;
            }
            if let Some(board) = board_of(rel) {
                if known.changed_outside(path) {
                    let _ = app.emit("board-changed-outside", BoardChanged { project: project_id.clone(), board });
                }
                continue;
            }
            let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned());
            if first.as_deref() == Some(".pboard") || first.as_deref() == Some(".git") {
                continue;
            }
            let parts: Vec<_> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            files.push(parts.join("/"));
        }
        if !files.is_empty() {
            let _ = app.emit("files-changed", FilesChanged { project: project_id.clone(), paths: files });
        }
    })?;
    watcher.watch(&root, RecursiveMode::Recursive)?;
    Ok(watcher)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_board_of_a_path() {
        assert_eq!(board_of(Path::new(".pboard/boards/main.patoboard/diagram.drawio")).as_deref(), Some("main"));
        assert_eq!(board_of(Path::new(".pboard/boards/main.patoboard/meta.json")), None);
        assert_eq!(board_of(Path::new("notes/a.md")), None);
    }

    #[test]
    fn notices_only_changes_it_did_not_make() {
        let dir = std::env::temp_dir().join(format!("patoboard-watch-{}", crate::util::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("diagram.drawio");
        std::fs::write(&file, "<a/>").unwrap();
        let known = Known::default();
        assert!(!known.changed_outside(&file)); // never shown: ignored
        known.set(&file, b"<a/>");
        assert!(!known.changed_outside(&file));
        std::fs::write(&file, "<b/>").unwrap();
        assert!(known.changed_outside(&file));
    }
}
