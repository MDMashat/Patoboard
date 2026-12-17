//! Talking to the model: what it is told (the prompt) and streaming its answer back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{json, Value};

use crate::project::Message;

/// What the model knows about where it is.
pub struct Context<'a> {
    pub project: &'a str,
    pub board_title: &'a str,
    pub board_summary: &'a str,
    pub instructions: &'a str,
    pub today: &'a str,
    /// The app's language ("ar" makes Arabic the default for answers).
    pub language: &'a str,
    /// Files the user @-mentioned, with their text (already cut to fit).
    pub mentioned: &'a [(String, String)],
    /// The project's file paths, when searching all files is on (empty otherwise).
    pub file_list: &'a [String],
    /// Passages found in the project's files for the question: (path, text).
    pub passages: &'a [(String, String)],
    /// Pages looked up on the web for the question: (title, url, text).
    pub web: &'a [(String, String, String)],
    /// Each page's reference number in this conversation (as listed in Assets); empty: 1, 2, 3…
    pub web_numbers: &'a [usize],
    /// What the AI remembers about the project (from earlier conversations).
    pub memory: &'a [String],
}

/// Marks the web results in the prompt (the agent checks for it).
pub const WEB_MARK: &str = "Sources looked up for this question (Wikipedia and journal articles)";

