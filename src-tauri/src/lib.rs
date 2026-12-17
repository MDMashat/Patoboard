mod agent;
mod ai;
mod board;
mod chat;
mod download;
mod engine;
mod export;
mod files;
mod history;
mod index;
mod models;
mod project;
mod store;
mod summary;
mod templates;
mod tools;
mod util;
mod voice;
mod watch;
mod web;
mod websearch;
mod scholar;
mod code;
mod wikidata;
mod mcp;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

use files::FileInfo;
use history::{History, Version};

use project::{BoardInfo, Project, Session, SessionSummary};
use store::{ProjectEntry, Settings, Store};

/// Everything the commands share: the app's store and the project that is open.
pub struct AppState {
    pub(crate) inner: Mutex<Inner>,
}

pub(crate) struct Inner {
    app: AppHandle,
    pub(crate) store: Store,
    current: Option<Current>,
}

/// The open project, with its history and the watcher on its folder.
pub(crate) struct Current {
    pub(crate) id: String,
    pub(crate) project: Project,
    history: History,
    known: watch::Known,
    _watcher: Option<notify::RecommendedWatcher>,
}

pub(crate) type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Serialize)]
struct ProjectView {
    id: String,
    name: String,
    path: String,
    /// "ok", or "missing" when the folder was moved, renamed or is on an unplugged drive.
    status: &'static str,
}

impl ProjectView {
    fn from(e: &ProjectEntry) -> Self {
        Self {
            id: e.id.clone(),
            name: e.name.clone(),
            path: e.path.display().to_string(),
            status: {
                project::migrate(&e.path);
                if e.path.join(project::DOT).is_dir() { "ok" } else { "missing" }
            },
        }
    }
}

#[derive(Serialize)]
struct OpenProject {
    project: ProjectView,
    boards: Vec<BoardInfo>,
    sessions: Vec<SessionSummary>,
}

impl Inner {
    pub(crate) fn cur(&self) -> CmdResult<&Current> {
        self.current.as_ref().ok_or_else(|| "No project is open".to_string())
    }

    fn current(&self) -> CmdResult<&Project> {
        Ok(&self.cur()?.project)
    }

    fn open(&mut self, id: &str) -> CmdResult<OpenProject> {
        let entry = self.store.find(id).ok_or("Unknown project")?.clone();
        if !entry.path.is_dir() {
            return Err(format!("The folder {} is missing. Use Locate… to find it.", entry.path.display()));
        }
        let project = Project::open(&entry.path).map_err(err)?;
        let view = OpenProject {
            project: ProjectView::from(&entry),
            boards: project.boards().map_err(err)?,
            sessions: project.sessions().map_err(err)?,
        };
        let root = project.root().to_path_buf();
        // Lets the webview show this folder's files (PDFs, images) in previews.
        let _ = self.app.asset_protocol_scope().allow_directory(&root, true);
        let history = History::open(&root).map_err(err)?;
        // The first version, or whatever changed while Patoboard was closed.
        if history.is_empty() {
            history.commit("you", "Project opened in Patoboard").map_err(err)?;
        } else {
            history.commit("outside", "Changed while Patoboard was closed").map_err(err)?;
        }
        // Keeps the search index of the project's files current, in the background.
        let index_root = root.clone();
        std::thread::spawn(move || {
            let mut idx = index::Index::load(&index_root);
            if idx.refresh(&index_root) > 0 {
                let _ = idx.save(&index_root);
            }
        });
        let known = watch::Known::default();
        let watcher = match watch::start(self.app.clone(), entry.id.clone(), root, known.clone()) {
            Ok(w) => Some(w),
            Err(e) => {
                eprintln!("Not watching the project folder: {e}");
                None
            }
        };
        self.current = Some(Current { id: entry.id.clone(), project, history, known, _watcher: watcher });
        self.store.settings.last_project = Some(entry.id);
        self.store.save_settings().map_err(err)?;
        Ok(view)
    }

    /// Adds a folder as a project (or finds it if it is already one) and opens it.
    fn add(&mut self, path: &Path) -> CmdResult<OpenProject> {
        let project = Project::open(path).map_err(err)?;
        let root = project.root().to_path_buf();
        let id = match self.store.find_by_path(&root) {
            Some(existing) => existing.id.clone(),
            None => {
                let entry = ProjectEntry {
                    id: util::short_id(),
                    name: project.name().map_err(err)?,
                    path: root,
                    added: util::now_ms(),
                };
                let id = entry.id.clone();
                self.store.projects.push(entry);
                self.store.save_projects().map_err(err)?;
                id
            }
        };
        self.open(&id)
    }
}

// ----- projects --------------------------------------------------------------

#[tauri::command]
fn list_projects(state: tauri::State<AppState>) -> Vec<ProjectView> {
    let inner = state.inner.lock().unwrap();
    inner.store.projects.iter().map(ProjectView::from).collect()
}

