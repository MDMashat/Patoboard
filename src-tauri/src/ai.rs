//! The AI commands: the model manager, the engine, and chat answers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

use crate::engine::{self, Engine, EngineInfo};
use crate::models::{self, CatalogModel, Found, Model, Models};
use crate::project::{Message, Project, Ref, Session, Usage, UsagePart};
use crate::{agent, chat, download, index, summary, tools, util, AppState, CmdResult};

pub struct Ai {
    app_dir: PathBuf,
    home: PathBuf,
    models: Mutex<Models>,
    engine: tokio::sync::Mutex<Engine>,
    /// Answers being written, by request id: set the flag to stop one.
    runs: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Downloads in progress, by id (a catalog id, a file name, or "engine").
    downloads: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Answers waiting for the board to apply their edits, by request id.
    pub(crate) edit_waiters: Mutex<HashMap<String, tokio::sync::oneshot::Sender<serde_json::Value>>>,
    /// The speech model, once loaded (loading takes a moment).
    whisper: Mutex<Option<crate::voice::Loaded>>,
    client: reqwest::Client,
}

impl Ai {
    pub fn new(app_dir: PathBuf, home: PathBuf) -> std::io::Result<Self> {
        Ok(Self {
            models: Mutex::new(Models::load(&app_dir)?),
            app_dir,
            home,
            engine: tokio::sync::Mutex::new(Engine::default()),
            runs: Mutex::default(),
            downloads: Mutex::default(),
            edit_waiters: Mutex::default(),
            whisper: Mutex::default(),
            client: download::client(),
        })
    }

    fn engine_info(&self) -> Option<EngineInfo> {
        engine::find(&self.app_dir, &self.home)
    }

    /// Stops the engine when the app quits.
    pub fn shutdown(&self) {
        if let Ok(mut e) = self.engine.try_lock() {
            e.stop();
        }
    }
}

#[derive(Serialize)]
struct ModelView {
    #[serde(flatten)]
    model: Model,
    /// False when its file was moved or deleted.
    exists: bool,
    /// It can see images (it has its image encoder).
    vision: bool,
}

#[derive(Serialize)]
struct CatalogView {
    #[serde(flatten)]
    model: &'static CatalogModel,
    /// The installed model made from this download, if any.
    installed: Option<String>,
    /// Bytes already downloaded of an unfinished download.
    partial: u64,
    downloading: bool,
}

#[derive(Serialize)]
pub struct Overview {
    engine: Option<EngineInfo>,
    engine_running: bool,
    ram_gb: u64,
    recommended: &'static str,
    models: Vec<ModelView>,
    default: Option<String>,
    /// The image model's setting ("off", a model id, or none for automatic) and the model used.
    vision_choice: Option<String>,
    vision_model: Option<String>,
    catalog: Vec<CatalogView>,
    found: Vec<Found>,
    downloading: Vec<String>,
}

#[tauri::command]
pub async fn ai_overview(ai: tauri::State<'_, Ai>) -> CmdResult<Overview> {
    let engine_running = ai.engine.lock().await.is_running();
    let downloading: Vec<String> = ai.downloads.lock().unwrap().keys().cloned().collect();
    let found_all = models::find_on_mac(&ai.home);
    let m = ai.models.lock().unwrap();
    let ram = models::ram_gb();
    let catalog = models::CATALOG
        .iter()
        .map(|c| {
            let (part, _) = m.download_paths(c.file);
            CatalogView {
                model: c,
                installed: m.data.models.iter().find(|x| x.catalog.as_deref() == Some(c.id)).map(|x| x.id.clone()),
                partial: std::fs::metadata(part).map(|x| x.len()).unwrap_or(0),
                downloading: downloading.iter().any(|d| d == c.id),
            }
        })
        .collect();
    Ok(Overview {
        engine: ai.engine_info(),
        engine_running,
        ram_gb: ram,
        recommended: models::recommended(ram).id,
        models: m
            .data
            .models
            .iter()
            .map(|x| ModelView { exists: x.path.is_file(), vision: x.mmproj.as_ref().is_some_and(|p| p.is_file()), model: x.clone() })
            .collect(),
        default: m.default_model().map(|x| x.id.clone()),
        vision_choice: m.data.vision.clone(),
        vision_model: m.vision_model().map(|x| x.id.clone()),
        catalog,
        found: found_all.into_iter().filter(|f| !m.data.models.iter().any(|x| x.path == f.path)).collect(),
        downloading,
    })
}

fn progress_event(app: &AppHandle, id: &str, state: &str, done: u64, total: u64, error: Option<&str>) {
    let _ = app.emit(
        "download-progress",
        json!({"id": id, "state": state, "done": done, "total": total, "error": error}),
    );
}

/// Starts (or resumes) downloading a model: a tested one by `catalog` id, or any
/// Hugging Face `.gguf` link. Progress arrives as `download-progress` events.
#[tauri::command]
pub async fn model_download(
    app: AppHandle,
    ai: tauri::State<'_, Ai>,
    catalog: Option<String>,
    link: Option<String>,
) -> CmdResult<String> {
    let (id, name, url, file, size, sha) = if let Some(cid) = catalog {
        let c = models::catalog(&cid).ok_or("Unknown model")?;
        (c.id.to_string(), c.name.to_string(), c.url(), c.file.to_string(), Some(c.size), Some(c.sha256.to_string()))
    } else {
        let link = link.ok_or("Nothing to download")?;
        let (_repo, _rev, file, url) =
            models::parse_hf_link(&link).ok_or("Paste a Hugging Face link to a .gguf file")?;
        let (size, sha) = download::hf_file_info(&ai.client, &url).await?;
        let file = file.rsplit('/').next().unwrap_or(&file).to_string();
        let name = file.trim_end_matches(".gguf").to_string();
        (file.clone(), name, url, file, Some(size).filter(|s| *s > 0), sha)
    };
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut d = ai.downloads.lock().unwrap();
        if d.contains_key(&id) {
            return Ok(id);
        }
        d.insert(id.clone(), cancel.clone());
    }
    let (_, dest) = ai.models.lock().unwrap().download_paths(&file);
    let catalog_id = models::catalog(&id).map(|c| c.id);
    let encoder = models::catalog(&id).and_then(|c| c.mmproj.map(|m| (c, m)));
    let task_id = id.clone();
    tauri::async_runtime::spawn(async move {
        let ai = app.state::<Ai>();
        let mut last_total = 0;
        // A vision model's image encoder comes first; the progress bar covers both files.
        let (mut result, mut mmproj_path, mut offset) = (Ok(()), None, 0u64);
        if let Some((c, (mfile, msize, msha))) = encoder {
            let (_, mdest) = ai.models.lock().unwrap().download_paths(mfile);
            let url = format!("https://huggingface.co/{}/resolve/main/{mfile}", c.repo);
            let all = msize + c.size;
            result = download::download(&ai.client, &url, &mdest, Some(msize), Some(msha), &cancel, |done, _| {
                progress_event(&app, &task_id, "downloading", done, all, None);
            })
            .await;
            mmproj_path = Some(mdest);
            offset = msize;
        }
        if result.is_ok() {
            result = download::download(&ai.client, &url, &dest, size, sha.as_deref(), &cancel, |done, total| {
                last_total = total + offset;
                progress_event(&app, &task_id, "downloading", done + offset, total + offset, None);
            })
            .await;
        }
        ai.downloads.lock().unwrap().remove(&task_id);
        match result {
            Ok(()) => {
                let mut models = ai.models.lock().unwrap();
                let added = models.add(&name, &dest, "download", catalog_id).and_then(|m| {
                    if let Some(p) = &mmproj_path {
                        models.set_mmproj(&m.id, p)?;
                    }
                    Ok(m)
                });
                drop(models);
                match added {
                    Ok(_) => progress_event(&app, &task_id, "done", last_total, last_total, None),
                    Err(e) => progress_event(&app, &task_id, "error", 0, 0, Some(&e.to_string())),
                }
            }
            Err(e) if e == download::PAUSED => progress_event(&app, &task_id, "paused", 0, 0, None),
            Err(e) => progress_event(&app, &task_id, "error", 0, 0, Some(&e)),
        }
    });
    Ok(id)
}

/// Pauses a download; its part stays on disk so it can resume later.
#[tauri::command]
pub fn model_pause(ai: tauri::State<Ai>, id: String) {
    if let Some(flag) = ai.downloads.lock().unwrap().get(&id) {
        flag.store(true, Ordering::Relaxed);
    }
}

