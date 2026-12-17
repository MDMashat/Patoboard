//! A project is any folder on disk. Patoboard keeps its own data in `<folder>/.pboard/`:
//!
//! ```text
//! .pboard/
//! ├── project.json                 name, format version
//! ├── boards/<id>.patoboard/       one package per board: diagram.drawio + meta.json
//! └── sessions/conversation.json   the project's one conversation with the AI
//!     (sessions/merged/ keeps the older per-session files it was made from)
//! ```

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{board, util};

const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct ProjectFile {
    format: String,
    version: u32,
    name: String,
    created: u64,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct BoardMeta {
    format: String,
    version: u32,
    title: String,
    created: u64,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct BoardInfo {
    pub id: String,
    pub title: String,
    pub created: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Message {
    /// "user" or "assistant".
    pub role: String,
    pub text: String,
    pub at: u64,
    /// The model that wrote an assistant message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// True when the answer was stopped before it finished.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// The board edits the AI made with this answer, in order ("Add “Resend link”…").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<String>,
    /// Project files the AI used for this answer (mentioned, read or found).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// Tokens this answer used, and what for (see `Usage`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

/// A source the AI used on a board (a Wikipedia page, a journal article, a web page), with
/// what an IEEE reference needs. Its number is its place in the board's list ([1] is first);
/// a deleted one keeps its place, so the numbers in earlier answers stay right.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Ref {
    pub url: String,
    pub title: String,
    /// "wikipedia", "article" or "web".
    pub kind: String,
    /// Authors as IEEE writes them: "N. Baranwal".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    /// The journal (articles) or site.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub venue: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub year: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub volume: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub issue: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pages: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doi: String,
    /// When it was first used (the "accessed" date).
    #[serde(default)]
    pub at: u64,
    /// Deleted by you: not shown in Assets, and the AI doesn't use it again on this board.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

impl Ref {
    /// A source known only by its address.
    pub fn from_url(url: &str, at: u64) -> Ref {
        let wiki = url.contains("wikipedia.org/wiki/");
        let title = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
        let title = urlencoding_decode(title).replace('_', " ");
        Ref { url: url.into(), title, kind: if wiki { "wikipedia" } else { "web" }.into(), at, ..Default::default() }
    }
}

/// Decodes %XX in a URL path (enough for page titles).
fn urlencoding_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// How much of the model's memory (its context window) an answer used, and what for.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Usage {
    /// The context window, in tokens.
    pub ctx: u64,
    /// Tokens the model read for its last step (everything it had in mind).
    pub prompt: u64,
    /// Tokens it wrote, over all its steps (tool calls and the answer).
    pub completion: u64,
    /// Tokens processed over all steps (an answer that draws reads the prompt several times).
    pub total: u64,
    /// What the prompt was made of: ("Instructions", 812), ("Board", 340)…
    pub parts: Vec<UsagePart>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct UsagePart {
    pub name: String,
    pub tokens: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub created: u64,
    pub updated: u64,
    /// The board this session was about, if any.
    pub board: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    /// A short summary the AI wrote when the session went quiet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// How many messages the summary covers (a new one is written when there are more).
    #[serde(default)]
    pub summarized: usize,
    /// Auto-compact: the messages before `compacted` are represented by `compact`, a summary
    /// written when the conversation was about to fill the model's memory.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub compacted: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact: Option<String>,
    /// The board's references, in the order first used (see `Ref`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<Ref>,
    pub messages: Vec<Message>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub updated: u64,
    pub messages: usize,
    pub pinned: bool,
    pub summary: Option<String>,
}

pub struct Project {
    root: PathBuf,
}

impl Project {
    /// Opens a folder as a project. A folder that already has `.pboard/` is opened as it is;
    /// otherwise `.pboard/` is created with one empty board and one session.
    pub fn open(root: &Path) -> io::Result<Self> {
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} is not a folder", root.display()),
            ));
        }
        migrate(root);
        let project = Self { root: root.canonicalize()? };
        let file = project.dot().join("project.json");
        if util::read_json::<ProjectFile>(&file)?.is_none() {
            let name = project.folder_name();
            util::write_json(
                &file,
                &ProjectFile {
                    format: "patoboard-project".into(),
                    version: FORMAT_VERSION,
                    name,
                    created: util::now_ms(),
                },
            )?;
        }
        if project.boards()?.is_empty() {
            project.create_board_with_id("main", "Main")?;
        }
        Ok(project)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn dot(&self) -> PathBuf {
        self.root.join(DOT)
    }

    fn folder_name(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Project".into())
    }

    /// The name shown in the app (can differ from the folder's name).
    pub fn name(&self) -> io::Result<String> {
        Ok(util::read_json::<ProjectFile>(&self.dot().join("project.json"))?
            .map(|f| f.name)
            .unwrap_or_else(|| self.folder_name()))
    }

    pub fn rename(&self, name: &str) -> io::Result<()> {
        let path = self.dot().join("project.json");
        let mut file = util::read_json::<ProjectFile>(&path)?.ok_or_else(|| io::Error::other("no project.json"))?;
        file.name = name.trim().to_string();
        util::write_json(&path, &file)
    }

    // ----- boards ------------------------------------------------------------

    fn board_dir(&self, id: &str) -> io::Result<PathBuf> {
        if !util::is_safe_name(id) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad board id"));
        }
        Ok(self.dot().join("boards").join(format!("{id}.patoboard")))
    }

    pub fn boards(&self) -> io::Result<Vec<BoardInfo>> {
        let dir = self.dot().join("boards");
        let mut out = Vec::new();
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let path = entry?.path();
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".patoboard"))
            else {
                continue;
            };
            let meta = util::read_json::<BoardMeta>(&path.join("meta.json"))?.unwrap_or_default();
            out.push(BoardInfo {
                id: id.to_string(),
                title: if meta.title.is_empty() { title_from_id(id) } else { meta.title },
                created: meta.created,
            });
        }
        out.sort_by(|a, b| a.created.cmp(&b.created).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    pub fn create_board(&self, title: &str) -> io::Result<BoardInfo> {
        let base = util::slug(title);
        let id = if base.is_empty() { format!("board-{}", util::short_id()) } else { base };
        let id = if self.board_dir(&id)?.exists() { format!("{id}-{}", util::short_id()) } else { id };
        self.create_board_with_id(&id, title)
    }

    /// A new board from template XML.
    pub fn create_board_from(&self, title: &str, xml: &str) -> io::Result<BoardInfo> {
        let info = self.create_board(title)?;
        board::save(&self.board_file(&info.id)?, xml)?;
        Ok(info)
    }

    pub fn rename_board(&self, id: &str, title: &str) -> io::Result<()> {
        let path = self.board_dir(id)?.join("meta.json");
        let mut meta = util::read_json::<BoardMeta>(&path)?.unwrap_or_default();
        if meta.format.is_empty() {
            meta.format = "patoboard".into();
            meta.version = FORMAT_VERSION;
        }
        meta.title = title.trim().to_string();
        util::write_json(&path, &meta)
    }

    /// Deletes a board (its last version stays in the project's history).
    pub fn delete_board(&self, id: &str) -> io::Result<()> {
        if self.boards()?.len() < 2 {
            return Err(io::Error::other("A project keeps at least one board"));
        }
        std::fs::remove_dir_all(self.board_dir(id)?)?;
        // Its conversation goes too: kept aside in sessions/deleted/, so a new board with the
        // same name starts with a fresh one.
        let conv = self.session_file(&format!("board-{id}"))?;
        if conv.exists() {
            let aside = self.dot().join("sessions").join("deleted");
            std::fs::create_dir_all(&aside)?;
            let mut to = aside.join(format!("board-{id}.json"));
            if to.exists() {
                to = aside.join(format!("board-{id}-{}.json", util::short_id()));
            }
            std::fs::rename(conv, to)?;
        }
        Ok(())
    }

    fn create_board_with_id(&self, id: &str, title: &str) -> io::Result<BoardInfo> {
        let dir = self.board_dir(id)?;
        // Boards are listed in the order they were made: a new one is always later than every
        // board already there, even when several are made within the same millisecond.
        let last = self.boards()?.iter().map(|b| b.created).max().unwrap_or(0);
        let created = util::now_ms().max(last + 1);
        util::write_json(
            &dir.join("meta.json"),
            &BoardMeta {
                format: "patoboard".into(),
                version: FORMAT_VERSION,
                title: title.trim().to_string(),
                created,
            },
        )?;
        let xml = if id == "main" { board::STARTER_BOARD } else { board::EMPTY_BOARD };
        board::save(&dir.join("diagram.drawio"), xml)?;
        Ok(BoardInfo { id: id.into(), title: title.trim().into(), created })
    }

    pub fn board_file(&self, id: &str) -> io::Result<PathBuf> {
        Ok(self.board_dir(id)?.join("diagram.drawio"))
    }

    // ----- the conversation --------------------------------------------------

    /// The project's one conversation. Made on first use; older projects had several
    /// sessions: they are merged into it, oldest first, each starting a topic named after it.
    /// The old files are moved to `sessions/merged/`, not deleted.
    pub fn conversation(&self) -> io::Result<Session> {
        if let Ok(s) = self.load_session(CONVERSATION) {
            return Ok(s);
        }
        let dir = self.dot().join("sessions");
        let mut old: Vec<(PathBuf, Session)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("json") {
                    if let Ok(Some(s)) = util::read_json::<Session>(&path) {
                        old.push((path, s));
                    }
                }
            }
        }
        old.sort_by_key(|(_, s)| s.created);
        let now = util::now_ms();
        let mut conv = Session {
            id: CONVERSATION.into(),
            title: "Conversation".into(),
            created: old.first().map(|(_, s)| s.created).unwrap_or(now),
            updated: now,
            board: None,
            pinned: false,
            summary: None,
            summarized: 0,
            compacted: 0,
            compact: None,
            refs: Vec::new(),
            messages: Vec::new(),
        };
        for (_, s) in &old {
            if s.messages.is_empty() {
                continue;
            }
            if !conv.messages.is_empty() {
                conv.messages.push(Message::topic(s.title.trim(), s.messages[0].at));
            }
            conv.messages.extend(s.messages.iter().cloned());
            if s.board.is_some() {
                conv.board = s.board.clone();
            }
        }
        // The last session's summary still describes the current topic.
        if let Some((_, last)) = old.iter().rev().find(|(_, s)| !s.messages.is_empty()) {
            if last.summary.is_some() && last.summarized >= last.messages.len() {
                conv.summary = last.summary.clone();
                conv.summarized = conv.messages.len();
            }
        }
        self.save_session(&conv)?;
        if !old.is_empty() {
            let merged = dir.join("merged");
            std::fs::create_dir_all(&merged)?;
            for (path, _) in &old {
                if let Some(name) = path.file_name() {
                    std::fs::rename(path, merged.join(name))?;
                }
            }
        }
        Ok(conv)
    }

    /// The conversation of one board. The project's single conversation of earlier versions
    /// goes to the board it was last about (or to the board asked for), once; its file is
    /// kept in `sessions/merged/`.
    pub fn board_conversation(&self, board: &str) -> io::Result<Session> {
        let id = format!("board-{board}");
        if !util::is_safe_name(board) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad board id"));
        }
        // Very old projects had several sessions: they become the one conversation first.
        if self.load_session(CONVERSATION).is_err() && self.has_old_sessions() {
            self.conversation()?;
        }
        if let Ok(old) = self.load_session(CONVERSATION) {
            let boards: Vec<String> = self.boards()?.into_iter().map(|b| b.id).collect();
            let to = old.board.clone().filter(|b| boards.contains(b)).unwrap_or_else(|| board.to_string());
            let target = format!("board-{to}");
            if self.load_session(&target).is_err() {
                let mut moved = old.clone();
                moved.id = target;
                moved.board = Some(to);
                self.save_session(&moved)?;
            }
            let merged = self.dot().join("sessions").join("merged");
            std::fs::create_dir_all(&merged)?;
            // Never over an earlier copy.
            let mut keep = merged.join(format!("{CONVERSATION}.json"));
            if keep.exists() {
                keep = merged.join(format!("{CONVERSATION}-{}.json", util::short_id()));
            }
            std::fs::rename(self.session_file(CONVERSATION)?, keep)?;
        }
        if let Ok(mut s) = self.load_session(&id) {
            // Conversations from before references were kept: their sources become the list.
            if s.refs.is_empty() {
                for m in &s.messages {
                    for src in &m.sources {
                        if (src.starts_with("http://") || src.starts_with("https://")) && !s.refs.iter().any(|r| &r.url == src) {
                            s.refs.push(Ref::from_url(src, m.at));
                        }
                    }
                }
                if !s.refs.is_empty() {
                    self.save_session(&s)?;
                }
            }
            return Ok(s);
        }
        let now = util::now_ms();
        let s = Session {
            id,
            title: "Conversation".into(),
            created: now,
            updated: now,
            board: Some(board.to_string()),
            pinned: false,
            summary: None,
            summarized: 0,
            compacted: 0,
            compact: None,
            refs: Vec::new(),
            messages: Vec::new(),
        };
        self.save_session(&s)?;
        Ok(s)
    }

    /// Session files from before conversations (not a board's, not the project's one).
    fn has_old_sessions(&self) -> bool {
        let Ok(entries) = std::fs::read_dir(self.dot().join("sessions")) else { return false };
        entries.flatten().any(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.ends_with(".json") && !name.starts_with("board-") && name != format!("{CONVERSATION}.json")
        })
    }

    /// Adds sources to a board's references (new ones last; known ones get any details they lacked).
    pub fn add_refs(&self, id: &str, refs: &[Ref]) -> io::Result<Session> {
        let mut s = self.load_session(id)?;
        for r in refs {
            match s.refs.iter_mut().find(|x| x.url == r.url) {
                Some(x) => {
                    if x.authors.is_empty() && !r.authors.is_empty() {
                        let (at, removed) = (x.at, x.removed);
                        *x = Ref { at, removed, ..r.clone() };
                    }
                }
                None => s.refs.push(r.clone()),
            }
        }
        self.save_session(&s)?;
        Ok(s)
    }

    /// Deletes a reference from a board (or brings it back).
    pub fn set_ref_removed(&self, id: &str, url: &str, removed: bool) -> io::Result<Session> {
        let mut s = self.load_session(id)?;
        if let Some(r) = s.refs.iter_mut().find(|r| r.url == url) {
            r.removed = removed;
        }
        self.save_session(&s)?;
        Ok(s)
    }

    /// Auto-compact: the first `upto` messages are now represented by `text`.
    pub fn set_compact(&self, id: &str, upto: usize, text: &str) -> io::Result<Session> {
        let mut s = self.load_session(id)?;
        s.compacted = upto.min(s.messages.len());
        s.compact = Some(text.trim().to_string());
        self.save_session(&s)?;
        Ok(s)
    }

    /// Starts a new topic in a board's conversation: the AI no longer sees the messages before it.
    pub fn new_topic(&self, board: &str) -> io::Result<Session> {
        let mut s = self.board_conversation(board)?;
        if s.messages.last().is_none_or(|m| m.role == "topic") {
            return Ok(s);
        }
        let now = util::now_ms();
        s.messages.push(Message::topic("", now));
        s.summary = None;
        s.summarized = s.messages.len();
        s.compacted = 0;
        s.compact = None;
        s.updated = now;
        self.save_session(&s)?;
        Ok(s)
    }

    // ----- sessions ----------------------------------------------------------

    fn session_file(&self, id: &str) -> io::Result<PathBuf> {
        if !util::is_safe_name(id) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad session id"));
        }
        Ok(self.dot().join("sessions").join(format!("{id}.json")))
    }

    /// Sessions, most recently used first.
    pub fn sessions(&self) -> io::Result<Vec<SessionSummary>> {
        let dir = self.dot().join("sessions");
        let mut out = Vec::new();
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            // A damaged session file is skipped rather than hiding all the others.
            if let Ok(Some(s)) = util::read_json::<Session>(&path) {
                out.push(SessionSummary {
                    id: s.id,
                    title: s.title,
                    updated: s.updated,
                    messages: s.messages.len(),
                    pinned: s.pinned,
                    summary: s.summary,
                });
            }
        }
        // Pinned sessions first, then the most recent.
        out.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated.cmp(&a.updated)));
        Ok(out)
    }

    pub fn create_session(&self, title: &str) -> io::Result<Session> {
        let now = util::now_ms();
        let slug = util::slug(title);
        let id = if slug.is_empty() || slug == "new-session" {
            format!("{}-{}", util::date_string(now), util::short_id())
        } else {
            format!("{}-{slug}-{}", util::date_string(now), util::short_id())
        };
        let session = Session {
            id,
            title: title.trim().to_string(),
            created: now,
            updated: now,
            board: None,
            pinned: false,
            summary: None,
            summarized: 0,
            compacted: 0,
            compact: None,
            refs: Vec::new(),
            messages: Vec::new(),
        };
        self.save_session(&session)?;
        Ok(session)
    }

    pub fn load_session(&self, id: &str) -> io::Result<Session> {
        util::read_json::<Session>(&self.session_file(id)?)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "session not found"))
    }

    fn save_session(&self, session: &Session) -> io::Result<()> {
        util::write_json(&self.session_file(&session.id)?, session)
    }

    pub fn rename_session(&self, id: &str, title: &str) -> io::Result<Session> {
        let mut s = self.load_session(id)?;
        s.title = title.trim().to_string();
        s.updated = util::now_ms();
        self.save_session(&s)?;
        Ok(s)
    }

    /// Adds the AI's answer to a session.
    pub fn add_answer(&self, id: &str, text: &str, model: &str, stopped: bool, edits: &[String], sources: &[String], usage: Option<Usage>) -> io::Result<Session> {
        let mut s = self.load_session(id)?;
        let now = util::now_ms();
        s.messages.push(Message {
            role: "assistant".into(),
            text: text.into(),
            at: now,
            model: Some(model.into()),
            stopped,
            edits: edits.to_vec(),
            sources: sources.to_vec(),
            usage,
        });
        s.updated = now;
        self.save_session(&s)?;
        Ok(s)
    }

    /// Deletes `count` messages from `start` (a question and its answer, say). The summary
    /// marks move back so they still cover the same messages.
    pub fn delete_messages(&self, id: &str, start: usize, count: usize) -> io::Result<Session> {
        let mut s = self.load_session(id)?;
        let end = (start + count).min(s.messages.len());
        if start >= end {
            return Ok(s);
        }
        s.messages.drain(start..end);
        let gone = end - start;
        let shift = |n: usize| if n <= start { n } else if n >= end { n - gone } else { start };
        s.summarized = shift(s.summarized);
        if s.compacted > 0 {
            s.compacted = shift(s.compacted);
            if s.compacted == 0 {
                s.compact = None;
            }
        }
        s.updated = util::now_ms();
        self.save_session(&s)?;
        Ok(s)
    }

    /// Keeps only the first `keep` messages: used to regenerate an answer or edit a message.
    pub fn truncate_session(&self, id: &str, keep: usize) -> io::Result<Session> {
        let mut s = self.load_session(id)?;
        s.messages.truncate(keep);
        // A compact summary of messages that are gone no longer applies.
        if s.compacted > s.messages.len() {
            s.compacted = 0;
            s.compact = None;
        }
        s.updated = util::now_ms();
        self.save_session(&s)?;
        Ok(s)
    }

    /// Saves the AI's summary. Its title replaces the session's only if the session still
    /// has the title made from its first message (a name you chose is kept).
    pub fn set_summary(&self, id: &str, summary: &str, title: Option<&str>) -> io::Result<Session> {
        let mut s = self.load_session(id)?;
        let auto = s.messages.iter().find(|m| m.role == "user").map(|m| title_from(&m.text));
        if let (Some(t), Some(auto)) = (title.map(str::trim).filter(|t| !t.is_empty()), auto) {
            if s.title == auto {
                s.title = title_from(t);
            }
        }
        s.summary = Some(summary.trim().to_string());
        s.summarized = s.messages.len();
        self.save_session(&s)?;
        Ok(s)
    }

    pub fn pin_session(&self, id: &str, pinned: bool) -> io::Result<Session> {
        let mut s = self.load_session(id)?;
        s.pinned = pinned;
        self.save_session(&s)?;
        Ok(s)
    }

    // ----- instructions ------------------------------------------------------

    fn instructions_file(&self) -> PathBuf {
        self.dot().join("instructions.md")
    }

    /// The project's instructions for the AI (`.pboard/instructions.md`); empty if there are none.
    pub fn instructions(&self) -> io::Result<String> {
        match std::fs::read_to_string(self.instructions_file()) {
            Ok(t) => Ok(t),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e),
        }
    }

    pub fn set_instructions(&self, text: &str) -> io::Result<()> {
        let path = self.instructions_file();
        if text.trim().is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        util::write_atomic(&path, text.as_bytes())
    }

    // ----- details ------------------------------------------------------------

    /// Everything worth knowing about the project at a glance (sizes are read from disk).
    pub fn details(&self) -> io::Result<Details> {
        let created = util::read_json::<ProjectFile>(&self.dot().join("project.json"))?.map(|p| p.created).unwrap_or(0);
        let (total_bytes, total_files, _) = dir_size(&self.root);
        let (data_bytes, _, _) = dir_size(&self.dot());
        let (history_bytes, _, _) = dir_size(&self.dot().join("history.git"));
        let mut boards = Vec::new();
        let mut last_change = 0;
        for b in self.boards()? {
            let file = self.board_file(&b.id)?;
            let xml = std::fs::read_to_string(&file).unwrap_or_default();
            let modified = std::fs::metadata(&file).and_then(|m| m.modified()).ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
            last_change = last_change.max(modified);
            boards.push(BoardDetails { title: b.title, shapes: xml.matches("vertex=\"1\"").count(), arrows: xml.matches("edge=\"1\"").count(), modified });
        }
        let mut kinds: Vec<KindCount> = Vec::new();
        for f in crate::index::list(&self.root) {
            match kinds.iter_mut().find(|k| k.kind == f.kind) {
                Some(k) => { k.files += 1; k.bytes += f.size; }
                None => kinds.push(KindCount { kind: f.kind.to_string(), files: 1, bytes: f.size }),
            }
        }
        kinds.sort_by(|a, b| b.files.cmp(&a.files));
        // Every board's conversation counts.
        let (mut messages, mut topics) = (0, 0);
        for b in self.boards()? {
            if let Ok(conv) = self.load_session(&format!("board-{}", b.id)) {
                last_change = last_change.max(conv.updated);
                messages += conv.messages.iter().filter(|m| m.role != "topic").count();
                if !conv.messages.is_empty() {
                    topics += 1 + conv.messages.iter().filter(|m| m.role == "topic").count();
                }
            }
        }
        Ok(Details {
            path: self.root.display().to_string(),
            created,
            last_change,
            total_bytes,
            total_files,
            data_bytes,
            history_bytes,
            boards,
            kinds,
            messages,
            topics,
            memory: self.memory().len(),
            has_instructions: !self.instructions().unwrap_or_default().trim().is_empty(),
        })
    }

    // ----- memory: facts the AI keeps about the project -----------------------

    fn memory_file(&self) -> PathBuf {
        self.dot().join("memory.md")
    }

    /// What the AI remembers about the project (`.pboard/memory.md`), one fact per line.
    pub fn memory(&self) -> Vec<String> {
        std::fs::read_to_string(self.memory_file())
            .unwrap_or_default()
            .lines()
            .map(|l| l.trim().trim_start_matches("- ").trim().to_string())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    }

    /// Remembers a fact (once; the oldest go past 40).
    pub fn remember(&self, fact: &str) -> io::Result<()> {
        let fact = fact.trim().trim_end_matches('.').trim().to_string();
        if fact.is_empty() {
            return Ok(());
        }
        let mut facts = self.memory();
        facts.retain(|f| f.to_lowercase() != fact.to_lowercase());
        facts.push(fact);
        let start = facts.len().saturating_sub(40);
        self.set_memory(&facts[start..].iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n"))
    }

    pub fn set_memory(&self, text: &str) -> io::Result<()> {
        let path = self.memory_file();
        if text.trim().is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        util::write_atomic(&path, format!("# What the AI remembers about this project\n\n{}\n", text.trim()).as_bytes())
    }

    pub fn delete_session(&self, id: &str) -> io::Result<()> {
        std::fs::remove_file(self.session_file(id)?)
    }

    pub fn add_message(&self, id: &str, role: &str, text: &str, board: Option<&str>) -> io::Result<Session> {
        // (A topic divider is added with `new_topic`.)
        if role != "user" && role != "assistant" {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad role"));
        }
        let mut s = self.load_session(id)?;
        let now = util::now_ms();
        // The first message names an untitled session, like other chat apps.
        if s.messages.is_empty() && role == "user" && (s.title.is_empty() || s.title == "New session") {
            s.title = title_from(text);
        }
        s.messages.push(Message { role: role.into(), text: text.into(), at: now, model: None, stopped: false, edits: Vec::new(), sources: Vec::new(), usage: None });
        if let Some(b) = board {
            s.board = Some(b.into());
        }
        s.updated = now;
        self.save_session(&s)?;
        Ok(s)
    }
}