/// The project to show at start: the one open last time, if it still exists.
#[tauri::command]
fn startup(state: tauri::State<AppState>) -> Option<OpenProject> {
    let mut inner = state.inner.lock().unwrap();
    if !inner.store.settings.reopen_last {
        return None;
    }
    let last = inner.store.settings.last_project.clone()?;
    inner.open(&last).ok()
}

#[tauri::command]
fn add_project(state: tauri::State<AppState>, path: String) -> CmdResult<OpenProject> {
    state.inner.lock().unwrap().add(Path::new(&path))
}

#[tauri::command]
fn open_project(state: tauri::State<AppState>, id: String) -> CmdResult<OpenProject> {
    state.inner.lock().unwrap().open(&id)
}

/// The open project at a glance: path, sizes, boards, files by kind, conversation.
#[tauri::command]
async fn project_details(state: tauri::State<'_, AppState>) -> CmdResult<project::Details> {
    let root = state.inner.lock().unwrap().current()?.root().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || Project::open(&root).and_then(|p| p.details()))
        .await
        .map_err(err)?
        .map_err(err)
}

/// Deletes a project: it leaves Patoboard's list, and `what` goes to the Trash (you can put
/// it back from there): "data" = Patoboard's `.pboard/` (boards, conversation, history; your
/// files stay), "folder" = the whole folder. "list" only removes it from the list.
#[tauri::command]
fn delete_project(state: tauri::State<AppState>, id: String, what: String) -> CmdResult<()> {
    let path = state.inner.lock().unwrap().store.find(&id).map(|e| e.path.clone()).ok_or("Unknown project")?;
    let target = match what.as_str() {
        "list" => None,
        "data" => Some(path.join(".pboard")),
        "folder" => {
            // Only a real project folder, and never your home folder or a disk.
            let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
            if !path.join(".pboard").is_dir() || path == home || path.parent().is_none() || path.components().count() < 3 {
                return Err("This folder can't be deleted from Patoboard; remove it from the list instead.".into());
            }
            Some(path.clone())
        }
        _ => return Err("Unknown choice".into()),
    };
    remove_project(state, id)?;
    if let Some(t) = target {
        if t.exists() {
            trash::delete(&t).map_err(|e| format!("Removed from Patoboard, but it could not be moved to the Trash: {e}"))?;
        }
    }
    Ok(())
}

/// Takes a project off the list. Its folder and `.pboard/` stay on disk.
#[tauri::command]
fn remove_project(state: tauri::State<AppState>, id: String) -> CmdResult<()> {
    let mut inner = state.inner.lock().unwrap();
    inner.store.projects.retain(|p| p.id != id);
    if inner.current.as_ref().is_some_and(|c| c.id == id) {
        inner.current = None;
    }
    if inner.store.settings.last_project.as_deref() == Some(id.as_str()) {
        inner.store.settings.last_project = None;
        inner.store.save_settings().map_err(err)?;
    }
    inner.store.save_projects().map_err(err)
}

#[tauri::command]
fn rename_project(state: tauri::State<AppState>, id: String, name: String) -> CmdResult<()> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("The name can't be empty".into());
    }
    let mut inner = state.inner.lock().unwrap();
    let entry = inner.store.find_mut(&id).ok_or("Unknown project")?;
    entry.name = name.clone();
    let path = entry.path.clone();
    inner.store.save_projects().map_err(err)?;
    project::migrate(&path);
    if path.join(project::DOT).is_dir() {
        Project::open(&path).and_then(|p| p.rename(&name)).map_err(err)?;
    }
    Ok(())
}

/// Points a missing project at its folder's new place.
#[tauri::command]
fn locate_project(state: tauri::State<AppState>, id: String, path: String) -> CmdResult<OpenProject> {
    let mut inner = state.inner.lock().unwrap();
    let root = PathBuf::from(&path).canonicalize().map_err(err)?;
    if inner.store.find_by_path(&root).is_some_and(|e| e.id != id) {
        return Err("That folder is already another project".into());
    }
    let entry = inner.store.find_mut(&id).ok_or("Unknown project")?;
    entry.path = root;
    inner.store.save_projects().map_err(err)?;
    inner.open(&id)
}

// ----- boards ------------------------------------------------------------------

/// A new board, empty or from a template (`blank`, `swot`, `file:<name>`…).
#[tauri::command]
fn create_board(state: tauri::State<AppState>, title: String, template: Option<String>) -> CmdResult<BoardInfo> {
    let title = title.trim();
    if title.is_empty() {
        return Err("The board needs a name".into());
    }
    let inner = state.inner.lock().unwrap();
    let project = inner.current()?;
    match template.as_deref() {
        None | Some("blank") => project.create_board(title).map_err(err),
        Some(t) => {
            let xml = templates::xml(inner.store.dir(), t).map_err(err)?;
            project.create_board_from(title, &xml).map_err(err)
        }
    }
}