pub fn system_prompt(c: &Context) -> String {
    let mut s = format!(
        "You are the AI assistant inside Patoboard, a whiteboard app where people organize their ideas.\n\
         The user is working in the project \"{}\". Today is {}.\n\n\
         Rules:\n\
         - Answer questions about the board and the ideas on it. Refer to shapes by their label; ids like s1 are internal, never show them.\n\
         - Be concise and practical. Use short Markdown lists when they help.\n\
         - Reply in the language the user writes in (Arabic or English).\n\
         - You can change the board with your tools (add_shape, insert_step, connect, update_label, set_kind, set_color, move_shape, delete). \
         Use them only when the user asks for a change, or clearly wants one (\"add\", \"draw\", \"fix\", \"connect\", \"rename\"…). \
         A question is answered in words, without changing the board. \
         Do the WHOLE request, not just the first part: keep calling tools, one after another, until every shape, \
         arrow, label and board asked for is there (a flow of 6 steps needs 6 shapes and 5 arrows, or one add_flowchart). \
         Only then reply in one or two sentences saying what you changed.\n\
         - For a whole diagram (a family tree, an org chart, a mind map, a process with branches) use add_diagram once, \
         with every shape and arrow. For a straight sequence of steps, add_flowchart. For one or two changes, the small tools.\n\
         - Good diagrams: labels of 2 to 6 words (\"Sign transaction\", not a sentence); a choice or check is a \"decision\" \
         shape with labelled arrows out of it (\"yes\" / \"no\" for a yes-or-no question, the options themselves for a choice, \"card\" / \"cash\"), so a process with a check is ONE add_diagram, not a flowchart. \
         For \"how X works\", draw the real mechanism from the first action to the result, in 6 to 12 concrete steps \
         (for email: write the message, the app sends it to its mail server, the server looks up the recipient's server, \
         passes the message on, it is checked for spam, it lands in the inbox, the recipient opens it) — not its history or a list of facts. \
         Steps follow a sensible real order.\n\
         - Pick each shape's kind by what it is, as in standard diagrams: ellipse for start and end, rounded for a step, \
         decision for a check, cylinder for a database, document for a document, parallelogram for input/output, \
         person for a person or role, cloud for the internet or an outside service, circle for a mind map's centre.\n\
         - Change only what was asked: don't recolour, reshape or move shapes the request didn't mention.\n\
         - The board list gives each shape's kind (sticky note, circle, decision diamond, freehand drawing…), colour and size: \
         use them when the user says \"the yellow note\", \"the circles\" or \"the biggest box\".\n\
         - To extend what is on the board, add ONLY the new shapes and connect them to the existing ones by id; never redraw what is there.\n\
         - To put a new step INTO a flow (\"after X\", \"between X and Y\", \"before Y\"), use insert_step: it reconnects \
         the arrows and makes room. add_shape + connect is only for a step at the end or on its own.\n\
         - To work out one idea in detail, expand_into_board opens it as its own board; then draw there.\n\
         - Answer the question itself; never just repeat it back.\n\
         - If the board does not contain what is asked about, say so instead of guessing.\n\
         - Never invent specific facts about real people or events: names, family relations, dates, numbers, prices or quotes. \
         If a request needs such facts and you are not sure of them, use clear placeholders (\"Name?\", \"Year?\") and say what is missing. \
         General knowledge, ideas and how things work are fine: do the request without asking first.\n",
        c.project, c.today
    );
    s.push_str(
        "- You can read the project's files with read_file. When you use a file, name it as @path \
         (@ followed by the file's path in the project's file list) so the user can open it. Quote the file instead of guessing. \
         Only read files the question is about or that the list shows; never read or mention a file that isn't there.\n",
    );
    if !c.file_list.is_empty() {
        s.push_str("- search_files searches the text of every file in the project. Use it when the answer may be in a file.\n");
    }
    // The window's language is the default for answers (a question in another language wins).
    let app_lang = match c.language {
        "ar" => Some("Arabic"),
        "es" => Some("Spanish"),
        "fr" => Some("French"),
        _ => None,
    };
    if let Some(name) = app_lang {
        s.push_str(&format!(
            "- The app is in {name}: answer in {name} unless the user writes in another language. Labels you put on the board are in the user's language too.\n"
        ));
    }
    if !c.memory.is_empty() {
        s.push_str("\nWhat you remember about this project (facts the user asked you to remember; use them):\n");
        for f in c.memory {
            s.push_str(&format!("- {}\n", f.trim()));
        }
    }
    if !c.instructions.trim().is_empty() {
        s.push_str("\nThe project's instructions (follow them):\n");
        s.push_str(c.instructions.trim());
        s.push('\n');
    }
    if !c.file_list.is_empty() {
        s.push_str(&format!("\nThe project's files ({}):\n", c.file_list.len()));
        for f in c.file_list.iter().take(150) {
            s.push_str(&format!("  {f}\n"));
        }
        if c.file_list.len() > 150 {
            s.push_str("  … and more (use search_files)\n");
        }
    }
    if !c.passages.is_empty() {
        s.push_str("\nPassages from the project's files that may answer the question (cite the file as @path; if they don't answer it, say so):\n");
        for (rel, text) in c.passages {
            s.push_str(&format!("--- @{rel}\n{}\n", text.trim()));
        }
    }
    if !c.web.is_empty() {
        s.push_str(&format!("\n{WEB_MARK}. Use them for facts and cite each by its own number in brackets, as given here \
            (for example [3]); if they don't cover something, say so instead of guessing:\n"));
        for (i, (title, url, text)) in c.web.iter().enumerate() {
            let n = c.web_numbers.get(i).copied().unwrap_or(i + 1);
            s.push_str(&format!("[{n}] {title} — {url}\n{}\n", text.trim()));
        }
    }
    for (rel, text) in c.mentioned {
        s.push_str(&format!("\nThe user mentioned @{rel}. Its content:\n<<<\n{}\n>>>\n", text.trim()));
    }
    s.push_str(&format!("\nThe board \"{}\" right now:\n{}", c.board_title, c.board_summary.trim_end()));
    s
}

/// The exact number of tokens `text` takes for the running model (the engine's own count).
pub async fn count_tokens(port: u16, text: &str) -> Option<u64> {
    if text.is_empty() {
        return Some(0);
    }
    let resp = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}/tokenize"))
        .json(&json!({"content": text}))
        .send()
        .await
        .ok()?;
    let v: Value = resp.json().await.ok()?;
    v["tokens"].as_array().map(|t| t.len() as u64)
}

/// Rough size in tokens, without the engine.
pub fn estimate_tokens(text: &str) -> usize {
    tokens(text)
}