/// A project at a glance (Settings → Project).
#[derive(Debug, Serialize)]
pub struct Details {
    pub path: String,
    pub created: u64,
    pub last_change: u64,
    /// The whole folder, Patoboard's data included.
    pub total_bytes: u64,
    pub total_files: u64,
    /// `.pboard/` (boards, conversation, history, search index).
    pub data_bytes: u64,
    pub history_bytes: u64,
    pub boards: Vec<BoardDetails>,
    /// Your files (not Patoboard's), by kind.
    pub kinds: Vec<KindCount>,
    pub messages: usize,
    pub topics: usize,
    pub memory: usize,
    pub has_instructions: bool,
}

#[derive(Debug, Serialize)]
pub struct BoardDetails {
    pub title: String,
    pub shapes: usize,
    pub arrows: usize,
    pub modified: u64,
}

#[derive(Debug, Serialize)]
pub struct KindCount {
    pub kind: String,
    pub files: u64,
    pub bytes: u64,
}

/// Bytes, files and folders under a folder (links are not followed).
pub fn dir_size(dir: &Path) -> (u64, u64, u64) {
    let (mut bytes, mut files, mut dirs) = (0, 0, 0);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let Ok(meta) = e.path().symlink_metadata() else { continue };
            if meta.is_dir() {
                dirs += 1;
                stack.push(e.path());
            } else if meta.is_file() {
                files += 1;
                bytes += meta.len();
            }
        }
    }
    (bytes, files, dirs)
}