/// Deletes an unfinished download of a tested model.
#[tauri::command]
pub fn model_discard(ai: tauri::State<Ai>, catalog: String) -> CmdResult<()> {
    let c = models::catalog(&catalog).ok_or("Unknown model")?;
    let (part, _) = ai.models.lock().unwrap().download_paths(c.file);
    match std::fs::remove_file(part) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Uses a `.gguf` file that is already on the Mac (picked, or found in another app), where it is.
#[tauri::command]
pub fn model_add_file(ai: tauri::State<Ai>, path: String, name: Option<String>, source: Option<String>) -> CmdResult<Model> {
    let path = PathBuf::from(path);
    if path.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()) != Some("gguf".into()) {
        return Err("Choose a .gguf model file".into());
    }
    let name = name.unwrap_or_else(|| path.file_stem().and_then(|s| s.to_str()).unwrap_or("Model").to_string());
    let source = source.unwrap_or_else(|| "file".into());
    ai.models.lock().unwrap().add(&name, &path, &source, None).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn model_remove(ai: tauri::State<'_, Ai>, id: String) -> CmdResult<()> {
    // The engine may have this model (or its image encoder) open, as the main model or to
    // describe a picture: stop it first. The next question starts it again.
    ai.engine.lock().await.stop();
    ai.models.lock().unwrap().remove(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn model_set_default(ai: tauri::State<'_, Ai>, id: String) -> CmdResult<()> {
    ai.models.lock().unwrap().set_default(&id).map_err(|e| e.to_string())?;
    // The next question starts the engine with the new model.
    ai.engine.lock().await.stop();
    Ok(())
}

/// Chooses the model that looks at pictures for the main model: an id, "off", or none (automatic).
#[tauri::command]
pub fn model_set_vision(ai: tauri::State<'_, Ai>, choice: Option<String>) -> CmdResult<()> {
    ai.models.lock().unwrap().set_vision(choice.as_deref()).map_err(|e| e.to_string())
}

/// Downloads the AI engine from llama.cpp's GitHub releases (id "engine" in progress events).
#[tauri::command]
pub async fn engine_download(app: AppHandle, ai: tauri::State<'_, Ai>) -> CmdResult<()> {
    let cancel = Arc::new(AtomicBool::new(false));
    if ai.downloads.lock().unwrap().insert("engine".into(), cancel.clone()).is_some() {
        return Ok(());
    }
    tauri::async_runtime::spawn(async move {
        let ai = app.state::<Ai>();
        let result = engine::download_engine(&ai.client, &ai.app_dir, &cancel, |done, total| {
            progress_event(&app, "engine", "downloading", done, total, None);
        })
        .await;
        ai.downloads.lock().unwrap().remove("engine");
        match result {
            Ok(_) => progress_event(&app, "engine", "done", 0, 0, None),
            Err(e) if e == download::PAUSED => progress_event(&app, "engine", "paused", 0, 0, None),
            Err(e) => progress_event(&app, "engine", "error", 0, 0, Some(&e)),
        }
    });
    Ok(())
}

/// What one answer needs from the open project, read while holding the app lock briefly.
struct Ask {
    root: PathBuf,
    project_name: String,
    board_title: String,
    board_xml: String,
    instructions: String,
    memory: Vec<String>,
    session: Session,
    thinking: bool,
    ctx: u32,
    search: bool,
    web: bool,
    autocompact: bool,
    length: String,
    answer_lang: String,
    sources: crate::websearch::Sources,
    code: bool,
    language: String,
}

fn gather(state: &AppState, project: &str, session: &str, board: &str) -> CmdResult<Ask> {
    let inner = state.inner.lock().unwrap();
    let cur = inner.cur()?;
    if cur.id != project {
        return Err("That project is no longer open".into());
    }
    let p = &cur.project;
    let board_title = p
        .boards()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|b| b.id == board)
        .map(|b| b.title)
        .unwrap_or_else(|| board.to_string());
    let board_xml = std::fs::read_to_string(p.board_file(board).map_err(|e| e.to_string())?).unwrap_or_default();
    Ok(Ask {
        root: p.root().to_path_buf(),
        project_name: inner.store.find(project).map(|e| e.name.clone()).unwrap_or_default(),
        board_title,
        board_xml,
        instructions: p.instructions().unwrap_or_default(),
        memory: p.memory(),
        session: p.load_session(session).map_err(|e| e.to_string())?,
        thinking: inner.store.settings.ai_thinking,
        search: inner.store.settings.ai_search,
        web: inner.store.settings.ai_web,
        autocompact: inner.store.settings.ai_autocompact,
        length: inner.store.settings.ai_length.clone(),
        answer_lang: inner.store.settings.ai_answer_lang.clone(),
        sources: crate::websearch::Sources {
            wikipedia: inner.store.settings.src_wikipedia,
            wikidata: inner.store.settings.src_wikidata,
            pubmed: inner.store.settings.src_pubmed,
            openalex: inner.store.settings.src_openalex,
        },
        code: inner.store.settings.code_enabled,
        language: inner.store.settings.language.clone(),
        ctx: inner.store.settings.ai_context.clamp(8192, 131072),
    })
}

/// Writes the AI's answer to the last message of a session. The answer streams in as
/// `ai-delta` events and is saved to the session when it ends (also when stopped).
/// Errors "NO_MODEL" and "NO_ENGINE" mean setup is needed.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn ai_reply(
    app: AppHandle,
    ai: tauri::State<'_, Ai>,
    state: tauri::State<'_, AppState>,
    project: String,
    session: String,
    board: String,
    selected: Vec<String>,
    request: String,
    images: Option<Vec<String>>,
) -> CmdResult<Session> {
    let ask = gather(&state, &project, &session, &board)?;
    let images = images.unwrap_or_default();
    if ask.session.messages.last().map(|m| m.role.as_str()) != Some("user") {
        return Err("There is no question to answer".into());
    }
    let model = ai.models.lock().unwrap().default_model().cloned().ok_or("NO_MODEL")?;
    let server = ai.engine_info().ok_or("NO_ENGINE")?;

    let cancel = Arc::new(AtomicBool::new(false));
    ai.runs.lock().unwrap().insert(request.clone(), cancel.clone());
    // Auto-compact: a conversation about to fill the model's memory has its older part
    // summarised, so the same conversation can go on.
    let mut ask = ask;
    if ask.autocompact {
        match compact_if_full(&app, &ai, &ask, &model, &server.path, &request, &cancel).await {
            Ok(Some(s)) => ask.session = s,
            Ok(None) => {}
            Err(e) => eprintln!("compacting failed: {e}"),
        }
    }
    let result = answer(&app, &ai, &ask, &model, &server.path, &selected, &request, &images, &cancel).await;
    ai.runs.lock().unwrap().remove(&request);
    let out = result?;
    let (text, stopped, edits, sources, usage) = (out.text, out.stopped, out.edits, out.sources, out.usage);
    // The board's references: every page or article this answer used, with what is known of it.
    let now = util::now_ms();
    let new_refs: Vec<Ref> = sources
        .iter()
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .map(|s| out.refs.iter().find(|r| &r.url == s).cloned().unwrap_or_else(|| Ref::from_url(s, now)))
        .collect();
    if !new_refs.is_empty() && !(text.is_empty() && edits.is_empty()) {
        let _ = Project::open(&ask.root).and_then(|p| p.add_refs(&session, &new_refs));
    }

    if text.is_empty() && edits.is_empty() {
        // Stopped before a word was written: nothing to keep.
        return Project::open(&ask.root).and_then(|p| p.load_session(&session)).map_err(|e| e.to_string());
    }
    Project::open(&ask.root)
        .and_then(|p| p.add_answer(&session, &text, &model.name, stopped, &edits, &sources, usage))
        .map_err(|e| e.to_string())
}

/// The @-mentioned files of the last question, with their text cut to share `budget` characters.
/// Returns ((path, text) pairs, the paths, notes about mentions that are not files).
fn mentioned_files(root: &Path, listed: &[index::Listed], question: &str, budget: usize) -> (Vec<(String, String)>, Vec<String>) {
    let mut found: Vec<&index::Listed> = Vec::new();
    for m in index::mentions(question) {
        if let Ok(f) = index::find_file(listed, &m) {
            if !found.iter().any(|x| x.rel == f.rel) {
                found.push(f);
            }
        }
    }
    let each = budget / found.len().max(1);
    let mut out = Vec::new();
    for f in &found {
        let text = match index::extract(&root.join(&f.rel)) {
            Ok(Some(t)) if !t.trim().is_empty() => {
                let total = t.chars().count();
                if total > each {
                    format!(
                        "{}\n[… cut here: the file has {total} characters. Read the rest with read_file(\"{}\", part=2…).]",
                        index::cut(&t, each),
                        f.rel
                    )
                } else {
                    t
                }
            }
            Ok(Some(_)) => "(This file has no readable text, e.g. a scanned PDF.)".into(),
            Ok(None) if f.kind == "image" => "(An image. If you can see images it is attached to the message; otherwise say you can't see it.)".into(),
            Ok(None) => format!("(A {} file: you can't see its content; say so if it matters.)", f.kind),
            Err(e) => format!("(It could not be read: {e}.)"),
        };
        out.push((f.rel.clone(), text));
    }
    let rels = found.iter().map(|f| f.rel.clone()).collect();
    (out, rels)
}

/// The answer: its text, whether it was stopped, board edits and the files used.
#[allow(clippy::too_many_arguments)]
async fn answer(
    app: &AppHandle,
    ai: &Ai,
    ask: &Ask,
    model: &Model,
    server: &Path,
    selected: &[String],
    request: &str,
    images: &[String],
    cancel: &AtomicBool,
) -> CmdResult<agent::Outcome> {
    let status = |s: &str| {
        let _ = app.emit("ai-status", json!({"request": request, "state": s, "model": model.name}));
    };
    let stopped = || agent::Outcome { text: String::new(), stopped: true, edits: Vec::new(), sources: Vec::new(), labels: Vec::new(), ..Default::default() };

    let board_summary = summary::summarize(&ask.board_xml, selected);
    let root = ask.root.clone();
    let listed = tokio::task::spawn_blocking(move || index::list(&root)).await.unwrap_or_default();
    let question = ask.session.messages.last().map(|m| m.text.clone()).unwrap_or_default();
    // Mentioned files get up to ~40% of the model's memory (about 3 characters per token).
    let budget = ask.ctx as usize * 3 * 2 / 5;
    let (root2, listed2) = (ask.root.clone(), listed.clone());
    let mentioned_images: Vec<String> = index::mentions(&ask.session.messages.last().map(|m| m.text.clone()).unwrap_or_default())
        .iter()
        .filter_map(|m| index::find_file(&listed, m).ok())
        .filter(|f| f.kind == "image" && f.size < 8_000_000)
        .map(|f| f.rel.clone())
        .collect();
    let (mut mentioned, mentioned_rels) =
        tokio::task::spawn_blocking(move || mentioned_files(&root2, &listed2, &question, budget)).await.unwrap_or_default();
    for rel in &mentioned_rels {
        let _ = app.emit("ai-source", json!({"request": request, "rel": rel}));
    }
    let file_list: Vec<String> = if ask.search { listed.iter().map(|l| l.rel.clone()).collect() } else { Vec::new() };
    // With "All project files" on, the question is looked up in the files first.
    let passages = if ask.search {
        status("searching");
        let (root, q) = (ask.root.clone(), ask.session.messages.last().map(|m| m.text.clone()).unwrap_or_default());
        tokio::task::spawn_blocking(move || agent::retrieve(&root, &q, 4)).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut sources = mentioned_rels.clone();
    for (rel, _) in &passages {
        if !sources.contains(rel) {
            let _ = app.emit("ai-source", json!({"request": request, "rel": rel}));
            sources.push(rel.clone());
        }
    }
    // "Remember that…" saves the fact in the project's memory (no tool call: small models
    // forget to call one), and every later answer knows it.
    let mut memory = ask.memory.clone();
    let remembered = fact_to_remember(&ask.session.messages.last().map(|m| m.text.clone()).unwrap_or_default());
    if let Some(fact) = &remembered {
        if Project::open(&ask.root).and_then(|p| p.remember(fact)).is_ok() {
            let rel = format!("memory:{fact}");
            let _ = app.emit("ai-source", json!({"request": request, "rel": rel}));
            sources.push(rel);
            memory.push(fact.clone());
        }
    }
    // Links pasted in the message are read: you asked about them.
    let question_text = ask.session.messages.last().map(|m| m.text.clone()).unwrap_or_default();
    for url in links_in(&question_text).into_iter().take(3) {
        let host = url.split('/').nth(2).unwrap_or("").trim_start_matches("www.").to_string();
        let _ = app.emit("ai-status", json!({"request": request, "state": "reading", "detail": host, "model": model.name}));
        match crate::web::fetch(&url).await {
            Ok(page) => {
                let text = format!("{}\n{}\n{}", page.title, page.description, page.text);
                mentioned.push((url.clone(), index::cut(&text, (budget / 3).max(2000))));
                let _ = app.emit("ai-source", json!({"request": request, "rel": url}));
                sources.push(url);
            }
            Err(e) => mentioned.push((url.clone(), format!("(The page could not be opened: {e}. Say so.)"))),
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(stopped());
        }
    }
    // Looking facts up on Wikipedia (only when turned on in Settings): when the request asks
    // for it, or needs real-world facts the model would otherwise guess.
    let mut web: Vec<(String, String, String)> = Vec::new();
    // What each source's reference says (for the board's list in Assets).
    let mut cites: Vec<Ref> = Vec::new();
    if ask.web && remembered.is_none() && !question_text.trim().is_empty() && links_in(&question_text).is_empty() {
        let port = {
            let mut engine = ai.engine.lock().await;
            if !engine.is_running() {
                status("loading");
            }
            let log = ai.app_dir.join("logs/engine.log");
            engine.ensure_with(server, &model.path, model.mmproj.as_deref().filter(|p| p.is_file()), ask.ctx, &log).await?
        };
        let one = [json!({"role": "user", "content": question_text})];
        // An edit of what is on the board ("add Get bonus after Get coffee") needs no facts from
        // the web: pages looked up for it only got cited for nothing.
        let edits_board = tools::wants_change(&question_text) && edits_existing_shapes(&question_text, &ask.board_xml);
        // "Explain the steps of the chart on the board": the answer is on the board, not on the web.
        let about_board = about_the_board(&question_text) && !tools::wants_change(&question_text) && !board_summary.trim().is_empty();
        let wanted = crate::websearch::asks_to_search(&question_text)
            || !edits_board && !about_board && agent::needs_real_facts(port, &one, cancel).await;
        if wanted && !cancel.load(Ordering::Relaxed) {
            let shown = |site: &str, q: &str| {
                let _ = app.emit("ai-status", json!({"request": request, "state": "web", "detail": q, "site": site, "model": model.name}));
            };
            let removed: Vec<String> = ask.session.refs.iter().filter(|r| r.removed).map(|r| r.url.clone()).collect();
            for h in agent::web_look_up(port, &question_text, &removed, ask.sources, cancel, shown).await {
                let _ = app.emit("ai-source", json!({"request": request, "rel": h.url}));
                sources.push(h.url.clone());
                cites.push(h.cite.clone());
                web.push((h.title, h.url, h.text));
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(stopped());
        }
    }
    // Web pages are numbered across the whole conversation (as the Assets tab lists them),
    // so [2] means the same page in every answer.
    let refs = references(&ask.session, &sources);
    // The sources must fit in what is left of the model's memory: with a small memory they are
    // cut shorter, and the last ones dropped if even that isn't enough.
    if !web.is_empty() {
        let base = chat::system_prompt(&chat::Context {
            project: &ask.project_name,
            board_title: &ask.board_title,
            board_summary: &board_summary,
            instructions: &ask.instructions,
            today: "",
            language: &ask.language,
            mentioned: &mentioned,
            file_list: &file_list,
            passages: &passages,
            web: &[],
            web_numbers: &[],
            memory: &memory,
        });
        let tools_json = tools::definitions(ask.search, true).to_string();
        let fixed = chat::estimate_tokens(&base) + chat::estimate_tokens(&tools_json) + chat::estimate_tokens(&question_text);
        let before: Vec<String> = web.iter().map(|w| w.1.clone()).collect();
        fit_sources(&mut web, ask.ctx as usize, fixed);
        // A source left out was not used: it isn't cited or listed either.
        let dropped: Vec<String> = before.into_iter().filter(|u| !web.iter().any(|w| &w.1 == u)).collect();
        sources.retain(|s| !dropped.contains(s));
        cites.retain(|c| !dropped.contains(&c.url));
    }
    let web_numbers: Vec<usize> = web.iter().map(|(_, url, _)| refs.iter().position(|r| r == url).map_or(0, |i| i + 1)).collect();
    let mut system = chat::system_prompt(&chat::Context {
        project: &ask.project_name,
        board_title: &ask.board_title,
        board_summary: &board_summary,
        instructions: &ask.instructions,
        today: &util::date_string(util::now_ms()),
        language: &ask.language,
        mentioned: &mentioned,
        file_list: &file_list,
        passages: &passages,
        web: &web,
        web_numbers: &web_numbers,
        memory: &memory,
    });
    if let Some(fact) = &remembered {
        system.push_str(&format!("\n\nYou just saved this to the project's memory, as the user asked: \"{fact}\". Confirm it in one short sentence."));
    }
    // Settings → Answers: how long, and in which language.
    system.push_str(&answer_style(&ask.length, &ask.answer_lang));
    if model.mmproj.as_ref().is_some_and(|p| p.is_file()) {
        system.push_str("\n\nYou can see images. Images attached to the user's message are the part of the board they selected, \
                         or image files they mentioned. Describe what you see when it helps; don't guess what you can't see.");
    }
    // The pictures: the selection on the board (from the window) and image files you @mentioned.
    let mut urls: Vec<String> = images.iter().filter(|u| u.starts_with("data:image/")).take(4).cloned().collect();
    for rel in &mentioned_images {
        if let Some(u) = image_data_url(&ask.root.join(rel)) {
            urls.push(u);
        }
    }
    let vision = model.mmproj.as_ref().is_some_and(|p| p.is_file());
    // A main model that can't see gets them described by the image model first, as text:
    // the image model is better at seeing, the main model at thinking and editing.
    let mut described = None;
    if !vision && !urls.is_empty() {
        let looker = ai.models.lock().unwrap().vision_model().cloned();
        if let Some(looker) = looker {
            let _ = app.emit("ai-status", json!({"request": request, "state": "looking", "model": looker.name}));
            let question = ask.session.messages.last().map(|m| m.text.as_str()).unwrap_or("");
            match describe_images(ai, server, &looker, &urls, question, ask.ctx, cancel).await {
                Ok(d) if !d.trim().is_empty() => described = Some((looker.name.clone(), d)),
                Ok(_) => {}
                Err(e) => eprintln!("image model failed: {e}"),
            }
            if cancel.load(Ordering::Relaxed) {
                return Ok(stopped());
            }
        }
    }
    if let Some((who, _)) = &described {
        system.push_str(&format!(
            "\n\nThe pictures attached to the user's message (the part of the board they selected, or image files they \
             mentioned) were described for you by {who}, an image model; the description is at the end of their message. \
             Use it like the picture itself, and say so if it doesn't show what you need."
        ));
    }
    // After auto-compact the model sees the summary in place of the older messages.
    let compacted = ask.session.compacted.min(ask.session.messages.len());
    let compact_note = ask.session.compact.as_deref().filter(|_| compacted > 0).map(|c| {
        format!("\n\nEarlier in this conversation (summarised to save memory): {c}")
    });
    if let Some(note) = &compact_note {
        system.push_str(note);
    }
    let history = &ask.session.messages[compacted..];
    let mut messages = chat::build(&system, history, ask.ctx as usize, ask.session.summary.as_deref().filter(|_| compacted == 0));
    if let Some((who, text)) = &described {
        if let Some(last) = messages.iter_mut().rev().find(|m| m["role"] == "user") {
            let q = last["content"].as_str().unwrap_or("").to_string();
            last["content"] = json!(format!("{q}\n\n[What the attached pictures show, described by {who}:]\n{}", text.trim()));
        }
    }
    // A main model that can see gets the pictures themselves.
    if vision && !urls.is_empty() {
        if let Some(last) = messages.iter_mut().rev().find(|m| m["role"] == "user") {
            let text = last["content"].as_str().unwrap_or("").to_string();
            let mut parts = vec![json!({"type": "text", "text": text})];
            parts.extend(urls.iter().map(|u| json!({"type": "image_url", "image_url": {"url": u}})));
            last["content"] = json!(parts);
        }
    }
    // The main model (after the image model, if it looked).
    let port = {
        let mut engine = ai.engine.lock().await;
        if !engine.is_running() || described.is_some() {
            status("loading");
        }
        let log = ai.app_dir.join("logs/engine.log");
        // A vision model is started with its image encoder.
        let mmproj = model.mmproj.as_deref().filter(|p| p.is_file());
        engine.ensure_with(server, &model.path, mmproj, ask.ctx, &log).await?
    };
    if cancel.load(Ordering::Relaxed) {
        return Ok(stopped());
    }
    status("thinking");
    // A family tree, with looking facts up on: drawn from Wikidata's parent → child records,
    // exactly, instead of a small model's guesses from page text.
    if ask.web && remembered.is_none() && crate::wikidata::wants_family_tree(&question_text) {
        if let Some(out) = wikidata_tree(app, ai, request, port, &question_text, &ask.board_xml, &listed, &model.name, sources.clone(), cancel).await {
            return Ok(out);
        }
    }
    let board = tools::Board::from_xml(&ask.board_xml);
    let shape_ids: Vec<String> = board.items.iter().map(|i| i.id.clone()).collect();
    let mut out = agent::run(
        port,
        messages,
        board,
        agent::Files { root: ask.root.clone(), listed, search: ask.search, ctx: ask.ctx as usize, code: ask.code },
        sources,
        ask.thinking,
        cancel,
        |event: &str, mut payload: serde_json::Value| {
            payload["request"] = json!(request);
            if event == "ai-status" {
                payload["model"] = json!(model.name);
            }
            let _ = app.emit(event, payload);
        },
        |calls: Vec<serde_json::Value>| apply_on_board(app, ai, request, calls, cancel),
    )
    .await?;
    // Shape ids are internal: small models still write "Ship (s6)". Take them out.
    out.text = without_ids(&out.text, &shape_ids);
    let parts = UsageParts {
        board: board_summary.clone(),
        files: mentioned.iter().map(|(r, t)| format!("{r}\n{t}")).chain(passages.iter().map(|(r, t)| format!("{r}\n{t}"))).chain(file_list.iter().cloned()).collect::<Vec<_>>().join("\n"),
        web: web.iter().map(|(t, u, x)| format!("{t} {u}\n{x}")).collect::<Vec<_>>().join("\n"),
        memory: memory.join("\n"),
        compact: compact_note.clone().unwrap_or_default(),
        history: history_text(history),
        question: question_text.clone(),
    };
    out.usage = Some(usage_of(port, &out, &parts, ask.ctx).await);
    out.refs = cites;
    // Fact check: what the AI wrote on the board that the pages it used don't contain.
    if !web.is_empty() {
        let unsupported = not_in_sources(&out.labels, &web);
        if !unsupported.is_empty() {
            let arabic = question_text.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
            let list = unsupported.iter().map(|l| format!("“{l}”")).collect::<Vec<_>>().join(", ");
            out.text.push_str(&if arabic {
                format!("\n\n⚠️ **تحقق:** هذه لم أجدها في المصادر التي استخدمتها، فقد تكون خاطئة: {list}")
            } else {
                format!("\n\n⚠️ **Check these:** they are not in the sources I used, so they may be wrong: {list}")
            });
        }
    }
    Ok(out)
}

/// Whether a question is about what is on the board ("explain the chart on the board",
/// "اشرح خطوات المخطط على اللوحة"), so its answer comes from the board.
fn about_the_board(question: &str) -> bool {
    let q = question.to_lowercase();
    [
        "on the board", "this board", "the board", "this chart", "this flowchart", "this diagram", "the flowchart", "the diagram",
        "this flow", "these steps", "على اللوحة", "في اللوحة", "هذه اللوحة", "اللوحة", "المخطط", "هذا المخطط", "هذه الخطوات",
    ]
    .iter()
    .any(|w| q.contains(w))
}

/// Whether the request names a shape already on the board (it changes or extends the board).
fn edits_existing_shapes(question: &str, board_xml: &str) -> bool {
    let q = question.to_lowercase();
    tools::Board::from_xml(board_xml)
        .items
        .iter()
        .any(|i| !i.edge && i.label.chars().count() >= 3 && q.contains(&i.label.trim().to_lowercase()))
}

/// Removes board ids the model wrote in brackets: "the diamond (s3)" → "the diamond".
fn without_ids(text: &str, ids: &[String]) -> String {
    let mut out = text.to_string();
    for id in ids.iter().filter(|i| !i.is_empty()) {
        for pat in [format!(" ({id})"), format!(" (id {id})"), format!(" (id: {id})"), format!(" [{id}]")] {
            out = out.replace(&pat, "");
        }
    }
    out
}

/// The labels whose names the web pages don't contain. A label counts as found when each of
/// its distinctive words (not titles like "King", "bin", "الملك", "بن") is in the pages.
fn not_in_sources(labels: &[String], web: &[(String, String, String)]) -> Vec<String> {
    const COMMON: &[&str] = &["king", "queen", "prince", "princess", "sheikh", "bin", "ibn", "bint", "al", "the", "of", "and", "son", "daughter",
        "الملك", "الملكة", "الأمير", "الامير", "الأميرة", "الاميره", "الشيخ", "بن", "ابن", "بنت", "آل", "ال", "و", "من"];
    let pages: std::collections::HashSet<String> = web.iter().flat_map(|(t, _, text)| index::words(&format!("{t} {text}"))).collect();
    let mut out = Vec::new();
    for label in labels {
        let words: Vec<String> = index::words(label)
            .into_iter()
            .filter(|w| w.chars().count() > 2 && !COMMON.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()))
            .collect();
        // Only labels that look like names or facts (generic steps like "Start" are not checked).
        let capital_after_first = label.split_whitespace().skip(1).any(|w| w.chars().next().is_some_and(char::is_uppercase));
        let has_name = capital_after_first || label.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)) || label.chars().any(|c| c.is_ascii_digit());
        if !has_name || words.is_empty() {
            continue;
        }
        if words.iter().any(|w| !pages.contains(w)) && !out.contains(label) {
            out.push(label.clone());
        }
    }
    out.truncate(12);
    out
}

