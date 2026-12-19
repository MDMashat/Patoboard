//! App-wide data in `~/Library/Application Support/Patoboard/`:
//! the list of projects (`recent.json`) and settings (`settings.json`).

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::util;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ProjectEntry {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub added: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// "system", "light" or "dark".
    pub theme: String,
    pub show_projects: bool,
    pub show_chat: bool,
    /// The side panels' widths in CSS pixels, as dragged; 0 means the default width.
    pub side_w: u32,
    pub chat_w: u32,
    /// The project open when the app was last closed.
    pub last_project: Option<String>,
    /// Let the model think before answering (slower, sometimes better).
    pub ai_thinking: bool,
    /// How much text (in tokens) the model can keep in mind at once.
    pub ai_context: u32,
    /// True once the first-run setup was finished or skipped.
    pub setup_done: bool,
    /// How the AI's board edits are shown: "normal", "fast" or "instant".
    pub ai_speed: String,
    /// Let the AI search all project files (not only the board and mentioned files).
    pub ai_search: bool,
    /// Let the AI look facts up on Wikipedia (off unless turned on).
    pub ai_web: bool,
    /// Summarise the older part of a long conversation before it fills the model's memory.
    pub ai_autocompact: bool,
    /// Where the chat panel is: "end" (its usual side: right, or left in Arabic) or "start"
    /// (the other side, with the projects panel moved across).
    pub chat_side: String,
    /// The app's language: "en" or "ar" (Arabic, right to left).
    pub language: String,

    // ----- AI answers -----
    /// How long answers are: "short", "normal" or "detailed".
    pub ai_length: String,
    /// The answers' language: "auto" (the question's), "en" or "ar".
    pub ai_answer_lang: String,
    /// Show the AI's planned board changes and wait for Apply before making them.
    pub ai_confirm_edits: bool,

    // ----- Sources (when looking facts up is on) -----
    pub src_wikipedia: bool,
    pub src_wikidata: bool,
    pub src_pubmed: bool,
    pub src_openalex: bool,

    // ----- Code files -----
    /// Let the AI write code files and ask to run them.
    pub code_enabled: bool,
    /// How long a run may take, in seconds.
    pub code_timeout: u32,
    /// The Python to run .py files with; empty: found automatically.
    pub python_path: String,

    // ----- Board & app -----
    pub grid: bool,
    pub snap: bool,
    /// The interface's text size: "small", "normal" or "large".
    pub ui_scale: String,
    /// The duck swims while the AI works (off: it stays still).
    pub duck_motion: bool,
    /// Open the last project again when Patoboard starts.
    pub reopen_last: bool,
    /// Look for a newer version on GitHub when Patoboard starts. Up to 0.3.0 this was
    /// `update_check`, off by default and saved as off in everyone's settings; under its new
    /// name it starts on for them too.
    pub check_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            show_projects: true,
            show_chat: true,
            side_w: 0,
            chat_w: 0,
            last_project: None,
            ai_thinking: false,
            ai_context: 8192,
            setup_done: false,
            ai_speed: "normal".into(),
            ai_search: false,
            ai_autocompact: true,
            chat_side: "end".into(),
            ai_web: false,
            language: "en".into(),
            ai_length: "normal".into(),
            ai_answer_lang: "auto".into(),
            ai_confirm_edits: false,
            src_wikipedia: true,
            src_wikidata: true,
            src_pubmed: true,
            src_openalex: true,
            code_enabled: true,
            code_timeout: 30,
            python_path: String::new(),
            grid: true,
            snap: true,
            ui_scale: "normal".into(),
            duck_motion: true,
            reopen_last: true,
            check_updates: true,
        }
    }
}

pub struct Store {
    dir: PathBuf,
    pub projects: Vec<ProjectEntry>,
    pub settings: Settings,
}

#[derive(Serialize, Deserialize, Default)]
struct RecentFile {
    projects: Vec<ProjectEntry>,
}

impl Store {
    pub fn load(dir: PathBuf) -> io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let projects = util::read_json::<RecentFile>(&dir.join("recent.json"))?
            .unwrap_or_default()
            .projects;
        let settings = util::read_json::<Settings>(&dir.join("settings.json"))?.unwrap_or_default();
        Ok(Self { dir, projects, settings })
    }

    /// The app's data folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn save_projects(&self) -> io::Result<()> {
        util::write_json(
            &self.dir.join("recent.json"),
            &RecentFile { projects: self.projects.clone() },
        )
    }

    pub fn save_settings(&self) -> io::Result<()> {
        util::write_json(&self.dir.join("settings.json"), &self.settings)
    }

    pub fn find(&self, id: &str) -> Option<&ProjectEntry> {
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut ProjectEntry> {
        self.projects.iter_mut().find(|p| p.id == id)
    }

    /// The entry for a folder, if that folder is already a project here.
    pub fn find_by_path(&self, path: &Path) -> Option<&ProjectEntry> {
        self.projects.iter().find(|p| p.path == path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_check_starts_on_and_stays_off_once_turned_off() {
        // Settings saved by 0.3.0, where "off" was only the default.
        let old: Settings = serde_json::from_str(r#"{"theme":"dark","update_check":false}"#).unwrap();
        assert!(old.check_updates);
        assert_eq!(old.theme, "dark");
        let off = serde_json::to_string(&Settings { check_updates: false, ..old }).unwrap();
        assert!(!serde_json::from_str::<Settings>(&off).unwrap().check_updates);
    }

    #[test]
    fn round_trips_projects_and_settings() {
        let dir = std::env::temp_dir().join(format!("patoboard-store-{}", util::short_id()));
        let mut store = Store::load(dir.clone()).unwrap();
        assert!(store.projects.is_empty());
        assert_eq!(store.settings.theme, "system");

        store.projects.push(ProjectEntry {
            id: "a1".into(),
            name: "projectA".into(),
            path: "/tmp/projectA".into(),
            added: 1,
        });
        store.settings.theme = "dark".into();
        store.save_projects().unwrap();
        store.save_settings().unwrap();

        let again = Store::load(dir.clone()).unwrap();
        assert_eq!(again.projects, store.projects);
        assert_eq!(again.settings.theme, "dark");
        assert!(again.find_by_path(Path::new("/tmp/projectA")).is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
