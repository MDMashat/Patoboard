//! An MCP server inside Patoboard, so an AI agent such as Claude Code can see and edit your
//! boards while you watch: its edits run through the board like Patoboard's own AI (the
//! cursor, one undo step, a version in History).
//!
//! - Off unless turned on in Settings. Listens on 127.0.0.1 only (this Mac), and every
//!   request needs the secret token shown in Settings (`Authorization: Bearer …`).
//! - Transport: MCP "Streamable HTTP" with plain JSON answers (no server-sent events).
//!   `claude mcp add --transport http patoboard http://127.0.0.1:39417/mcp --header "Authorization: Bearer <token>"`
//! - Edits and reads go to the window (`mcp-request` events), which answers through
//!   `ai_edits_done`: the board you see is the board it changes.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use crate::{ai::Ai, index, tools, AppState};

pub const PORT: u16 = 39417;
const VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// The running server, to stop it, and its settings (`mcp.json` in the app's folder; kept
/// apart from the other settings so the window never writes the token back).
pub struct Mcp {
    server: Mutex<Option<Arc<tiny_http::Server>>>,
    file: std::path::PathBuf,
}

#[derive(serde::Serialize, serde::Deserialize, Default, Clone)]
pub struct Config {
    pub enabled: bool,
    pub token: String,
}

/// What Settings shows.
#[derive(serde::Serialize)]
pub struct Status {
    pub enabled: bool,
    pub running: bool,
    pub url: String,
    pub token: String,
    /// The command that connects Claude Code.
    pub command: String,
    pub error: Option<String>,
}

fn new_token() -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(format!("{:?}{}{}", std::time::SystemTime::now(), std::process::id(), crate::util::short_id()));
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let mut buf = [0u8; 32];
        if f.read_exact(&mut buf).is_ok() {
            h.update(buf);
        }
    }
    h.finalize().iter().take(20).map(|b| format!("{b:02x}")).collect()
}

impl Mcp {
    pub fn new(app_dir: &std::path::Path) -> Self {
        Self { server: Mutex::new(None), file: app_dir.join("mcp.json") }
    }

    pub fn config(&self) -> Config {
        crate::util::read_json::<Config>(&self.file).ok().flatten().unwrap_or_default()
    }

    /// Turns the server on or off (a token is made the first time).
    pub fn set(&self, app: &AppHandle, enabled: bool, renew: bool) -> Status {
        let mut c = self.config();
        if c.token.is_empty() || renew {
            c.token = new_token();
        }
        c.enabled = enabled;
        let _ = crate::util::write_json(&self.file, &c);
        self.stop();
        let error = if enabled { self.start(app, c.token.clone()).err() } else { None };
        self.status(error)
    }

    pub fn status(&self, error: Option<String>) -> Status {
        let c = self.config();
        let url = format!("http://127.0.0.1:{PORT}/mcp");
        Status {
            enabled: c.enabled,
            running: self.running(),
            command: format!("claude mcp add --transport http patoboard {url} --header \"Authorization: Bearer {}\"", c.token),
            url,
            token: c.token,
            error,
        }
    }
    pub fn running(&self) -> bool {
        self.server.lock().unwrap().is_some()
    }

    /// Starts the server (if it isn't running) with this token.
    pub fn start(&self, app: &AppHandle, token: String) -> Result<(), String> {
        let mut slot = self.server.lock().unwrap();
        if slot.is_some() {
            return Ok(());
        }
        let server = Arc::new(
            tiny_http::Server::http(("127.0.0.1", PORT)).map_err(|e| format!("Could not start the MCP server on port {PORT}: {e}"))?,
        );
        *slot = Some(server.clone());
        let app = app.clone();
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                let (app, token) = (app.clone(), token.clone());
                // A request may wait for the board to animate an edit: one thread each.
                std::thread::spawn(move || handle(&app, &token, request));
            }
        });
        Ok(())
    }

    pub fn stop(&self) {
        if let Some(s) = self.server.lock().unwrap().take() {
            s.unblock();
        }
    }
}