/// A copy of a board, as it is saved now, under a new name.
#[tauri::command]
fn duplicate_board(state: tauri::State<AppState>, board: String, title: String) -> CmdResult<BoardInfo> {
    let inner = state.inner.lock().unwrap();
    let project = inner.current()?;
    let xml = std::fs::read_to_string(project.board_file(&board).map_err(err)?).map_err(err)?;
    project.create_board_from(title.trim(), &xml).map_err(err)
}

#[tauri::command]
fn rename_board(state: tauri::State<AppState>, board: String, title: String) -> CmdResult<()> {
    if title.trim().is_empty() {
        return Err("The board needs a name".into());
    }
    state.inner.lock().unwrap().current()?.rename_board(&board, &title).map_err(err)
}

#[tauri::command]
fn delete_board(state: tauri::State<AppState>, board: String) -> CmdResult<()> {
    state.inner.lock().unwrap().current()?.delete_board(&board).map_err(err)
}

#[tauri::command]
fn list_boards(state: tauri::State<AppState>) -> CmdResult<Vec<BoardInfo>> {
    state.inner.lock().unwrap().current()?.boards().map_err(err)
}

#[tauri::command]
fn list_templates(state: tauri::State<AppState>) -> Vec<templates::Template> {
    templates::list(state.inner.lock().unwrap().store.dir())
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

// ----- web links ---------------------------------------------------------------------

/// Fetches a pasted link once and saves the page's text in the project (`web/…md`).
#[tauri::command]
async fn clip_link(state: tauri::State<'_, AppState>, url: String) -> CmdResult<web::Clip> {
    let root = state.inner.lock().unwrap().current()?.root().to_path_buf();
    web::clip(&root, &url).await
}

// ----- export -------------------------------------------------------------------------

/// Saves exported data (base64 or a data URI) where the user chose in the Save dialog.
/// `pdf`: the data is a PNG to be turned into a PDF.
#[tauri::command]
fn save_export(path: String, data: String, pdf: bool) -> CmdResult<()> {
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err("Choose where to save it".into());
    }
    if pdf {
        let tmp = std::env::temp_dir().join(format!("patoboard-export-{}.png", util::short_id()));
        export::save_base64(&tmp, &data).map_err(err)?;
        let r = export::png_to_pdf(&tmp, &path);
        let _ = std::fs::remove_file(&tmp);
        r.map_err(err)
    } else {
        export::save_base64(&path, &data).map_err(err)
    }
}

/// Saves text (a board file, a session as Markdown) where the user chose.
#[tauri::command]
fn save_text_export(path: String, text: String) -> CmdResult<()> {
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err("Choose where to save it".into());
    }
    util::write_atomic(&path, text.as_bytes()).map_err(err)
}

#[tauri::command]
fn session_markdown(state: tauri::State<AppState>, id: String) -> CmdResult<String> {
    let inner = state.inner.lock().unwrap();
    let cur = inner.cur()?;
    let s = cur.project.load_session(&id).map_err(err)?;
    let name = inner.store.find(&cur.id).map(|e| e.name.clone()).unwrap_or_default();
    Ok(export::session_markdown(&s, &name))
}

/// Zips the open project (its history only if asked).
#[tauri::command]
async fn export_project_zip(state: tauri::State<'_, AppState>, path: String, with_history: bool) -> CmdResult<()> {
    let root = state.inner.lock().unwrap().current()?.root().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || export::project_zip(&root, Path::new(&path), with_history))
        .await
        .map_err(err)?
        .map_err(err)
}

/// Opens a web link in the default browser (http and https only).
#[tauri::command]
fn open_url(app: AppHandle, url: String) -> CmdResult<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only web links can be opened".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(err)
}

/// Saves a code file the AI wrote (never over a file you made).
#[tauri::command]
fn write_code_file(state: tauri::State<AppState>, rel: String, code: String) -> CmdResult<String> {
    let root = state.inner.lock().unwrap().cur()?.project.root().to_path_buf();
    code::write(&root, &rel, &code)
}

/// Runs a code file of the project, after you approved it in the chat.
#[tauri::command]
async fn run_code_file(state: tauri::State<'_, AppState>, rel: String) -> CmdResult<code::Run> {
    let (root, seconds, python, enabled) = {
        let inner = state.inner.lock().unwrap();
        let s = &inner.store.settings;
        (inner.cur()?.project.root().to_path_buf(), s.code_timeout, s.python_path.clone(), s.code_enabled)
    };
    if !enabled {
        return Err("Running code is turned off in Settings → Code files.".into());
    }
    code::run(&root, &rel, seconds, &python).await
}