/// Draws a family tree from Wikidata. None when the request names no one Wikidata knows
/// (then the AI answers as usual).
#[allow(clippy::too_many_arguments)]
async fn wikidata_tree(
    app: &AppHandle,
    ai: &Ai,
    request: &str,
    port: u16,
    question: &str,
    board_xml: &str,
    listed: &[index::Listed],
    model_name: &str,
    mut sources: Vec<String>,
    cancel: &AtomicBool,
) -> Option<agent::Outcome> {
    let arabic = question.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
    let status = |state: &str, detail: &str| {
        let _ = app.emit("ai-status", json!({"request": request, "state": state, "detail": detail, "model": model_name}));
    };
    // Whose tree: the model names the person or family (in English: Wikidata finds it best).
    let ask = vec![
        json!({"role": "system", "content": "You name people and families. Reply with the name only."}),
        json!({"role": "user", "content": format!(
            "Request: \"{}\"\n\nWhose family tree or genealogy does this ask for? Reply with only the name of that person or family \
             (dynasty, house), in English, as Wikipedia names it.", index::cut(question, 400))}),
    ];
    let a = chat::stream(port, &ask, None, false, cancel, |_, _| {}).await.ok()?;
    let name = a.text.lines().map(str::trim).find(|l| !l.is_empty())?.trim_matches(['"', '“', '”', '.', '*']).trim().to_string();
    if name.is_empty() || name.chars().count() > 80 {
        return None;
    }
    status("web", &format!("Wikidata: {name}"));
    let sons = ["sons", "male line", "الذكور", "أبنائه الذكور"].iter().any(|k| question.to_lowercase().contains(k));
    let tree = match crate::wikidata::family_tree(&name, if arabic { "ar" } else { "en" }, 60, sons).await {
        Ok(t) if t.people.len() > 1 => t,
        Ok(t) => {
            let who = t.people.first().map(|p| p.name.clone()).unwrap_or(name);
            let text = if arabic { format!("لا تسجّل ويكي بيانات أبناءً لـ «{who}»، فلم أرسم شجرة حتى لا أخترع أسماء.") }
                else { format!("Wikidata records no children for “{who}”, so I didn't draw a tree rather than invent names.") };
            return Some(agent::Outcome { text, stopped: false, edits: Vec::new(), sources, labels: Vec::new(), ..Default::default() });
        }
        Err(e) => {
            let text = if arabic { format!("لم أتمكن من جلب شجرة العائلة من ويكي بيانات: {e} لم أرسم شيئًا حتى لا أخترع أسماء.") }
                else { format!("I couldn't get the family tree from Wikidata: {e} I didn't draw anything rather than guess names.") };
            return Some(agent::Outcome { text, stopped: false, edits: Vec::new(), sources, labels: Vec::new(), ..Default::default() });
        }
    };
    if cancel.load(Ordering::Relaxed) {
        return Some(agent::Outcome { text: String::new(), stopped: true, edits: Vec::new(), sources, labels: Vec::new(), ..Default::default() });
    }
    let root = tree.people[0].name.clone();
    let args = json!({
        "layout": "tree",
        "nodes": tree.people.iter().map(|p| json!({"key": p.id, "label": p.label(), "kind": "rounded"})).collect::<Vec<_>>(),
        "arrows": tree.links.iter().map(|(f, t)| json!({"from": f, "to": t})).collect::<Vec<_>>(),
    });
    let board = tools::Board::from_xml(board_xml);
    let mut call = match tools::check("add_diagram", &args.to_string(), &board, listed) {
        Ok(c) => c,
        Err(e) => return Some(agent::Outcome { text: format!("The family tree could not be drawn: {e}"), stopped: false, edits: Vec::new(), sources, labels: Vec::new(), ..Default::default() }),
    };
    let step = format!("Draw the family tree of “{root}” from Wikidata ({} people)", tree.people.len());
    call["call"] = json!("wikidata");
    call["step"] = json!(step);
    status("editing", "");
    let results = apply_on_board(app, ai, request, vec![call], cancel).await;
    let ok = results.as_array().into_iter().flatten().any(|r| r["ok"] == true);
    let _ = app.emit("ai-source", json!({"request": request, "rel": tree.url}));
    sources.push(tree.url.clone());
    let (n, g) = (tree.people.len(), tree.generations);
    let text = if !ok {
        if arabic { "لم أتمكن من رسم الشجرة على اللوحة.".to_string() } else { "The tree could not be drawn on the board.".to_string() }
    } else if arabic {
        let mut t = format!("رسمت شجرة عائلة **{root}** من ويكي بيانات: {n} شخصًا في {g} أجيال");
        if tree.sons_only { t.push_str("، عبر خط الأبناء الذكور"); }
        if tree.left_out > 0 { t.push_str(&format!("، وتركت {} آخرين حتى تبقى الشجرة مقروءة", tree.left_out)); }
        t.push_str(". الأسماء وصلات الأب بالابن كما هي مسجّلة هناك [1].");
        if tree.left_out > 0 { t.push_str(" لرؤية أبناء شخص في الشجرة، اطلب «شجرة عائلة» ذلك الشخص."); }
        t
    } else {
        let mut t = format!("I drew the family tree of **{root}** from Wikidata: {n} people over {g} generations");
        if tree.sons_only { t.push_str(", following the male line"); }
        if tree.left_out > 0 { t.push_str(&format!(", leaving out {} more to keep it readable", tree.left_out)); }
        t.push_str(". The names and parent → child links are as recorded there [1].");
        if tree.left_out > 0 { t.push_str(" To see the next generation, ask for the family tree of one of the people shown."); }
        t
    };
    Some(agent::Outcome { text, stopped: false, edits: if ok { vec![step] } else { Vec::new() }, sources, labels: Vec::new(), ..Default::default() })
}