fn respond(request: tiny_http::Request, status: u16, body: Option<Value>) {
    let mut resp = match &body {
        Some(v) => tiny_http::Response::from_string(v.to_string()),
        None => tiny_http::Response::from_string(String::new()),
    }
    .with_status_code(status);
    if body.is_some() {
        resp.add_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap());
    }
    let _ = request.respond(resp);
}

fn handle(app: &AppHandle, token: &str, mut request: tiny_http::Request) {
    let header = |name: &'static str| request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str().to_string());
    if request.url().split('?').next() != Some("/mcp") {
        return respond(request, 404, None);
    }
    // A web page in a browser must not be able to talk to it (DNS rebinding).
    if let Some(origin) = header("Origin") {
        if !(origin.starts_with("http://127.0.0.1") || origin.starts_with("http://localhost") || origin == "null") {
            return respond(request, 403, None);
        }
    }
    if header("Authorization").as_deref() != Some(&format!("Bearer {token}")) {
        return respond(request, 401, Some(json!({"error": "Wrong or missing token. Copy the command from Patoboard → Settings → AI model → Claude Code."})));
    }
    if *request.method() != tiny_http::Method::Post {
        return respond(request, 405, None);
    }
    let mut body = String::new();
    if request.as_reader().read_to_string(&mut body).is_err() {
        return respond(request, 400, None);
    }
    let Ok(msg) = serde_json::from_str::<Value>(&body) else {
        return respond(request, 400, Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}})));
    };
    let answers: Vec<Value> = match &msg {
        Value::Array(batch) => batch.iter().filter_map(|m| rpc(app, m)).collect(),
        m => rpc(app, m).into_iter().collect(),
    };
    match (msg.is_array(), answers.len()) {
        (_, 0) => respond(request, 202, None),
        (false, _) => respond(request, 200, answers.into_iter().next()),
        (true, _) => respond(request, 200, Some(Value::Array(answers))),
    }
}

/// One JSON-RPC message; None for notifications.
fn rpc(app: &AppHandle, m: &Value) -> Option<Value> {
    let id = m.get("id").cloned()?;
    let method = m["method"].as_str().unwrap_or("");
    let ok = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
    Some(match method {
        "initialize" => {
            let asked = m["params"]["protocolVersion"].as_str().unwrap_or("");
            let version = if VERSIONS.contains(&asked) { asked } else { VERSIONS[0] };
            ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "patoboard", "title": "Patoboard", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({"tools": tool_list()})),
        "tools/call" => {
            let name = m["params"]["name"].as_str().unwrap_or("");
            let args = m["params"]["arguments"].clone();
            let args = if args.is_object() { args } else { json!({}) };
            match tauri::async_runtime::block_on(call(app, name, &args)) {
                Ok(content) => ok(json!({"content": content, "isError": false})),
                Err(e) => ok(json!({"content": [{"type": "text", "text": e}], "isError": true})),
            }
        }
        _ => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Unknown method {method}")}}),
    })
}

const INSTRUCTIONS: &str = "Patoboard is a whiteboard app on this Mac. Start with get_state (the open project and board), \
then read_board (shapes with their ids) or view_board (a picture). Edit the board that is open with the board tools \
(add_diagram for several shapes with arrows, add_shape, add_flowchart, insert_step, connect, update_label, set_kind, set_color, move_shape, delete); \
refer to shapes by id or exact label. The user watches the edits happen and can undo them. open_board / open_project switch what is shown.";

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({"name": name, "description": description, "inputSchema": {"type": "object", "properties": properties, "required": required}})
}