/// Where Patoboard is published.
const REPO: &str = "MDMashat/Patoboard";

/// This app's version.
#[tauri::command]
fn app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// The newest release on GitHub, and whether it is newer than this app. Only asks GitHub
/// (no data about you is sent); an app without releases yet says it is up to date.
#[tauri::command]
async fn check_update() -> CmdResult<serde_json::Value> {
    let client = web::client(12)?;
    let resp = client
        .get(releases_api())
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| "UPDATE_OFFLINE".to_string())?;
    let status = resp.status().as_u16();
    let body: serde_json::Value = resp.json().await.unwrap_or(serde_json::Value::Null);
    update_info(status, &body, env!("CARGO_PKG_VERSION"))
}

/// Where the latest release is asked for. Test builds can point it at a stand-in server
/// (PATOBOARD_UPDATE_API), to try the "new version" case without publishing anything; release
/// builds always ask GitHub.
fn releases_api() -> String {
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("PATOBOARD_UPDATE_API") {
        return url;
    }
    // The list, not /releases/latest: "latest" leaves out pre-releases, and beta testers should
    // hear about the next beta too.
    format!("https://api.github.com/repos/{REPO}/releases?per_page=20")
}

/// What GitHub's answer means for this app. The download page is always one of this
/// repository's pages on GitHub (never an address taken blindly from the answer).
fn update_info(status: u16, v: &serde_json::Value, current: &str) -> CmdResult<serde_json::Value> {
    let releases = format!("https://github.com/{REPO}/releases");
    // No release published yet.
    if status == 404 {
        return Ok(serde_json::json!({"current": current, "latest": current, "newer": false, "url": releases}));
    }
    // Busy, limited (GitHub allows 60 checks an hour without an account) or down: try later.
    if !(200..300).contains(&status) {
        return Err("UPDATE_BUSY".into());
    }
    // A list of releases: the highest published version (pre-releases included). An empty list
    // is no release yet.
    let picked;
    let v = if let Some(list) = v.as_array() {
        let ver = |r: &serde_json::Value| r["tag_name"].as_str().unwrap_or("").trim().trim_start_matches('v').to_string();
        let best = list
            .iter()
            .filter(|r| !r["draft"].as_bool().unwrap_or(false) && !ver(r).is_empty())
            .fold(None::<&serde_json::Value>, |best, r| match best {
                Some(b) if !newer_version(&ver(r), &ver(b)) => Some(b),
                _ => Some(r),
            });
        match best {
            Some(b) => {
                picked = b.clone();
                &picked
            }
            None => return Ok(serde_json::json!({"current": current, "latest": current, "newer": false, "url": releases})),
        }
    } else {
        v
    };
    let tag = v["tag_name"].as_str().unwrap_or("").trim().trim_start_matches('v').to_string();
    if tag.is_empty() {
        return Err("UPDATE_BUSY".into());
    }
    let url = v["html_url"].as_str().filter(|u| u.starts_with(&format!("{releases}/"))).map(String::from).unwrap_or(releases);
    Ok(serde_json::json!({
        "current": current,
        "latest": tag,
        "newer": newer_version(&tag, current),
        "url": url,
        "notes": v["body"].as_str().unwrap_or(""),
    }))
}

/// Whether version `a` ("0.2.0") is newer than `b`, number by number (0.10.0 is newer than 0.9.0).
fn newer_version(a: &str, b: &str) -> bool {
    let parts = |s: &str| s.split(['.', '-']).take(3).map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parts(a) > parts(b)
}