/// The fact in "Remember that …" / "تذكر أن …" / "From now on, …", if the message asks that.
fn fact_to_remember(text: &str) -> Option<String> {
    let t = text.trim();
    let low = t.to_lowercase();
    const EN: &[&str] = &["please remember that ", "please remember ", "remember that ", "remember: ", "remember ", "note that ", "keep in mind that ", "from now on, ", "from now on "];
    const AR: &[&str] = &["تذكر أن ", "تذكر ان ", "تذكّر أن ", "تذكر ", "تذكّر ", "احفظ أن ", "احفظ ان ", "احفظ ", "اعلم أن ", "اعلم ان ", "من الآن فصاعدًا ", "من الآن "];
    for p in EN {
        if low.starts_with(p) {
            let rest = t[p.len()..].trim();
            let fact = if p.starts_with("from now on") { t } else { rest };
            return (fact.chars().count() >= 3 && fact.chars().count() <= 300).then(|| fact.to_string());
        }
    }
    for p in AR {
        if let Some(rest) = t.strip_prefix(p) {
            let rest = rest.trim();
            let fact = if p.starts_with("من الآن") { t } else { rest };
            return (fact.chars().count() >= 3 && fact.chars().count() <= 300).then(|| fact.to_string());
        }
    }
    None
}

