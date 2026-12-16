//! Going back in time with a hidden git repository: `<project>/.pboard/history.git`.
//!
//! It is a bare repository of its own, so a project folder that is already a git repo is
//! never touched. Each version is one commit holding a snapshot of the tracked files:
//! boards (`diagram.drawio`, `meta.json`), sessions, `project.json` and Markdown notes.
//! Git stores only what changed between versions.

use std::io;
use std::path::{Path, PathBuf};

use git2::{IndexEntry, IndexTime, Oid, Repository, Signature};
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Version {
    pub id: String,
    /// Milliseconds since 1970.
    pub time: u64,
    /// "you", "ai", "outside" or "restore".
    pub who: String,
    pub message: String,
}

pub struct History {
    repo: Repository,
    root: PathBuf,
}

fn to_io(e: git2::Error) -> io::Error {
    io::Error::other(e.message().to_string())
}

impl History {
    pub fn open(root: &Path) -> io::Result<Self> {
        let dir = root.join(".pboard").join("history.git");
        let repo = if dir.exists() {
            Repository::open_bare(&dir).map_err(to_io)?
        } else {
            Repository::init_bare(&dir).map_err(to_io)?
        };
        Ok(Self { repo, root: root.to_path_buf() })
    }

    /// The files a version holds, as project-relative paths.
    fn tracked_files(&self) -> io::Result<Vec<String>> {
        let mut out = Vec::new();
        let dot = self.root.join(".pboard");
        if dot.join("project.json").is_file() {
            out.push(".pboard/project.json".to_string());
        }
        if dot.join("instructions.md").is_file() {
            out.push(".pboard/instructions.md".to_string());
        }
        for dir in ["boards", "sessions"] {
            collect(&self.root, &dot.join(dir), &mut out, &|p| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                name == "diagram.drawio" || name == "meta.json" || (dir == "sessions" && name.ends_with(".json"))
            })?;
        }
        // Notes are the user's Markdown files in notes/ (created from the board).
        collect(&self.root, &self.root.join("notes"), &mut out, &|p| {
            matches!(p.extension().and_then(|e| e.to_str()), Some("md") | Some("markdown") | Some("txt"))
        })?;
        out.sort();
        Ok(out)
    }

    /// Saves a version if anything changed since the last one. Returns its id.
    pub fn commit(&self, who: &str, message: &str) -> io::Result<Option<String>> {
        // The snapshot is built in the repo's own index, emptied first, so every version
        // holds exactly the tracked files as they are now (deleted files drop out).
        let mut index = self.repo.index().map_err(to_io)?;
        index.clear().map_err(to_io)?;
        for rel in self.tracked_files()? {
            let bytes = std::fs::read(self.root.join(&rel))?;
            let entry = IndexEntry {
                ctime: IndexTime::new(0, 0),
                mtime: IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100644,
                uid: 0,
                gid: 0,
                file_size: bytes.len() as u32,
                id: Oid::zero(),
                flags: 0,
                flags_extended: 0,
                path: rel.into_bytes(),
            };
            index.add_frombuffer(&entry, &bytes).map_err(to_io)?;
        }
        let tree_id = index.write_tree().map_err(to_io)?;
        let parent = self.head_commit();
        if let Some(p) = &parent {
            if p.tree_id() == tree_id {
                return Ok(None); // nothing changed
            }
        }
        let tree = self.repo.find_tree(tree_id).map_err(to_io)?;
        let sig = Signature::now("Patoboard", "patoboard@localhost").map_err(to_io)?;
        let full = format!("{message}\n\nPatoboard-Who: {who}\n");
        let parents: Vec<&git2::Commit> = parent.iter().collect();
        let id = self
            .repo
            .commit(Some("HEAD"), &sig, &sig, &full, &tree, &parents)
            .map_err(to_io)?;
        Ok(Some(id.to_string()))
    }

    /// True before the first version is saved.
    pub fn is_empty(&self) -> bool {
        self.head_commit().is_none()
    }

    fn head_commit(&self) -> Option<git2::Commit<'_>> {
        self.repo.head().ok()?.peel_to_commit().ok()
    }

    /// Versions, newest first. With `path`, only versions that changed that file.
    pub fn log(&self, path: Option<&str>, limit: usize) -> io::Result<Vec<Version>> {
        let mut out = Vec::new();
        let Some(head) = self.head_commit() else { return Ok(out) };
        let mut walk = self.repo.revwalk().map_err(to_io)?;
        walk.push(head.id()).map_err(to_io)?;
        for oid in walk {
            let commit = self.repo.find_commit(oid.map_err(to_io)?).map_err(to_io)?;
            if let Some(path) = path {
                let now = blob_id(&commit, path);
                let before = commit.parent(0).ok().and_then(|p| blob_id(&p, path));
                if now.is_none() || now == before {
                    continue;
                }
            }
            let text = commit.message().unwrap_or("");
            let who = text
                .lines()
                .find_map(|l| l.strip_prefix("Patoboard-Who: "))
                .unwrap_or("you")
                .to_string();
            out.push(Version {
                id: commit.id().to_string(),
                time: (commit.time().seconds().max(0) as u64) * 1000,
                who,
                message: text.lines().next().unwrap_or("").to_string(),
            });
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    /// A file's content in one version.
    pub fn file_at(&self, version: &str, path: &str) -> io::Result<String> {
        let oid = Oid::from_str(version).map_err(to_io)?;
        let commit = self.repo.find_commit(oid).map_err(to_io)?;
        let id = blob_id(&commit, path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "This version has no such file"))?;
        let blob = self.repo.find_blob(id).map_err(to_io)?;
        Ok(String::from_utf8_lossy(blob.content()).into_owned())
    }
}