#[cfg(test)]
mod update_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_versions_number_by_number() {
        assert!(newer_version("0.2.0", "0.1.0"));
        assert!(newer_version("0.10.0", "0.9.0"));
        assert!(newer_version("1.0.0", "0.99.99"));
        assert!(!newer_version("0.2.0", "0.2.0"));
        assert!(!newer_version("0.1.9", "0.2.0"));
        assert!(!newer_version("0.2.0-beta", "0.2.0"), "a pre-release of the same version is not newer");
    }

    #[test]
    fn reads_github_answers() {
        let page = format!("https://github.com/{REPO}/releases/tag/v0.3.0");
        let r = update_info(200, &json!({"tag_name": "v0.3.0", "html_url": page, "body": "Notes"}), "0.2.0").unwrap();
        assert_eq!((r["latest"].as_str(), r["newer"].as_bool(), r["url"].as_str()), (Some("0.3.0"), Some(true), Some(page.as_str())));
        let r = update_info(200, &json!({"tag_name": "v0.2.0", "html_url": page}), "0.2.0").unwrap();
        assert_eq!(r["newer"], false);
        // No release yet: up to date, pointing at the releases page.
        let r = update_info(404, &serde_json::Value::Null, "0.2.0").unwrap();
        assert_eq!((r["newer"].as_bool(), r["url"].as_str()), (Some(false), Some(format!("https://github.com/{REPO}/releases").as_str())));
        // A download page elsewhere is never opened: the releases page instead.
        let r = update_info(200, &json!({"tag_name": "v9.0.0", "html_url": "https://evil.example/download"}), "0.2.0").unwrap();
        assert_eq!(r["url"], format!("https://github.com/{REPO}/releases"));
        // Errors: GitHub busy, or a broken answer.
        assert_eq!(update_info(403, &json!({"message": "rate limit"}), "0.2.0").unwrap_err(), "UPDATE_BUSY");
        assert_eq!(update_info(503, &serde_json::Value::Null, "0.2.0").unwrap_err(), "UPDATE_BUSY");
        assert_eq!(update_info(200, &json!({}), "0.2.0").unwrap_err(), "UPDATE_BUSY");
        // The list of releases: the highest published one, pre-releases included, drafts not.
        let list = json!([
            {"tag_name": "v0.4.0", "draft": true, "html_url": page},
            {"tag_name": "v0.3.0", "prerelease": true, "html_url": page},
            {"tag_name": "v0.2.1", "html_url": page},
        ]);
        let r = update_info(200, &list, "0.2.1").unwrap();
        assert_eq!((r["latest"].as_str(), r["newer"].as_bool()), (Some("0.3.0"), Some(true)));
        let r = update_info(200, &json!([]), "0.2.1").unwrap();
        assert_eq!(r["newer"], false);
    }
}

#[tauri::command]
fn load_board(state: tauri::State<AppState>, board: String) -> CmdResult<String> {
    let inner = state.inner.lock().unwrap();
    let cur = inner.cur()?;
    let path = cur.project.board_file(&board).map_err(err)?;
    let xml = board::load_or_create(&path).map_err(err)?;
    cur.known.set(&path, xml.as_bytes());
    Ok(xml)
}

#[tauri::command]
fn save_board(state: tauri::State<AppState>, project: String, board: String, xml: String) -> CmdResult<()> {
    let inner = state.inner.lock().unwrap();
    // A late save from a board that was switched away from must not land in another project.
    match &inner.current {
        Some(cur) if cur.id == project => {
            let path = cur.project.board_file(&board).map_err(err)?;
            // Remembered before writing, so the watcher knows this change is ours.
            cur.known.set(&path, xml.as_bytes());
            board::save(&path, &xml).map_err(err)
        }
        _ => Err("That project is no longer open".into()),
    }
}

// ----- quitting: save first ---------------------------------------------------------

static QUITTING: AtomicBool = AtomicBool::new(false);

/// Asks the window to save, then quit; quits anyway after a few seconds.
fn request_quit(app: &AppHandle) {
    if app.emit("save-and-quit", ()).is_err() {
        quit(app);
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(4));
        quit(&app);
    });
}

fn quit(app: &AppHandle) {
    QUITTING.store(true, Ordering::SeqCst);
    app.exit(0);
}

/// The MCP server (for Claude Code and other agents): on or off, its address and command.
#[tauri::command]
fn mcp_status(server: tauri::State<mcp::Mcp>) -> mcp::Status {
    server.status(None)
}

#[tauri::command]
fn mcp_set(app: AppHandle, server: tauri::State<mcp::Mcp>, enabled: bool, renew: bool) -> mcp::Status {
    server.set(&app, enabled, renew)
}

/// The clipboard's text, for Paste in Patoboard's own right-click menu (the web view can't
/// read the clipboard without asking each time).
#[tauri::command]
fn clipboard_text() -> CmdResult<String> {
    // Each system's own clipboard reader (Linux: Wayland first, then X11).
    let tries: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbpaste", &[])]
    } else if cfg!(windows) {
        &[("powershell", &["-NoProfile", "-Command", "Get-Clipboard -Raw"])]
    } else {
        &[("wl-paste", &["--no-newline"]), ("xclip", &["-o", "-selection", "clipboard"]), ("xsel", &["--clipboard", "--output"])]
    };
    for (program, args) in tries {
        if let Ok(out) = std::process::Command::new(program).args(*args).output() {
            if out.status.success() {
                return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
            }
        }
    }
    Err("Could not read the clipboard: use ⌘V / Ctrl+V instead.".into())
}

/// Called by the window once everything is saved.
#[tauri::command]
fn quit_now(app: AppHandle) {
    quit(&app);
}

// ----- sessions ------------------------------------------------------------------

/// Starts a new topic in a board's conversation.
#[tauri::command]
fn new_topic(state: tauri::State<AppState>, board: String) -> CmdResult<Session> {
    state.inner.lock().unwrap().current()?.new_topic(&board).map_err(err)
}