/// The web links in a message (http/https), without trailing punctuation.
fn links_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.split_whitespace() {
        let w = w.trim_start_matches(['(', '<', '"', '«']);
        if w.starts_with("https://") || w.starts_with("http://") {
            let w = w.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '>', '"', '»', '،', '؟']);
            if w.len() > 10 && !out.iter().any(|x| x == w) {
                out.push(w.to_string());
            }
        }
    }
    out
}

/// Has the image model describe pictures for a main model that can't see them.
async fn describe_images(ai: &Ai, server: &Path, looker: &Model, urls: &[String], question: &str, ctx: u32, cancel: &AtomicBool) -> CmdResult<String> {
    let port = {
        let mut engine = ai.engine.lock().await;
        let log = ai.app_dir.join("logs/engine.log");
        engine.ensure_with(server, &looker.path, looker.mmproj.as_deref(), ctx.max(4096), &log).await?
    };
    let mut parts = vec![json!({"type": "text", "text": format!(
        "Another assistant, who cannot see, will answer this question about the picture(s): \"{}\"\n\n\
         Describe the picture(s) for it, precisely and completely, in the question's language: every shape or item with its exact \
         text, its colour if notable, every arrow or line (from which item to which, and its label), groups and the layout \
         (what is above, below, left, right). Do not answer the question; only describe what you see. Don't guess what you can't read.",
        crate::index::cut(question, 500))})];
    parts.extend(urls.iter().map(|u| json!({"type": "image_url", "image_url": {"url": u}})));
    let messages = vec![
        json!({"role": "system", "content": "You describe images accurately for someone who cannot see them."}),
        json!({"role": "user", "content": parts}),
    ];
    let a = chat::stream(port, &messages, None, false, cancel, |_, _| {}).await?;
    Ok(a.text)
}