fn tool_list() -> Vec<Value> {
    let s = |d: &str| json!({"type": "string", "description": d});
    let mut list = vec![
        tool("get_state", "What Patoboard shows now: the open project and board, the project's boards, and all projects.", json!({}), &[]),
        tool("open_project", "Open another project (by id from get_state).", json!({"id": s("The project's id")}), &["id"]),
        tool("open_board", "Show another board of the open project (by id from get_state). Edits go to the board shown.", json!({"id": s("The board's id")}), &["id"]),
        tool("create_board", "Make a new, empty board in the open project and show it.", json!({"title": s("The board's name")}), &["title"]),
        tool("read_board", "The board shown now: its shapes (id and label) and arrows (from → to). Set xml to true for the board's XML too.",
            json!({"xml": {"type": "boolean", "description": "Also return the board's XML"}}), &[]),
        tool("view_board", "A picture (PNG) of the board shown now.", json!({}), &[]),
        tool("list_files", "The open project's files (path, kind, size).", json!({}), &[]),
        tool("read_file", "Read a project file's text (text, Markdown, code, PDF), in parts of about 6000 characters.",
            json!({"path": s("The file's path in the project"), "part": {"type": "integer", "description": "Which part, from 1"}}), &["path"]),
    ];
    // The board tools Patoboard's own AI uses, with the same checks.
    for t in tools::board_tools().as_array().into_iter().flatten() {
        let f = &t["function"];
        let name = f["name"].as_str().unwrap_or("");
        if name == "expand_into_board" {
            continue;
        }
        list.push(json!({"name": name, "description": format!("Edit the board shown now: {}", f["description"].as_str().unwrap_or("")), "inputSchema": f["parameters"]}));
    }
    list
}

fn text(t: impl Into<String>) -> Vec<Value> {
    vec![json!({"type": "text", "text": t.into()})]
}

/// Asks the window to do something (`op`) and waits for its answer.
async fn ui(app: &AppHandle, op: &str, args: Value, wait_secs: u64) -> Result<Value, String> {
    let ai = app.state::<Ai>();
    let request = format!("mcp-{}", crate::util::short_id());
    let (tx, rx) = tokio::sync::oneshot::channel();
    ai.edit_waiters.lock().unwrap().insert(request.clone(), tx);
    app.emit("mcp-request", json!({"request": request, "op": op, "args": args})).map_err(|e| e.to_string())?;
    let out = tokio::time::timeout(Duration::from_secs(wait_secs), rx).await;
    ai.edit_waiters.lock().unwrap().remove(&request);
    let v = match out {
        Ok(Ok(v)) => v,
        _ => return Err("Patoboard's window did not answer (is it open?).".into()),
    };
    match v["error"].as_str() {
        Some(e) => Err(e.to_string()),
        None => Ok(v),
    }
}