/// Deletes a source from a board's references (or brings it back): a deleted one is not used again there.
#[tauri::command]
fn set_ref_removed(state: tauri::State<AppState>, board: String, url: String, removed: bool) -> CmdResult<Session> {
    state.inner.lock().unwrap().current()?.set_ref_removed(&format!("board-{board}"), &url, removed).map_err(err)
}

/// Deletes messages from a session (a question and its answer, say).
#[tauri::command]
fn delete_messages(state: tauri::State<AppState>, id: String, start: usize, count: usize) -> CmdResult<Session> {
    state.inner.lock().unwrap().current()?.delete_messages(&id, start, count).map_err(err)
}

/// A board's conversation (each board has its own).
#[tauri::command]
fn board_conversation(state: tauri::State<AppState>, board: String) -> CmdResult<Session> {
    state.inner.lock().unwrap().current()?.board_conversation(&board).map_err(err)
}

#[tauri::command]
fn list_sessions(state: tauri::State<AppState>) -> CmdResult<Vec<SessionSummary>> {
    state.inner.lock().unwrap().current()?.sessions().map_err(err)
}

#[tauri::command]
fn create_session(state: tauri::State<AppState>) -> CmdResult<Session> {
    state.inner.lock().unwrap().current()?.create_session("New session").map_err(err)
}

#[tauri::command]
fn load_session(state: tauri::State<AppState>, id: String) -> CmdResult<Session> {
    state.inner.lock().unwrap().current()?.load_session(&id).map_err(err)
}

#[tauri::command]
fn rename_session(state: tauri::State<AppState>, id: String, title: String) -> CmdResult<Session> {
    if title.trim().is_empty() {
        return Err("The name can't be empty".into());
    }
    state.inner.lock().unwrap().current()?.rename_session(&id, &title).map_err(err)
}

#[tauri::command]
fn delete_session(state: tauri::State<AppState>, id: String) -> CmdResult<()> {
    state.inner.lock().unwrap().current()?.delete_session(&id).map_err(err)
}

#[tauri::command]
fn add_message(
    state: tauri::State<AppState>,
    id: String,
    role: String,
    text: String,
    board: Option<String>,
) -> CmdResult<Session> {
    if text.trim().is_empty() {
        return Err("Empty message".into());
    }
    state
        .inner
        .lock()
        .unwrap()
        .current()?
        .add_message(&id, &role, &text, board.as_deref())
        .map_err(err)
}

/// Keeps the first `keep` messages of a session (to regenerate an answer or edit a question).
#[tauri::command]
fn truncate_session(state: tauri::State<AppState>, id: String, keep: usize) -> CmdResult<Session> {
    state.inner.lock().unwrap().current()?.truncate_session(&id, keep).map_err(err)
}

#[tauri::command]
fn pin_session(state: tauri::State<AppState>, id: String, pinned: bool) -> CmdResult<Session> {
    state.inner.lock().unwrap().current()?.pin_session(&id, pinned).map_err(err)
}

/// The project's files, for @-mentions.
#[tauri::command]
fn list_files(state: tauri::State<AppState>) -> CmdResult<Vec<index::Listed>> {
    let root = state.inner.lock().unwrap().current()?.root().to_path_buf();
    Ok(index::list(&root))
}

#[tauri::command]
fn get_instructions(state: tauri::State<AppState>) -> CmdResult<String> {
    state.inner.lock().unwrap().current()?.instructions().map_err(err)
}

#[tauri::command]
fn set_instructions(state: tauri::State<AppState>, text: String) -> CmdResult<()> {
    state.inner.lock().unwrap().current()?.set_instructions(&text).map_err(err)
}

/// What the AI remembers about the open project, one fact per line.
#[tauri::command]
fn get_memory(state: tauri::State<AppState>) -> CmdResult<String> {
    Ok(state.inner.lock().unwrap().current()?.memory().join("\n"))
}

#[tauri::command]
fn set_memory(state: tauri::State<AppState>, text: String) -> CmdResult<()> {
    let facts: Vec<String> = text.lines().map(|l| l.trim().trim_start_matches("- ").trim()).filter(|l| !l.is_empty()).map(|l| format!("- {l}")).collect();
    state.inner.lock().unwrap().current()?.set_memory(&facts.join("\n")).map_err(err)
}

// ----- files and notes -------------------------------------------------------------

/// Puts dropped or picked files into the project (copying ones from outside the folder).
#[tauri::command]
fn insert_files(state: tauri::State<AppState>, paths: Vec<String>) -> CmdResult<Vec<FileInfo>> {
    let inner = state.inner.lock().unwrap();
    let sources: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    files::bring_in(inner.current()?.root(), &sources).map_err(err)
}