/// Patoboard's folder inside a project.
pub const DOT: &str = ".pboard";

/// Projects made before it was renamed keep their data in `.board/`: it becomes `.pboard/`
/// (only a folder that is really Patoboard's, with its `project.json`).
pub fn migrate(root: &Path) {
    let (old, new) = (root.join(".board"), root.join(DOT));
    if new.exists() {
        return;
    }
    let ours = util::read_json::<ProjectFile>(&old.join("project.json")).ok().flatten().is_some_and(|p| p.format == "patoboard-project");
    if ours {
        if let Err(e) = std::fs::rename(&old, &new) {
            eprintln!("Could not rename {} to .pboard: {e}", old.display());
        }
    }
}

/// The id of the project's one conversation.
pub const CONVERSATION: &str = "conversation";

impl Message {
    /// A "new topic" divider: what comes after it starts fresh for the AI.
    pub fn topic(title: &str, at: u64) -> Self {
        Message { role: "topic".into(), text: title.into(), at, model: None, stopped: false, edits: Vec::new(), sources: Vec::new(), usage: None }
    }
}

/// The messages of the current topic: those after the last divider.
pub fn current_topic(messages: &[Message]) -> &[Message] {
    match messages.iter().rposition(|m| m.role == "topic") {
        Some(i) => &messages[i + 1..],
        None => messages,
    }
}