async fn call(app: &AppHandle, name: &str, args: &Value) -> Result<Vec<Value>, String> {
    let arg = |k: &str| args[k].as_str().unwrap_or("").trim().to_string();
    match name {
        "get_state" => {
            let st = ui(app, "state", json!({}), 10).await?;
            let projects: Vec<Value> = {
                let state = app.state::<AppState>();
                let inner = state.inner.lock().unwrap();
                inner.store.projects.iter().map(|p| json!({"id": p.id, "name": p.name, "path": p.path})).collect()
            };
            Ok(text(serde_json::to_string_pretty(&json!({
                "open_project": st["project"], "open_board": st["board"], "boards": st["boards"], "projects": projects,
            })).unwrap_or_default()))
        }
        "open_project" => {
            let st = ui(app, "open_project", json!({"id": arg("id")}), 30).await?;
            Ok(text(format!("Opened the project “{}”; showing the board “{}”.", st["project"]["name"].as_str().unwrap_or(""), st["board"]["title"].as_str().unwrap_or(""))))
        }
        "open_board" => {
            let st = ui(app, "open_board", json!({"id": arg("id")}), 30).await?;
            Ok(text(format!("Showing the board “{}”.", st["board"]["title"].as_str().unwrap_or(""))))
        }
        "create_board" => {
            let title = arg("title");
            if title.is_empty() {
                return Err("The board needs a title.".into());
            }
            let st = ui(app, "create_board", json!({"title": title}), 30).await?;
            Ok(text(format!("Made and opened the board “{}” (id {}).", st["board"]["title"].as_str().unwrap_or(""), st["board"]["id"].as_str().unwrap_or(""))))
        }
        "read_board" => {
            let st = ui(app, "read", json!({}), 10).await?;
            let xml = st["xml"].as_str().unwrap_or("");
            let board = tools::Board::from_xml(xml);
            let mut out = format!("Board “{}” (id {}) in project “{}”:\n{}",
                st["board"]["title"].as_str().unwrap_or(""), st["board"]["id"].as_str().unwrap_or(""),
                st["project"]["name"].as_str().unwrap_or(""), board.describe());
            if args["xml"] == true {
                out.push_str("\nBoard XML:\n");
                out.push_str(xml);
            }
            Ok(text(out))
        }
        "view_board" => {
            let st = ui(app, "image", json!({}), 30).await?;
            let data = st["png"].as_str().ok_or("The board could not be exported.")?;
            let data = data.split_once("base64,").map(|(_, d)| d).unwrap_or(data);
            Ok(vec![json!({"type": "image", "data": data, "mimeType": "image/png"})])
        }
        "list_files" => {
            let root = project_root(app)?;
            let files = index::list(&root);
            Ok(text(files.iter().map(|f| format!("{} ({}, {} bytes)", f.rel, f.kind, f.size)).collect::<Vec<_>>().join("\n")))
        }
        "read_file" => {
            let root = project_root(app)?;
            let listed = index::list(&root);
            let f = index::find_file(&listed, &arg("path"))?.clone();
            let path = root.join(&f.rel);
            let all = tokio::task::spawn_blocking(move || index::extract(&path)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?
                .ok_or_else(|| format!("{} has no text to read (it is a {} file).", f.rel, f.kind))?;
            let part = args["part"].as_u64().unwrap_or(1).max(1) as usize;
            let chars: Vec<char> = all.chars().collect();
            let parts = chars.len().div_ceil(6000).max(1);
            if part > parts {
                return Err(format!("{} has {parts} part(s).", f.rel));
            }
            let piece: String = chars[(part - 1) * 6000..(part * 6000).min(chars.len())].iter().collect();
            Ok(text(format!("{} — part {part} of {parts}:\n{piece}", f.rel)))
        }
        board_tool => {
            // A board edit: checked like the AI's, then shown on the board by the window.
            let st = ui(app, "read", json!({}), 10).await?;
            let board = tools::Board::from_xml(st["xml"].as_str().unwrap_or(""));
            let listed = project_root(app).map(|r| index::list(&r)).unwrap_or_default();
            let mut call = tools::check(board_tool, &args.to_string(), &board, &listed)?;
            call["call"] = json!(format!("mcp{}", crate::util::short_id()));
            let step = call["step"].as_str().unwrap_or("").to_string();
            let res = ui(app, "edits", json!({"calls": [call]}), 300).await?;
            let r = res["results"].as_array().and_then(|a| a.first()).cloned().unwrap_or(json!({}));
            if r["ok"] != true {
                return Err(r["error"].as_str().unwrap_or("The edit could not be made.").to_string());
            }
            let mut out = format!("Done: {step}.");
            if let Some(id) = r["id"].as_str() {
                let made = matches!(board_tool, "add_shape" | "add_diagram" | "add_flowchart");
                out.push_str(&format!(" {} id: {id}.", if made { "New shape" } else { "Shape" }));
            }
            if let Some(keys) = r["keys"].as_object().filter(|k| !k.is_empty()) {
                out.push_str(&format!(" Shape ids by key: {}.", Value::Object(keys.clone())));
            } else if let Some(ids) = r["ids"].as_array().filter(|a| !a.is_empty()) {
                out.push_str(&format!(" New shape ids: {}.", Value::Array(ids.clone())));
            }
            Ok(text(out))
        }
    }
}

fn project_root(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    let state = app.state::<AppState>();
    let inner = state.inner.lock().unwrap();
    Ok(inner.cur()?.project.root().to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_tools_with_schemas() {
        let list = tool_list();
        let names: Vec<&str> = list.iter().filter_map(|t| t["name"].as_str()).collect();
        for n in ["get_state", "read_board", "view_board", "add_diagram", "add_shape", "connect", "delete"] {
            assert!(names.contains(&n), "{n}");
        }
        assert!(list.iter().all(|t| t["inputSchema"]["type"] == "object"));
    }
}