/// Sends checked calls to the board (`ai-edits`) and waits until the UI has animated
/// and applied them (`ai_edits_done`). Returns the per-call results.
async fn apply_on_board(app: &AppHandle, ai: &Ai, request: &str, calls: Vec<serde_json::Value>, cancel: &AtomicBool) -> serde_json::Value {
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    ai.edit_waiters.lock().unwrap().insert(request.to_string(), tx);
    let _ = app.emit("ai-edits", json!({"request": request, "calls": calls}));
    let started = Instant::now();
    let out = loop {
        match tokio::time::timeout(Duration::from_millis(250), &mut rx).await {
            Ok(Ok(v)) => break v,
            Ok(Err(_)) => break json!([]),
            // The UI stops its animation itself when Stop is pressed, then answers;
            // this only guards against a window that never answers.
            Err(_) if started.elapsed() > Duration::from_secs(if cancel.load(Ordering::Relaxed) { 10 } else { 300 }) => break json!([]),
            Err(_) => continue,
        }
    };
    ai.edit_waiters.lock().unwrap().remove(request);
    out
}

/// The board's answer to `ai-edits`: one result per call, `{call, ok, id?, error?}`.
#[tauri::command]
pub fn ai_edits_done(ai: tauri::State<Ai>, request: String, results: serde_json::Value) {
    if let Some(tx) = ai.edit_waiters.lock().unwrap().remove(&request) {
        let _ = tx.send(results);
    }
}

/// Stops an answer that is being written; what was written so far is kept.
#[tauri::command]
pub fn ai_stop(ai: tauri::State<Ai>, request: String) {
    if let Some(flag) = ai.runs.lock().unwrap().get(&request) {
        flag.store(true, Ordering::Relaxed);
    }
}

/// Writes a short summary of a session (and a better title, if it still has the automatic one),
/// when it has new messages since the last summary. Only runs when the engine is already up,
/// so it never loads a model just for this.
#[tauri::command]
pub async fn summarize_session(
    ai: tauri::State<'_, Ai>,
    state: tauri::State<'_, AppState>,
    project: String,
    session: String,
) -> CmdResult<Option<Session>> {
    let (root, s) = {
        let inner = state.inner.lock().unwrap();
        let cur = inner.cur()?;
        if cur.id != project {
            return Ok(None);
        }
        (cur.project.root().to_path_buf(), cur.project.load_session(&session).map_err(|e| e.to_string())?)
    };
    let topic = crate::project::current_topic(&s.messages);
    if topic.len() < 2 || s.messages.len() <= s.summarized || !ai.runs.lock().unwrap().is_empty() {
        return Ok(None);
    }
    let port = {
        let mut engine = ai.engine.lock().await;
        if !engine.is_running() {
            return Ok(None);
        }
        let Some(model) = ai.models.lock().unwrap().default_model().cloned() else { return Ok(None) };
        let Some(server) = ai.engine_info() else { return Ok(None) };
        let log = ai.app_dir.join("logs/engine.log");
        let ctx = state.inner.lock().unwrap().store.settings.ai_context.clamp(8192, 131072);
        engine.ensure(&server.path, &model.path, ctx, &log).await?
    };
    let mut transcript = String::new();
    // The current topic; when it is long, its latest part plus the summary so far.
    let mut chars = 0;
    let mut recent = Vec::new();
    for m in topic.iter().rev() {
        chars += m.text.chars().count();
        if chars > 6000 && !recent.is_empty() {
            break;
        }
        recent.push(format!("{}: {}\n", if m.role == "user" { "User" } else { "AI" }, index::cut(&m.text, 6000)));
    }
    recent.reverse();
    if recent.len() < topic.len() {
        if let Some(sum) = &s.summary {
            transcript.push_str(&format!("(Summary of the earlier part: {sum})\n"));
        }
    }
    transcript.push_str(&recent.concat());
    let messages = vec![
        json!({"role": "system", "content": "You write very short summaries of conversations. Reply with JSON only."}),
        json!({"role": "user", "content": format!(
            "Conversation:\n{transcript}\n\nReply with JSON: {{\"title\": \"3 to 6 words\", \"summary\": \"one or two short sentences\"}}, \
             in the conversation's language.")}),
    ];
    let cancel = AtomicBool::new(false);
    let a = chat::stream(port, &messages, None, false, &cancel, |_, _| {}).await?;
    let Some(v) = first_json(&a.text) else { return Ok(None) };
    let Some(summary) = v["summary"].as_str().filter(|t| !t.trim().is_empty()) else { return Ok(None) };
    Project::open(&root)
        .and_then(|p| p.set_summary(&session, summary, v["title"].as_str()))
        .map(Some)
        .map_err(|e| e.to_string())
}

/// Instructions for the answers' length and language, from Settings → Answers.
fn answer_style(length: &str, lang: &str) -> String {
    let mut s = String::new();
    match length {
        "short" => s.push_str("\n\nKeep answers short: two or three sentences, or a short list, unless asked for more."),
        "detailed" => s.push_str("\n\nGive detailed answers: explain each point, with examples where they help."),
        _ => {}
    }
    match lang {
        "en" => s.push_str("\n\nAlways answer in English, whatever the language of the question (board labels you write too)."),
        "ar" => s.push_str("\n\nAlways answer in Arabic, whatever the language of the question (board labels you write too)."),
        "es" => s.push_str("\n\nAlways answer in Spanish, whatever the language of the question (board labels you write too)."),
        "fr" => s.push_str("\n\nAlways answer in French, whatever the language of the question (board labels you write too)."),
        _ => {}
    }
    s
}

/// Cuts the sources' texts so the prompt fits in `ctx` tokens next to `fixed` tokens of
/// instructions, board, tools and question, with room for the answer. Sources too short to be
/// useful are dropped from the end (the first ones are the best).
fn fit_sources(web: &mut Vec<(String, String, String)>, ctx: usize, fixed: usize) {
    const MIN_CHARS: usize = 500;
    let room_for_answer = (ctx / 4).clamp(512, 1536);
    // A margin for the chat template, notes added later and the estimate's error.
    let budget = ctx.saturating_sub(fixed + room_for_answer + 400);
    while !web.is_empty() {
        let per = budget.saturating_sub(40 * web.len()) * 3 / web.len();
        if per >= MIN_CHARS || web.len() == 1 {
            for (_, _, text) in web.iter_mut() {
                if text.chars().count() > per {
                    *text = index::cut(text, per.max(200));
                }
            }
            return;
        }
        web.pop();
    }
}