/// A readable title for a board without one: "user-flow" -> "User flow".
fn title_from_id(id: &str) -> String {
    let text = id.replace('-', " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A session title from a first message: the first line, cut at a word near 48 characters.
fn title_from(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or("").trim();
    if line.chars().count() <= 48 {
        return line.to_string();
    }
    let cut: String = line.chars().take(48).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > 20 => &cut[..i],
        _ => cut.as_str(),
    };
    format!("{}…", cut.trim_end_matches([' ', ',', '.', ';', ':']))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("patoboard-{}", util::short_id())).join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn new_folder_gets_board_session_and_name() {
        let root = temp_folder("projectA");
        std::fs::write(root.join("spec.pdf"), b"%PDF").unwrap();
        let p = Project::open(&root).unwrap();

        assert_eq!(p.name().unwrap(), "projectA");
        let boards = p.boards().unwrap();
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].id, "main");
        assert!(std::fs::read_to_string(p.board_file("main").unwrap()).unwrap().contains("Sign up"));
        assert_eq!(p.board_conversation("main").unwrap().id, "board-main");
        // The user's own files are untouched.
        assert_eq!(std::fs::read(root.join("spec.pdf")).unwrap(), b"%PDF");

        // Opening again keeps what is there instead of adding more.
        p.rename("My startup").unwrap();
        let again = Project::open(&root).unwrap();
        assert_eq!(again.name().unwrap(), "My startup");
        assert_eq!(again.boards().unwrap().len(), 1);
        assert_eq!(again.sessions().unwrap().len(), 1);
    }

    #[test]
    fn titles_cut_at_a_word() {
        assert_eq!(title_from("Short question"), "Short question");
        assert_eq!(
            title_from("What step is missing between sign up and the first project?"),
            "What step is missing between sign up and the…"
        );
        assert_eq!(title_from("First line\nsecond line"), "First line");
        assert_eq!(title_from_id("user-flow"), "User flow");
    }

    #[test]
    fn opening_a_missing_folder_fails() {
        assert!(Project::open(Path::new("/definitely/not/here")).is_err());
    }

    #[test]
    fn boards_keep_the_order_they_were_made_in() {
        let p = Project::open(&temp_folder("p")).unwrap();
        // Many in a burst (several within one millisecond): still in the order made, Main first.
        let made: Vec<String> = ["Zeta", "Alpha", "Mid", "Beta", "Omega", "Aardvark"].iter().map(|t| p.create_board(t).unwrap().title).collect();
        let titles: Vec<String> = p.boards().unwrap().into_iter().map(|b| b.title).collect();
        assert_eq!(titles[0], "Main");
        assert_eq!(&titles[1..], &made[..]);
    }

    #[test]
    fn deleting_boards_and_messages() {
        let p = Project::open(&temp_folder("p")).unwrap();
        let b = p.create_board("Old").unwrap();
        p.board_conversation(&b.id).unwrap();
        p.add_message(&format!("board-{}", b.id), "user", "Hi", None).unwrap();
        p.delete_board(&b.id).unwrap();
        assert!(p.dot().join(format!("sessions/deleted/board-{}.json", b.id)).exists());
        assert!(p.board_conversation(&b.id).unwrap().messages.is_empty(), "a new board of the same name starts fresh");

        let id = "board-main";
        p.board_conversation("main").unwrap();
        for (r, t) in [("user", "Q1"), ("assistant", "A1"), ("user", "oops"), ("user", "Q2"), ("assistant", "A2")] {
            if r == "user" { p.add_message(id, r, t, None).unwrap(); } else { p.add_answer(id, t, "m", false, &[], &[], None).unwrap(); }
        }
        p.set_compact(id, 4, "summary").unwrap();
        let s = p.delete_messages(id, 2, 1).unwrap();
        let texts: Vec<_> = s.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["Q1", "A1", "Q2", "A2"]);
        assert_eq!(s.compacted, 3, "the compact mark still covers the same messages");
    }

    #[test]
    fn boards_get_unique_ids() {
        let p = Project::open(&temp_folder("p")).unwrap();
        let a = p.create_board("Architecture").unwrap();
        let b = p.create_board("Architecture").unwrap();
        let c = p.create_board("البنية").unwrap();
        assert_eq!(a.id, "architecture");
        assert_ne!(a.id, b.id);
        assert!(c.id.starts_with("board-"));
        assert_eq!(c.title, "البنية");
        let titles: Vec<_> = p.boards().unwrap().into_iter().map(|b| b.title).collect();
        assert_eq!(titles[0], "Main");
        assert_eq!(titles.len(), 4);
        assert!(p.board_file("../evil").is_err());
    }

    #[test]
    fn sessions_store_messages_and_title_from_first_message() {
        let p = Project::open(&temp_folder("p")).unwrap();
        let s = p.create_session("New session").unwrap();
        let s = p.add_message(&s.id, "user", "What step is missing in this flow?", Some("main")).unwrap();
        assert_eq!(s.title, "What step is missing in this flow?");
        assert_eq!(s.board.as_deref(), Some("main"));
        let s = p.add_message(&s.id, "assistant", "A welcome tour.", None).unwrap();
        assert_eq!(s.messages.len(), 2);

        let renamed = p.rename_session(&s.id, "Onboarding review").unwrap();
        assert_eq!(p.load_session(&s.id).unwrap(), renamed);
        assert_eq!(p.sessions().unwrap()[0].id, s.id); // most recent first

        p.delete_session(&s.id).unwrap();
        assert!(p.load_session(&s.id).is_err());
        assert!(p.add_message("x", "system", "no", None).is_err());
    }

    #[test]
    fn answers_truncate_pins_and_instructions() {
        let p = Project::open(&temp_folder("p")).unwrap();
        let s = p.create_session("New session").unwrap();
        p.add_message(&s.id, "user", "Hi", None).unwrap();
        let after = p.add_answer(&s.id, "Hello", "Qwen3 8B", true, &["Add “x”".to_string()], &[], None).unwrap();
        assert_eq!(after.messages[1].model.as_deref(), Some("Qwen3 8B"));
        assert!(after.messages[1].stopped);
        assert_eq!(p.truncate_session(&s.id, 1).unwrap().messages.len(), 1);

        let other = p.create_session("New session").unwrap();
        p.pin_session(&s.id, true).unwrap();
        let list = p.sessions().unwrap();
        assert_eq!(list[0].id, s.id, "pinned comes first even when older");
        assert_ne!(list[0].id, other.id);

        assert_eq!(p.instructions().unwrap(), "");
        p.set_instructions("Answer briefly.").unwrap();
        assert_eq!(p.instructions().unwrap(), "Answer briefly.");
        p.set_instructions("  ").unwrap();
        assert_eq!(p.instructions().unwrap(), "");
    }

    #[test]
    fn summaries_keep_chosen_titles() {
        let p = Project::open(&temp_folder("p")).unwrap();
        let s = p.create_session("New session").unwrap();
        p.add_message(&s.id, "user", "what is missing in this flow", None).unwrap();
        let s2 = p.set_summary(&s.id, "Found a missing resend step.", Some("Missing resend step")).unwrap();
        assert_eq!(s2.title, "Missing resend step");
        assert_eq!(s2.summarized, 1);
        p.rename_session(&s.id, "My name").unwrap();
        let s3 = p.set_summary(&s.id, "Again.", Some("Other")).unwrap();
        assert_eq!(s3.title, "My name", "a title you chose is kept");
        assert_eq!(p.sessions().unwrap()[0].summary.as_deref(), Some("Again."));
    }

    #[test]
    fn each_board_has_its_own_conversation_made_from_older_ones() {
        let dir = temp_folder("conversation");
        let p = Project::open(&dir).unwrap();
        // A new project: no conversation file until a board's is asked for.
        assert_eq!(p.sessions().unwrap().len(), 0);
        let main = p.board_conversation("main").unwrap();
        assert_eq!((main.id.as_str(), main.board.as_deref()), ("board-main", Some("main")));
        let other = p.create_board("Second").unwrap();
        assert!(p.board_conversation(&other.id).unwrap().messages.is_empty());

        // An older project: two sessions, no conversation yet. They are merged, and the
        // result goes to the board they were about.
        for f in std::fs::read_dir(p.dot().join("sessions")).unwrap().flatten() {
            if f.path().is_file() { std::fs::remove_file(f.path()).unwrap(); }
        }
        let a = p.create_session("New session").unwrap();
        p.add_message(&a.id, "user", "First question", None).unwrap();
        p.add_answer(&a.id, "First answer", "m", false, &[], &[], None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b = p.create_session("New session").unwrap();
        p.add_message(&b.id, "user", "Second question", Some("main")).unwrap();
        p.create_session("New session").unwrap(); // empty: dropped

        // Asked for from the second board: it still lands on "main", where it was.
        let p = Project::open(&dir).unwrap();
        assert!(p.board_conversation(&other.id).unwrap().messages.is_empty());
        let c = p.board_conversation("main").unwrap();
        let roles: Vec<_> = c.messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "topic", "user"]);
        assert_eq!(c.messages[2].text, "Second question");
        assert!(p.load_session(CONVERSATION).is_err(), "the old file is moved away");
        assert!(p.dot().join("sessions/merged/conversation.json").exists());

        // New topic: once, per board, and the AI only sees what follows it.
        let c = p.new_topic("main").unwrap();
        assert_eq!(p.new_topic("main").unwrap().messages.len(), c.messages.len());
        assert!(current_topic(&c.messages).is_empty());
        let c = p.add_message("board-main", "user", "Fresh", None).unwrap();
        assert_eq!(current_topic(&c.messages).len(), 1);

        // Compacting, and a truncation that removes compacted messages undoes it.
        let c = p.set_compact("board-main", 3, "They asked two questions.").unwrap();
        assert_eq!((c.compacted, c.compact.as_deref()), (3, Some("They asked two questions.")));
        let c = p.truncate_session("board-main", 2).unwrap();
        assert_eq!((c.compacted, c.compact), (0, None));
    }

    #[test]
    fn details_describe_the_project() {
        let dir = temp_folder("details");
        std::fs::write(dir.join("spec.md"), "# Spec").unwrap();
        let p = Project::open(&dir).unwrap();
        p.board_conversation("main").unwrap();
        p.add_message("board-main", "user", "Hello", None).unwrap();
        p.remember("Launch is in March").unwrap();
        let d = p.details().unwrap();
        assert_eq!(d.boards.len(), 1);
        assert_eq!(d.messages, 1);
        assert_eq!(d.topics, 1);
        assert_eq!(d.memory, 1);
        assert!(d.total_bytes > d.data_bytes && d.data_bytes > 0);
        assert_eq!(d.kinds.iter().map(|k| k.files).sum::<u64>(), 1);
    }

    #[test]
    fn older_board_folders_become_pboard() {
        let dir = temp_folder("migrate");
        let p = Project::open(&dir).unwrap();
        p.board_conversation("main").unwrap();
        p.add_message("board-main", "user", "Kept", None).unwrap();
        std::fs::rename(dir.join(DOT), dir.join(".board")).unwrap();
        // Someone else's .board folder is left alone.
        let other = temp_folder("other");
        std::fs::create_dir_all(other.join(".board")).unwrap();
        std::fs::write(other.join(".board/project.json"), "{}").unwrap();
        migrate(&other);
        assert!(other.join(".board").is_dir());
        let again = Project::open(&dir).unwrap();
        assert!(!dir.join(".board").exists() && dir.join(DOT).is_dir());
        assert_eq!(again.board_conversation("main").unwrap().messages[0].text, "Kept");
    }
}