#[tauri::command]
fn file_info(state: tauri::State<AppState>, rels: Vec<String>) -> CmdResult<Vec<FileInfo>> {
    let inner = state.inner.lock().unwrap();
    let root = inner.current()?.root().to_path_buf();
    rels.iter().map(|r| files::info(&root, r).map_err(err)).collect()
}

#[tauri::command]
fn read_text(state: tauri::State<AppState>, rel: String) -> CmdResult<String> {
    files::read_text(state.inner.lock().unwrap().current()?.root(), &rel).map_err(err)
}

#[tauri::command]
fn write_text(state: tauri::State<AppState>, rel: String, text: String) -> CmdResult<()> {
    files::write_text(state.inner.lock().unwrap().current()?.root(), &rel, &text).map_err(err)
}

#[tauri::command]
fn create_note(state: tauri::State<AppState>, title: String) -> CmdResult<FileInfo> {
    let title = if title.trim().is_empty() { "Note".to_string() } else { title };
    files::create_note(state.inner.lock().unwrap().current()?.root(), &title).map_err(err)
}

/// Opens a project file in its default Mac app.
#[tauri::command]
fn open_file(app: AppHandle, state: tauri::State<AppState>, rel: String) -> CmdResult<()> {
    let path = files::resolve(state.inner.lock().unwrap().current()?.root(), &rel).map_err(err)?;
    app.opener().open_path(path.display().to_string(), None::<&str>).map_err(err)
}

/// Shows a project file in Finder.
#[tauri::command]
fn reveal_file(app: AppHandle, state: tauri::State<AppState>, rel: String) -> CmdResult<()> {
    let path = files::resolve(state.inner.lock().unwrap().current()?.root(), &rel).map_err(err)?;
    app.opener().reveal_item_in_dir(path).map_err(err)
}

/// Shows the open project's folder in Finder.
#[tauri::command]
fn reveal_project(app: AppHandle, state: tauri::State<AppState>) -> CmdResult<()> {
    let root = state.inner.lock().unwrap().current()?.root().to_path_buf();
    app.opener().reveal_item_in_dir(root).map_err(err)
}

// ----- history ------------------------------------------------------------------

fn board_rel(board: &str) -> CmdResult<String> {
    if !util::is_safe_name(board) {
        return Err("Bad board id".into());
    }
    Ok(format!(".pboard/boards/{board}.patoboard/diagram.drawio"))
}

/// Saves a version of the project if anything changed. `who`: you, ai, outside or restore.
#[tauri::command]
fn commit_history(state: tauri::State<AppState>, who: String, message: String) -> CmdResult<Option<String>> {
    if !matches!(who.as_str(), "you" | "ai" | "outside" | "restore") {
        return Err("Bad author".into());
    }
    state.inner.lock().unwrap().cur()?.history.commit(&who, &message).map_err(err)
}

#[tauri::command]
fn history_log(state: tauri::State<AppState>, board: Option<String>) -> CmdResult<Vec<Version>> {
    let inner = state.inner.lock().unwrap();
    let path = board.as_deref().map(board_rel).transpose()?;
    inner.cur()?.history.log(path.as_deref(), 200).map_err(err)
}

#[tauri::command]
fn board_at(state: tauri::State<AppState>, version: String, board: String) -> CmdResult<String> {
    state.inner.lock().unwrap().cur()?.history.file_at(&version, &board_rel(&board)?).map_err(err)
}

/// Puts an old version back as the current board (itself saved as a new version).
#[tauri::command]
fn restore_board(state: tauri::State<AppState>, version: String, board: String, label: String) -> CmdResult<String> {
    let inner = state.inner.lock().unwrap();
    let cur = inner.cur()?;
    // The board as it is now is kept in history first, so a restore can be undone.
    cur.history.commit("you", "Before restoring").map_err(err)?;
    let xml = cur.history.file_at(&version, &board_rel(&board)?).map_err(err)?;
    let path = cur.project.board_file(&board).map_err(err)?;
    cur.known.set(&path, xml.as_bytes());
    board::save(&path, &xml).map_err(err)?;
    cur.history.commit("restore", &format!("Restored the version from {label}")).map_err(err)?;
    Ok(xml)
}

/// Makes a new board from an old version of a board.
#[tauri::command]
fn copy_board_version(state: tauri::State<AppState>, version: String, board: String, title: String) -> CmdResult<BoardInfo> {
    let inner = state.inner.lock().unwrap();
    let cur = inner.cur()?;
    let xml = cur.history.file_at(&version, &board_rel(&board)?).map_err(err)?;
    let info = cur.project.create_board(&title).map_err(err)?;
    board::save(&cur.project.board_file(&info.id).map_err(err)?, &xml).map_err(err)?;
    Ok(info)
}

// ----- settings ------------------------------------------------------------------