/// The texts that made up a prompt, to tell what its tokens were spent on.
struct UsageParts {
    board: String,
    files: String,
    web: String,
    memory: String,
    compact: String,
    history: String,
    question: String,
}

/// The conversation the model saw before the question (the current topic, without the question).
fn history_text(history: &[Message]) -> String {
    let topic = crate::project::current_topic(history);
    let n = topic.len().saturating_sub(1);
    topic[..n].iter().map(|m| m.text.as_str()).collect::<Vec<_>>().join("\n")
}

/// What an answer's tokens went to. The engine gives the totals; each part is counted with
/// the model's own tokenizer, and the instructions are what is left of the first prompt.
async fn usage_of(port: u16, out: &agent::Outcome, p: &UsageParts, ctx: u32) -> Usage {
    let mut parts = Vec::new();
    let mut counted = 0u64;
    for (name, text) in [
        ("Board", &p.board),
        ("Files", &p.files),
        ("Wikipedia", &p.web),
        ("Memory", &p.memory),
        ("Summary of earlier messages", &p.compact),
        ("Conversation", &p.history),
        ("Question", &p.question),
    ] {
        if text.trim().is_empty() {
            continue;
        }
        let n = chat::count_tokens(port, text).await.unwrap_or_else(|| chat::estimate_tokens(text) as u64);
        counted += n;
        parts.push(UsagePart { name: name.into(), tokens: n });
    }
    let first = if out.first_prompt_tokens > 0 { out.first_prompt_tokens } else { counted };
    parts.insert(0, UsagePart { name: "Instructions".into(), tokens: first.saturating_sub(counted) });
    // Later steps re-read the prompt plus the AI's own tool calls and what they returned.
    let work = out.prompt_tokens.saturating_sub(first);
    if work > 0 {
        parts.push(UsagePart { name: "Board edits and tool results".into(), tokens: work });
    }
    Usage {
        ctx: ctx as u64,
        prompt: out.prompt_tokens.max(first),
        completion: out.completion_tokens,
        total: out.total_tokens,
        parts,
    }
}

/// The web pages and links used in a conversation, in the order first used: their numbers are
/// the references' numbers ([1] is the first). `new` are this answer's sources, added last.
pub fn references(session: &Session, new: &[String]) -> Vec<String> {
    let mut out: Vec<String> = session.refs.iter().map(|r| r.url.clone()).collect();
    for src in session.messages.iter().flat_map(|m| m.sources.iter()).chain(new.iter()) {
        if (src.starts_with("http://") || src.starts_with("https://")) && !out.contains(src) {
            out.push(src.clone());
        }
    }
    out
}

/// Auto-compact. When the next answer would leave too little of the model's memory (judged by
/// the last answer's prompt, or estimated), the older messages of the topic are summarised and
/// the model sees the summary instead. The last exchange stays as it is. None: nothing to do.
#[allow(clippy::too_many_arguments)]
async fn compact_if_full(
    app: &AppHandle,
    ai: &Ai,
    ask: &Ask,
    model: &crate::models::Model,
    server: &Path,
    request: &str,
    cancel: &AtomicBool,
) -> Result<Option<Session>, String> {
    let s = &ask.session;
    let start = s.compacted.min(s.messages.len());
    let topic_start = s.messages.iter().rposition(|m| m.role == "topic").map_or(0, |i| i + 1).max(start);
    let live = &s.messages[topic_start..];
    // Keep the question and the exchange before it.
    let keep = 3;
    if live.len() < keep + 2 {
        return Ok(None);
    }
    // What the conversation takes, next to what every answer needs anyway (instructions, the
    // board, sources: measured on the last answer). A big drawing or many sources in one answer
    // don't count: they are not sent again.
    let conversation: u64 = live.iter().map(|m| chat::estimate_tokens(&m.text) as u64).sum();
    let fixed = s
        .messages
        .iter()
        .rev()
        .find_map(|m| m.usage.as_ref())
        .map(|u| {
            u.parts
                .iter()
                .filter(|p| !["Conversation", "Question", "Board edits and tool results", "Summary of earlier messages"].contains(&p.name.as_str()))
                .map(|p| p.tokens)
                .sum::<u64>()
        })
        .unwrap_or(3500);
    let ctx = ask.ctx as u64;
    let room = (ctx / 4).clamp(512, 2048);
    if !needs_compact(conversation, fixed, room, ctx) {
        return Ok(None);
    }
    let _ = app.emit("ai-status", json!({"request": request, "state": "compacting", "model": model.name}));
    let port = {
        let mut engine = ai.engine.lock().await;
        let log = ai.app_dir.join("logs/engine.log");
        engine.ensure_with(server, &model.path, model.mmproj.as_deref().filter(|p| p.is_file()), ask.ctx, &log).await?
    };
    let upto = s.messages.len() - keep;
    let older = &s.messages[topic_start..upto];
    let mut transcript = String::new();
    if let Some(prev) = s.compact.as_deref().filter(|_| s.compacted > 0) {
        transcript.push_str(&format!("(Summary of what came before: {prev})\n"));
    }
    // The text to summarise must itself fit: the latest part of it, about half the memory.
    let mut lines = Vec::new();
    let mut chars = 0;
    for m in older.iter().rev() {
        let line = format!("{}: {}\n", if m.role == "user" { "User" } else { "AI" }, index::cut(&m.text, 4000));
        chars += line.chars().count();
        if chars > ask.ctx as usize * 3 / 2 && !lines.is_empty() {
            break;
        }
        lines.push(line);
    }
    lines.reverse();
    transcript.push_str(&lines.concat());
    let messages = vec![
        json!({"role": "system", "content": "You condense conversations so they can continue. Write plain text only."}),
        json!({"role": "user", "content": format!(
            "Conversation so far:\n{transcript}\n\nSummarise it in at most 150 words, in the conversation's language: what the \
             user wants, what was decided or drawn on the board, facts and numbers that were given, and anything still open. \
             Keep reference numbers like [2] next to the facts they support.")}),
    ];
    let a = chat::stream(port, &messages, None, false, cancel, |_, _| {}).await?;
    let text = a.text.trim();
    if text.is_empty() || a.stopped {
        return Ok(None);
    }
    Project::open(&ask.root).and_then(|p| p.set_compact(&s.id, upto, text)).map(Some).map_err(|e| e.to_string())
}

/// Compact when the conversation would leave less than a tenth of the memory spare: before the
/// oldest messages start being left out.
fn needs_compact(conversation: u64, fixed: u64, room: u64, ctx: u64) -> bool {
    conversation + fixed + room > ctx * 9 / 10
}

/// The first JSON object in a model's reply (models like to wrap it in ```json fences).
fn first_json(text: &str) -> Option<serde_json::Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    serde_json::from_str(&text[start..=end]).ok()
}

/// An image file as a data URL for a vision model (PNG, JPEG, GIF or WebP).
fn image_data_url(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    let bytes = std::fs::read(path).ok()?;
    Some(format!("data:{mime};base64,{}", crate::export::encode_base64(&bytes)))
}

// ----- voice input ---------------------------------------------------------------------

#[derive(Serialize)]
pub struct SpeechView {
    #[serde(flatten)]
    model: &'static crate::voice::SpeechModel,
    installed: bool,
    partial: u64,
    downloading: bool,
}

#[tauri::command]
pub fn speech_overview(ai: tauri::State<Ai>) -> serde_json::Value {
    let dir = crate::voice::dir(&ai.app_dir);
    let downloading: Vec<String> = ai.downloads.lock().unwrap().keys().cloned().collect();
    let list: Vec<SpeechView> = crate::voice::SPEECH
        .iter()
        .map(|m| SpeechView {
            model: m,
            installed: dir.join(m.file).is_file(),
            partial: std::fs::metadata(dir.join(format!("{}.part", m.file))).map(|x| x.len()).unwrap_or(0),
            downloading: downloading.iter().any(|d| d == &format!("speech:{}", m.id)),
        })
        .collect();
    let active = crate::voice::installed(&ai.app_dir).map(|(m, _)| m.id);
    json!({"models": list, "active": active})
}