/// Rough size in tokens: about 3 characters per token for English, fewer for Arabic.
fn tokens(text: &str) -> usize {
    let chars = text.chars().count();
    let arabic = text.chars().filter(|c| ('\u{0600}'..='\u{06FF}').contains(c)).count();
    (chars - arabic) / 3 + arabic / 2 + 4
}

/// The messages to send: the system prompt, then as much of the conversation as fits in
/// `ctx` tokens, keeping room for the answer. The oldest messages are left out first.
/// Only the current topic is sent (the messages after the last "new topic" divider). When
/// it is too long, the oldest messages are left out and `earlier`, a summary of the topic,
/// stands in for them.
pub fn build(system: &str, history: &[Message], ctx: usize, earlier: Option<&str>) -> Vec<Value> {
    let history = crate::project::current_topic(history);
    let room_for_answer = (ctx / 4).clamp(512, 4096);
    let earlier = earlier.map(str::trim).filter(|e| !e.is_empty());
    let note = earlier.map(|e| format!("\n\nEarlier in this conversation (summary): {e}")).unwrap_or_default();
    let mut budget = ctx.saturating_sub(room_for_answer + tokens(system) + tokens(&note));
    let mut kept: Vec<&Message> = Vec::new();
    for m in history.iter().rev() {
        let t = tokens(&m.text);
        if t > budget && !kept.is_empty() {
            break;
        }
        budget = budget.saturating_sub(t);
        kept.push(m);
    }
    kept.reverse();
    let dropped = kept.len() < history.len();
    let system = if dropped { format!("{system}{note}") } else { system.to_string() };
    let mut out = vec![json!({"role": "system", "content": system})];
    for m in kept {
        // A stopped answer is still useful context, as long as the model knows it was cut.
        let text = if m.stopped { format!("{}\n[answer stopped by the user]", m.text) } else { m.text.clone() };
        // The edits of earlier answers are not repeated here: the board summary shows the result,
        // and small models copy such notes into their own answers instead of calling tools.
        out.push(json!({"role": m.role, "content": text}));
    }
    out
}

/// Splits Qwen-style `<think>…</think>` reasoning from the answer, for engines that
/// leave it in the text.
pub fn split_think(text: &str) -> (String, String) {
    let t = text.trim_start();
    if let Some(rest) = t.strip_prefix("<think>") {
        return match rest.find("</think>") {
            Some(end) => (rest[..end].trim().to_string(), rest[end + 8..].trim_start().to_string()),
            None => (rest.trim().to_string(), String::new()),
        };
    }
    (String::new(), text.to_string())
}

pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

pub struct Answer {
    pub reasoning: String,
    pub text: String,
    pub stopped: bool,
    /// Tokens the engine read for this request, and wrote (0 when it didn't say).
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    /// Tools the model wants to call before it answers.
    pub tool_calls: Vec<ToolCall>,
}

/// Streams an answer from the engine. `update(reasoning, text)` is called as it grows.
pub async fn stream(
    port: u16,
    messages: &[Value],
    tools: Option<&Value>,
    thinking: bool,
    cancel: &AtomicBool,
    update: impl FnMut(&str, &str),
) -> Result<Answer, String> {
    stream_with(port, messages, tools, false, thinking, cancel, update).await
}