#[tauri::command]
fn get_settings(state: tauri::State<AppState>) -> Settings {
    state.inner.lock().unwrap().store.settings.clone()
}

#[tauri::command]
fn set_settings(state: tauri::State<AppState>, settings: Settings) -> CmdResult<()> {
    let mut inner = state.inner.lock().unwrap();
    let last = inner.store.settings.last_project.clone();
    inner.store.settings = Settings { last_project: last, ..settings };
    inner.store.save_settings().map_err(err)
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .on_window_event(|window, event| {
            // Closing the window hides it: Patoboard keeps running in the menu bar (and its
            // MCP server keeps answering). Quit from the menu-bar icon or with ⌘Q.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .setup(|app| {
            let dir = app.path().data_dir()?.join("Patoboard");
            let store = Store::load(dir.clone())?;
            // An engine left by a Patoboard that was force-quit or crashed still holds a model
            // in memory: free it now, not only when the next question loads a model.
            engine::stop_left_over(&dir.join("logs/engine.pid"));
            app.manage(ai::Ai::new(dir.clone(), app.path().home_dir()?)?);
            // The MCP server for agents like Claude Code, when it is turned on.
            let server = mcp::Mcp::new(&dir);
            let config = server.config();
            if config.enabled && !config.token.is_empty() {
                if let Err(e) = server.start(app.handle(), config.token) {
                    eprintln!("{e}");
                }
            }
            app.manage(server);
            let mut inner = Inner { app: app.handle().clone(), store, current: None };
            // `patoboard <folder>` opens that folder as a project.
            if let Some(folder) = std::env::args().nth(1).filter(|a| !a.starts_with('-')) {
                if let Err(e) = inner.add(Path::new(&folder)) {
                    eprintln!("Could not open {folder}: {e}");
                }
            }
            app.manage(AppState { inner: Mutex::new(inner) });

            let menu = Menu::with_items(
                app,
                &[
                    &MenuItem::with_id(app, "open", "Open Patoboard", true, None::<&str>)?,
                    &PredefinedMenuItem::separator(app)?,
                    &MenuItem::with_id(app, "quit", "Quit Patoboard", true, None::<&str>)?,
                ],
            )?;
            let mut tray = TrayIconBuilder::with_id("patoboard").menu(&menu).show_menu_on_left_click(true).tooltip("Patoboard");
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.on_menu_event(|app, e| match e.id().as_ref() {
                "open" => show_main(app),
                "quit" => request_quit(app),
                _ => {}
            })
            .build(app)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_projects,
            startup,
            add_project,
            open_project,
            remove_project,
            rename_project,
            locate_project,
            create_board,
            load_board,
            save_board,
            list_sessions,
            new_topic,
            board_conversation,
            delete_messages,
            app_version,
            write_code_file,
            run_code_file,
            check_update,
            set_ref_removed,
            quit_now,
            mcp_status,
            mcp_set,
            create_session,
            load_session,
            rename_session,
            delete_session,
            add_message,
            truncate_session,
            pin_session,
            get_instructions,
            set_instructions,
            get_memory,
            set_memory,
            ai::ai_overview,
            ai::model_download,
            ai::model_pause,
            ai::model_discard,
            ai::model_add_file,
            ai::model_remove,
            ai::model_set_default,
            ai::model_set_vision,
            ai::engine_download,
            ai::ai_reply,
            ai::ai_stop,
            ai::ai_edits_done,
            ai::summarize_session,
            ai::speech_overview,
            ai::speech_download,
            ai::speech_remove,
            ai::transcribe,
            ai::speaker_notes,
            list_files,
            list_templates,
            list_boards,
            rename_board,
            project_details,
            delete_project,
            duplicate_board,
            delete_board,
            clip_link,
            open_url,
            save_export,
            save_text_export,
            session_markdown,
            export_project_zip,
            get_settings,
            set_settings,
            insert_files,
            file_info,
            read_text,
            write_text,
            create_note,
            open_file,
            reveal_file,
            clipboard_text,
            reveal_project,
            commit_history,
            history_log,
            board_at,
            restore_board,
            copy_board_version,
        ])
        .build(tauri::generate_context!())
        .expect("error while starting Patoboard")
        .run(|app, event| {
            // The AI engine is a separate process: stop it with the app.
            match event {
                tauri::RunEvent::Exit => app.state::<ai::Ai>().shutdown(),
                // ⌘Q: the window saves first (the board's last change, a note being edited,
                // the history version), then calls `quit_now`.
                tauri::RunEvent::ExitRequested { api, code, .. } if code.is_none() && !QUITTING.load(Ordering::SeqCst) => {
                    api.prevent_exit();
                    request_quit(app);
                }
                // A click on the Dock icon brings the window back (the Dock is macOS only).
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Reopen { .. } => show_main(app),
                _ => {}
            }
        });
}