/// Downloads a speech model (progress as `download-progress` with id "speech:<id>").
#[tauri::command]
pub fn speech_download(app: AppHandle, ai: tauri::State<Ai>, id: String) -> CmdResult<()> {
    let m = crate::voice::SPEECH.iter().find(|m| m.id == id).ok_or("Unknown speech model")?;
    let key = format!("speech:{}", m.id);
    let cancel = Arc::new(AtomicBool::new(false));
    if ai.downloads.lock().unwrap().insert(key.clone(), cancel.clone()).is_some() {
        return Ok(());
    }
    let dest = crate::voice::dir(&ai.app_dir).join(m.file);
    tauri::async_runtime::spawn(async move {
        let ai = app.state::<Ai>();
        let result = download::download(&ai.client, &m.url(), &dest, Some(m.size), Some(m.sha256), &cancel, |done, total| {
            progress_event(&app, &key, "downloading", done, total, None);
        })
        .await;
        ai.downloads.lock().unwrap().remove(&key);
        match result {
            Ok(()) => progress_event(&app, &key, "done", m.size, m.size, None),
            Err(e) if e == download::PAUSED => progress_event(&app, &key, "paused", 0, 0, None),
            Err(e) => progress_event(&app, &key, "error", 0, 0, Some(&e)),
        }
    });
    Ok(())
}

#[tauri::command]
pub fn speech_remove(ai: tauri::State<Ai>, id: String) -> CmdResult<()> {
    let m = crate::voice::SPEECH.iter().find(|m| m.id == id).ok_or("Unknown speech model")?;
    let path = crate::voice::dir(&ai.app_dir).join(m.file);
    let mut loaded = ai.whisper.lock().unwrap();
    if loaded.as_ref().is_some_and(|l| l.path == path) {
        *loaded = None;
    }
    for p in [path.clone(), path.with_extension("bin.part")] {
        match std::fs::remove_file(p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(())
}

/// Speech → text. `pcm`: 16 kHz mono 16-bit samples, base64. Errors "NO_SPEECH_MODEL" when
/// no speech model is downloaded.
#[tauri::command]
pub async fn transcribe(app: AppHandle, pcm: String, language: Option<String>) -> CmdResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ai = app.state::<Ai>();
        let (_, path) = crate::voice::installed(&ai.app_dir).ok_or("NO_SPEECH_MODEL")?;
        let bytes = crate::export::decode_base64(&pcm).ok_or("Bad audio")?;
        let samples: Vec<i16> = bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let mut loaded = ai.whisper.lock().unwrap();
        if loaded.as_ref().is_none_or(|l| l.path != path) {
            *loaded = Some(crate::voice::load(&path)?);
        }
        let lang = language.as_deref().filter(|l| matches!(*l, "ar" | "en"));
        crate::voice::transcribe(loaded.as_ref().expect("loaded"), &samples, lang)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ----- presentation ---------------------------------------------------------------------

/// Speaker notes for a presentation: one or two sentences for each step, in the steps'
/// language. `steps`: [{id, label}]. Returns {id: note}.
#[tauri::command]
pub async fn speaker_notes(ai: tauri::State<'_, Ai>, state: tauri::State<'_, AppState>, steps: Vec<serde_json::Value>) -> CmdResult<serde_json::Value> {
    let model = ai.models.lock().unwrap().default_model().cloned().ok_or("NO_MODEL")?;
    let server = ai.engine_info().ok_or("NO_ENGINE")?;
    let (ctx, language) = {
        let inner = state.inner.lock().unwrap();
        (inner.store.settings.ai_context.clamp(8192, 131072), inner.store.settings.language.clone())
    };
    let port = {
        let mut engine = ai.engine.lock().await;
        let log = ai.app_dir.join("logs/engine.log");
        let mmproj = model.mmproj.as_deref().filter(|p| p.is_file());
        engine.ensure_with(&server.path, &model.path, mmproj, ctx, &log).await?
    };
    let list: String = steps
        .iter()
        .take(60)
        .map(|s| format!("{}: {}\n", s["id"].as_str().unwrap_or(""), s["label"].as_str().unwrap_or("")))
        .collect();
    let lang = if language == "ar" { " Write the notes in Arabic." } else { " Write the notes in the language of the steps." };
    let messages = vec![
        json!({"role": "system", "content": "You write short speaker notes for a presentation of a whiteboard. Reply with JSON only."}),
        json!({"role": "user", "content": format!(
            "The presentation goes through these steps, in order (id: text):\n{list}\n\
             For each step, write one or two sentences the presenter could say, connecting it to the step before.{lang} \
             Reply with a JSON object mapping each id to its note.")}),
    ];
    let cancel = AtomicBool::new(false);
    let a = chat::stream(port, &messages, None, false, &cancel, |_, _| {}).await?;
    first_json(&a.text).ok_or_else(|| "The AI did not write notes this time; try again.".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn answer_style_from_settings() {
        assert_eq!(super::answer_style("normal", "auto"), "");
        assert!(super::answer_style("short", "auto").contains("short"));
        assert!(super::answer_style("detailed", "ar").contains("detailed") && super::answer_style("detailed", "ar").contains("Arabic"));
        assert!(super::answer_style("normal", "en").contains("English"));
        assert!(super::answer_style("normal", "fr").contains("French"));
    }

    #[test]
    fn board_questions_are_answered_from_the_board() {
        assert!(super::about_the_board("اشرح لي بالتفصيل خطوات المخطط على اللوحة"));
        assert!(super::about_the_board("What is missing in this flowchart?"));
        assert!(!super::about_the_board("How does Bitcoin mining work?"));
    }

    #[test]
    fn compacts_only_when_the_conversation_is_long() {
        // 8K memory, 3,600 tokens of instructions and board, 2,048 kept for the answer.
        assert!(!super::needs_compact(600, 3600, 2048, 8192));
        assert!(super::needs_compact(2000, 3600, 2048, 8192));
        assert!(!super::needs_compact(2000, 3600, 2048, 16384));
    }

    #[test]
    fn sources_fit_a_small_memory() {
        let page = |n: usize| (format!("P{n}"), format!("https://x/{n}"), "word ".repeat(600));
        // Plenty of room: untouched.
        let mut web = vec![page(1), page(2), page(3)];
        super::fit_sources(&mut web, 32768, 2500);
        assert!(web.iter().all(|w| w.2.len() == 3000));
        // 4K with 2,300 tokens already used: cut, and the last dropped.
        let mut web = vec![page(1), page(2), page(3)];
        super::fit_sources(&mut web, 4096, 2300);
        let total: usize = web.iter().map(|w| w.2.chars().count()).sum();
        assert!(web.len() < 3 && !web.is_empty(), "{}", web.len());
        assert!(total / 3 + 2300 + 1024 + 400 <= 4096, "{total}");
        assert_eq!(web[0].0, "P1");
    }

    use super::*;

    #[test]
    fn an_edit_of_the_board_is_spotted_by_its_shape_names() {
        let xml = r#"<mxfile><diagram><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
          <mxCell id="a" value="Get coffee" vertex="1" parent="1"><mxGeometry width="80" height="40" as="geometry"/></mxCell>
        </root></mxGraphModel></diagram></mxfile>"#;
        assert!(edits_existing_shapes("add \"get bonus\" after get coffee", xml));
        assert!(!edits_existing_shapes("who founded Starbucks?", xml));
    }

    #[test]
        fn takes_shape_ids_out_of_answers() {
        let ids = vec!["s3".to_string(), "s6".to_string()];
        assert_eq!(without_ids("The decision diamond (s3) links to \"Ship\" (s6) and s30.", &ids), "The decision diamond links to \"Ship\" and s30.");
    }

    #[test]
        fn flags_names_not_in_sources() {
        let web = vec![("Ibn Saud".to_string(), "u".to_string(), "His sons included Saud, Faisal, Khalid and Fahd.".to_string())];
        let labels = vec!["King Faisal".to_string(), "Prince Mansour bin Ahmed".to_string(), "Start".to_string()];
        assert_eq!(not_in_sources(&labels, &web), ["Prince Mansour bin Ahmed"]);
    }

    #[test]
    fn finds_facts_to_remember() {
        assert_eq!(fact_to_remember("Remember that our launch is on March 3").as_deref(), Some("our launch is on March 3"));
        assert_eq!(fact_to_remember("تذكر أن اسم المنتج هو باتو").as_deref(), Some("اسم المنتج هو باتو"));
        assert_eq!(fact_to_remember("From now on, use green for done steps").as_deref(), Some("From now on, use green for done steps"));
        assert!(fact_to_remember("Do you remember the plan?").is_none());
    }

    #[test]
    fn finds_links_in_messages() {
        assert_eq!(links_in("Summarize https://example.com/a?b=1, and (https://x.org/p)."), ["https://example.com/a?b=1", "https://x.org/p"]);
        assert!(links_in("no links here http:// nope").is_empty());
    }
}