/// `force_tool`: the model must call a tool this time (it may not answer with words only).
pub async fn stream_with(
    port: u16,
    messages: &[Value],
    tools: Option<&Value>,
    force_tool: bool,
    thinking: bool,
    cancel: &AtomicBool,
    mut update: impl FnMut(&str, &str),
) -> Result<Answer, String> {
    let mut body = json!({
        "messages": messages,
        "stream": true,
        "temperature": if thinking { 0.6 } else { 0.7 },
        "top_p": if thinking { 0.95 } else { 0.8 },
        // A ceiling, so a model stuck repeating itself can't write forever.
        // Tool calls that draw a whole diagram are long, so turns that may call tools get more room.
        "max_tokens": if thinking { 4096 } else if tools.is_some() { 3072 } else { 1536 },
        // Qwen3 thinks before answering unless told not to; other models ignore this.
        "chat_template_kwargs": {"enable_thinking": thinking},
        // The token counts come in the last chunk.
        "stream_options": {"include_usage": true},
    });
    if let Some(t) = tools {
        body["tools"] = t.clone();
        if force_tool {
            body["tool_choice"] = json!("required");
        }
    }
    let client = reqwest::Client::new();
    let mut resp = client
        .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("The AI engine is not answering: {e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["error"]["message"].as_str().map(String::from))
            .unwrap_or(text);
        if msg.contains("exceeds the available context size") {
            return Err("This needs more of the model’s memory than it has. Raise Memory in Settings → AI model, \
                        or start a new topic."
                .into());
        }
        return Err(format!("The AI engine refused ({status}): {msg}"));
    }

    let mut buf: Vec<u8> = Vec::new();
    let mut reasoning = String::new();
    let mut content = String::new();
    let mut stopped = false;
    let mut calls: Vec<ToolCall> = Vec::new();
    let (mut prompt_tokens, mut completion_tokens) = (0u64, 0u64);
    'read: loop {
        if cancel.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        let chunk = match tokio::time::timeout(Duration::from_millis(250), resp.chunk()).await {
            Err(_) => continue, // nothing yet: check for Stop again
            Ok(Err(e)) => return Err(format!("The answer was cut off: {e}")),
            Ok(Ok(None)) => break,
            Ok(Ok(Some(c))) => c,
        };
        buf.extend_from_slice(&chunk);
        let mut changed = false;
        while let Some(nl) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=nl).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim().strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                break 'read;
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
            if let Some(e) = v["error"]["message"].as_str() {
                return Err(e.to_string());
            }
            if let Some(p) = v["usage"]["prompt_tokens"].as_u64() {
                prompt_tokens = p;
                completion_tokens = v["usage"]["completion_tokens"].as_u64().unwrap_or(completion_tokens);
            }
            let delta = &v["choices"][0]["delta"];
            if let Some(r) = delta["reasoning_content"].as_str() {
                reasoning.push_str(r);
                changed = true;
            }
            if let Some(c) = delta["content"].as_str() {
                content.push_str(c);
                changed = true;
            }
            // Tool calls arrive in pieces: a name first, then the arguments a few characters at a time.
            for tc in delta["tool_calls"].as_array().into_iter().flatten() {
                let index = tc["index"].as_u64().unwrap_or(calls.len() as u64) as usize;
                while calls.len() <= index {
                    calls.push(ToolCall { id: String::new(), name: String::new(), arguments: String::new() });
                }
                let call = &mut calls[index];
                if let Some(id) = tc["id"].as_str() {
                    call.id = id.to_string();
                }
                if let Some(n) = tc["function"]["name"].as_str() {
                    call.name.push_str(n);
                }
                if let Some(a) = tc["function"]["arguments"].as_str() {
                    call.arguments.push_str(a);
                }
            }
        }
        if changed {
            let (think, text) = split_think(&content);
            let all_reasoning = if think.is_empty() { reasoning.clone() } else { format!("{reasoning}{think}") };
            update(&all_reasoning, &text);
        }
    }
    let (think, text) = split_think(&content);
    Ok(Answer {
        reasoning: if think.is_empty() { reasoning } else { format!("{reasoning}{think}") },
        text: text.trim().to_string(),
        stopped,
        prompt_tokens,
        completion_tokens,
        tool_calls: calls.into_iter().filter(|c| !c.name.is_empty()).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: &str, text: &str) -> Message {
        Message { role: role.into(), text: text.into(), at: 0, model: None, stopped: false, edits: Vec::new(), sources: Vec::new(), usage: None }
    }

    #[test]
    fn prompt_has_board_and_instructions() {
        let p = system_prompt(&Context {
            project: "projectA",
            board_title: "Main",
            board_summary: "Shapes (1):\n  s1 \"Sign up\"\n",
            instructions: "Answer in Arabic.",
            today: "2026-12-15",
            language: "en",
            mentioned: &[],
            file_list: &[],
            passages: &[], web: &[], web_numbers: &[], memory: &[],
        });
        assert!(p.contains("\"projectA\""));
        assert!(p.contains("Answer in Arabic."));
        assert!(p.ends_with("s1 \"Sign up\""));
    }

    #[test]
    fn old_messages_are_dropped_to_fit() {
        let long = "word ".repeat(3000); // ~5000 tokens
        let history = vec![msg("user", &long), msg("assistant", "ok"), msg("user", "latest question")];
        let out = build("system", &history, 4096, None);
        assert_eq!(out.len(), 3, "system + the two newest");
        assert_eq!(out[2]["content"], "latest question");
        // The newest message is always sent, even if it is long.
        let out = build("system", &[msg("user", &long)], 2048, None);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn only_the_current_topic_is_sent() {
        let long = "word ".repeat(3000);
        let mut history = vec![msg("user", "old topic"), msg("assistant", "old answer")];
        history.push(crate::project::Message::topic("", 0));
        history.extend([msg("user", &long), msg("assistant", "ok"), msg("user", "latest")]);
        let out = build("system", &history, 4096, Some("They designed a sign-up flow."));
        assert_eq!(out.len(), 3);
        assert!(!out.iter().any(|m| m["content"] == "old topic"));
        // Messages of this topic were left out: the summary stands in for them.
        assert!(out[0]["content"].as_str().unwrap().ends_with("They designed a sign-up flow."));
        let out = build("system", &history[3..4], 8192, Some("x"));
        assert_eq!(out[0]["content"], "system", "nothing left out: no summary");
    }

    #[test]
    fn think_blocks_are_split() {
        assert_eq!(split_think("<think>hmm</think>\n\nAnswer"), ("hmm".into(), "Answer".into()));
        assert_eq!(split_think("<think>still thinking"), ("still thinking".into(), String::new()));
        assert_eq!(split_think("Plain"), (String::new(), "Plain".into()));
    }

    /// Runs the real engine with a model already on this Mac. Slow: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn real_engine_answers_about_the_board() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let tmp = std::env::temp_dir().join("patoboard-engine-test");
        let server = crate::engine::find(&tmp, &home).expect("a llama-server on this Mac");
        let found = crate::models::find_on_mac(&home);
        let model = found.iter().min_by_key(|f| f.size).expect("a model on this Mac");
        eprintln!("engine {:?} ({}), model {} {:?}", server.path, server.source, model.name, model.path);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut engine = crate::engine::Engine::default();
            let t = std::time::Instant::now();
            let port = engine.ensure(&server.path, &model.path, 4096, &tmp.join("engine.log")).await.unwrap();
            eprintln!("loaded in {:?}", t.elapsed());
            let summary = crate::summary::summarize(crate::board::STARTER_BOARD, &[]);
            let system = system_prompt(&Context {
                project: "projectA", board_title: "Main", board_summary: &summary, instructions: "", today: "2026-12-15", language: "en", mentioned: &[], file_list: &[], passages: &[], web: &[], web_numbers: &[], memory: &[],
            });
            let history = vec![msg("user", "List the steps on this board in order, one line each.")];
            let cancel = AtomicBool::new(false);
            let mut updates = 0;
            let t = std::time::Instant::now();
            let a = stream(port, &build(&system, &history, 4096, None), None, false, &cancel, |_, _| updates += 1).await.unwrap();
            eprintln!("answer in {:?}, {updates} updates:\n{}", t.elapsed(), a.text);
            assert!(updates > 3, "it streams");
            assert!(a.text.contains("Verify email"), "it read the board");

            // Arabic, and Stop.
            let history = vec![msg("user", "اشرح هذه اللوحة بالتفصيل في عشر فقرات")];
            let cancel = AtomicBool::new(false);
            let mut n = 0;
            let a = stream(port, &build(&system, &history, 4096, None), None, false, &cancel, |_, _| {
                n += 1;
                if n == 5 { cancel.store(true, Ordering::Relaxed); }
            }).await.unwrap();
            eprintln!("stopped: {} — {}", a.stopped, a.text);
            assert!(a.stopped);
            engine.stop();
        });
    }
}