fn blob_id(commit: &git2::Commit, path: &str) -> Option<Oid> {
    commit.tree().ok()?.get_path(Path::new(path)).ok().map(|e| e.id())
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<String>, keep: &dyn Fn(&Path) -> bool) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let path = entry?.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') || name.ends_with(".tmp") {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, out, keep)?;
        } else if keep(&path) {
            if let Ok(rel) = path.strip_prefix(root) {
                let parts: Vec<_> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                out.push(parts.join("/"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Project;

    #[test]
    fn versions_are_saved_listed_and_read_back() {
        let root = std::env::temp_dir().join(format!("patoboard-hist-{}", crate::util::short_id())).join("p");
        std::fs::create_dir_all(&root).unwrap();
        // The user's folder is its own git repo: our history must not touch it.
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let project = Project::open(&root).unwrap();
        let root = project.root().to_path_buf();
        let board = project.board_file("main").unwrap();
        let board_rel = ".pboard/boards/main.patoboard/diagram.drawio";

        let h = History::open(&root).unwrap();
        let first = h.commit("you", "Board created").unwrap().expect("first version");
        assert_eq!(h.commit("you", "Nothing changed").unwrap(), None);

        std::fs::write(&board, "<mxfile>v2</mxfile>").unwrap();
        let second = h.commit("ai", "AI · added Welcome tour").unwrap().unwrap();
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/idea.md"), "# Idea").unwrap();
        std::fs::write(root.join("big.pdf"), "not tracked").unwrap();
        h.commit("you", "Added a note").unwrap().unwrap();

        let all = h.log(None, 50).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].message, "Added a note");
        assert_eq!(all[1].who, "ai");

        let board_versions = h.log(Some(board_rel), 50).unwrap();
        assert_eq!(board_versions.iter().map(|v| v.id.clone()).collect::<Vec<_>>(), vec![second.clone(), first.clone()]);
        assert_eq!(h.file_at(&second, board_rel).unwrap(), "<mxfile>v2</mxfile>");
        assert!(h.file_at(&first, board_rel).unwrap().contains("Sign up"));
        assert!(h.file_at(&all[0].id, "big.pdf").is_err());
        assert!(h.file_at(&all[0].id, "notes/idea.md").is_ok());
        assert!(!root.join(".git/HEAD").exists());
    }
}
