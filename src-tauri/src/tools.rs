//! The tools the AI edits the board with, and their checks.
//!
//! The model never writes board XML. It calls small tools (`add_shape`, `connect`…);
//! every call is checked here first: shapes it refers to must exist (by id, or by label,
//! since small models often use the label), values must be from the allowed lists. A bad
//! call goes back to the model as an error so it can try again; only good calls reach the
//! board, where the UI animates them with the AI cursor.

use serde_json::{json, Map, Value};

pub const KINDS: &[&str] = &[
    "rectangle", "rounded", "ellipse", "circle", "decision", "sticky", "text", "triangle", "hexagon", "cylinder", "cloud", "parallelogram",
    "document", "person",
    // Flowchart symbols, and shapes for architecture, plans and timelines.
    "subprocess", "manual_input", "delay", "data_store", "multi_document", "card", "folder", "cube", "callout", "step",
    "block_arrow", "trapezoid", "star",
];
pub const COLORS: &[&str] = &["yellow", "orange", "red", "pink", "purple", "blue", "green", "gray", "white"];
/// The kinds of arrow, by meaning.
pub const ARROWS: &[&str] = &["flow", "dashed", "dotted", "two-way", "line", "inherits", "contains", "one-to-one", "one-to-many", "many-to-many"];
pub const POSITIONS: &[&str] = &["right", "below", "left", "above"];

/// Tools that run in Rust (reading files) rather than on the board.
pub const FILE_TOOLS: &[&str] = &["search_files", "read_file"];

/// Whether a message asks to change the board. Board tools are only offered then: small
/// models otherwise "helpfully" edit the board when you only asked a question.
pub fn wants_change(text: &str) -> bool {
    const EN: &[&str] = &["add", "draw", "create", "make", "connect", "rename", "change", "update", "delete", "remove",
        "move", "colo", "put", "place", "turn", "convert", "fix", "insert", "sketch", "map", "build", "label", "edit", "replace",
        "arrange", "organi", "split", "merge", "expand", "sort", "group", "break", "design", "outline", "illustrat", "visuali", "diagram"];
    // Arabic verbs, normalized (no hamza forms, no diacritics), as word beginnings.
    // Words with a second, common meaning are left out (حول "about", غير "other", ضع/ضعيف).
    const AR: &[&str] = &["اضف", "ضيف", "زود", "ارسم", "انشي", "اعمل", "اوصل", "اربط", "بدل", "عدل", "احذف", "امسح", "شيل", "انقل",
        "حرك", "لون", "سمي", "اكتب", "حولها", "حوله", "اجعل", "صحح", "رتب", "نظم", "وسع", "افتح",
        // "قم بـ…" (do …) and the nouns of change after it: تحويل، إضافة، تعديل، تغيير، حذف، رسم
        "قم", "بتحويل", "تحويل", "باضافه", "بتعديل", "بتغيير", "بحذف", "برسم", "غير", "صمم", "خطط"];
    crate::index::words(text).iter().any(|w| {
        let w = w.trim_start_matches("و").trim_start_matches("ف");
        EN.iter().any(|k| w.starts_with(k)) || AR.iter().any(|k| w.starts_with(k))
    })
}

/// Whether a message is an open question (what / which / how / why…, ما / كيف / لماذا…):
/// it asks for an answer, not a change, even when it mentions "connect" or "add".
pub fn is_open_question(text: &str) -> bool {
    const EN: &[&str] = &["what", "what's", "whats", "which", "why", "how", "who", "whom", "whose", "when", "where"];
    const AR: &[&str] = &["ما", "ماذا", "مالذي", "لماذا", "ليش", "كيف", "من", "متي", "اين", "وين", "اي", "هل"];
    let raw_first = text.split_whitespace().next().unwrap_or("").to_lowercase();
    let first = crate::index::words(text).into_iter().next().unwrap_or_default();
    EN.contains(&first.as_str()) || EN.contains(&raw_first.trim_end_matches(['?', ',']))
        || AR.iter().any(|q| crate::index::normalize(&raw_first) == *q || first == *q)
}

/// Whether a message is a question (then the board tools are not offered at all).
pub fn is_question(text: &str) -> bool {
    let t = text.trim();
    if t.ends_with('?') || t.ends_with('؟') {
        return true;
    }
    const EN: &[&str] = &["what", "why", "how", "which", "who", "when", "where", "is", "are", "does", "do", "can", "could",
        "should", "explain", "summari", "describe", "tell", "list", "compare", "review", "check"];
    const AR: &[&str] = &["ما", "ماذا", "لماذا", "كيف", "هل", "من", "متي", "اين", "اي", "اشرح", "لخص", "صف", "قارن", "راجع"];
    let first = crate::index::words(t).into_iter().next().unwrap_or_default();
    let raw_first = t.split_whitespace().next().unwrap_or("").to_lowercase();
    EN.iter().any(|q| first.starts_with(q) && (q.len() > 3 || first == *q))
        || AR.iter().any(|q| crate::index::normalize(&raw_first) == *q || first == *q)
}

/// The tool list sent to the model (OpenAI function-calling format).
/// `search`: also offer searching all project files. `board`: offer the board tools.
pub fn definitions(search: bool, board: bool) -> Value {
    let mut list = if board { board_tools() } else { json!([]) };
    let arr = list.as_array_mut().expect("array");
    arr.push(json!({"type": "function", "function": {
        "name": "read_file",
        "description": "Read a file of the project (text, code, Markdown or PDF), in parts of about 6000 characters.",
        "parameters": {"type": "object", "properties": {
            "path": {"type": "string", "description": "The file's path in the project, or its name"},
            "part": {"type": "integer", "description": "Which part, from 1. Default 1"}
        }, "required": ["path"]}
    }}));
    if search {
        arr.push(json!({"type": "function", "function": {
            "name": "search_files",
            "description": "Search the text of all the project's files (PDF, Markdown, code, notes). Returns the best passages with their file paths.",
            "parameters": {"type": "object", "properties": {
                "query": {"type": "string", "description": "Words to look for, in the files' language"}
            }, "required": ["query"]}
        }}));
    }
    list
}

/// The code tools, offered when a request is about code or a code file is on the board.
pub fn code_tools() -> Value {
    json!([
        {"type": "function", "function": {
            "name": "write_code",
            "description": "Save a Python or JavaScript file in the project and put it on the board. Use it when the user asks for code, a script or an exact calculation. Print the results the user needs. To change a file you wrote, write it again with the same path.",
            "parameters": {"type": "object", "properties": {
                "path": {"type": "string", "description": "Where in the project, e.g. scripts/average.py (.py or .js)"},
                "code": {"type": "string", "description": "The whole file"},
                "near": {"type": "string", "description": "Id or label of a shape to put it next to"}
            }, "required": ["path", "code"]}
        }},
        {"type": "function", "function": {
            "name": "run_code",
            "description": "Run a code file of the project (one you wrote, or one already on the board) and get what it printed. The user approves every run first. Run again instead of rewriting when the file already does what is asked.",
            "parameters": {"type": "object", "properties": {
                "path": {"type": "string", "description": "The file, e.g. scripts/average.py"}
            }, "required": ["path"]}
        }}
    ])
}

pub fn board_tools() -> Value {
    let id = |d: &str| json!({"type": "string", "description": d});
    json!([
        {"type": "function", "function": {
            "name": "add_diagram",
            "description": "Draw a whole diagram in one call: shapes and the arrows between them, laid out automatically (a tree for family trees, org charts and mind maps; top-down or left-right for flows). Best for anything with more than 3 shapes or with branches.",
            "parameters": {"type": "object", "properties": {
                "nodes": {"type": "array", "description": "The shapes", "items": {"type": "object", "properties": {
                    "key": {"type": "string", "description": "A short name to refer to this shape in arrows, e.g. \"n1\""},
                    "label": {"type": "string"},
                    "kind": {"type": "string", "enum": KINDS},
                    "color": {"type": "string", "enum": COLORS}
                }, "required": ["key", "label"]}},
                "arrows": {"type": "array", "description": "Arrows between shapes, by key (or id/label of shapes already on the board)", "items": {"type": "object", "properties": {
                    "from": {"type": "string"}, "to": {"type": "string"}, "label": {"type": "string"},
                    "style": {"type": "string", "enum": ARROWS},
                    "color": {"type": "string", "enum": COLORS}
                }, "required": ["from", "to"]}},
                "layout": {"type": "string", "enum": ["tree", "down", "right"], "description": "Default: tree"},
                "near": id("Id or label of an existing shape to place the diagram next to")
            }, "required": ["nodes"]}
        }},
        {"type": "function", "function": {
            "name": "add_flowchart",
            "description": "Draw several steps at once, each connected to the next, e.g. a process from a document. Returns the new shapes' ids.",
            "parameters": {"type": "object", "properties": {
                "steps": {"type": "array", "items": {"type": "string"}, "description": "The steps' labels, in order (2 to 30)"},
                "direction": {"type": "string", "enum": ["right", "down"], "description": "Default: down"},
                "near": id("Id or label of an existing shape to start next to"),
                "source": {"type": "string", "description": "The project file the steps come from, to link the chart to it"}
            }, "required": ["steps"]}
        }},
        {"type": "function", "function": {
            "name": "add_shape",
            "description": "Add a new shape (a box with text) to the board. Returns the new shape's id.",
            "parameters": {"type": "object", "properties": {
                "label": {"type": "string", "description": "The text in the shape"},
                "kind": {"type": "string", "enum": KINDS, "description": "Default: rounded"},
                "near": id("Id or label of an existing shape to place it next to"),
                "position": {"type": "string", "enum": POSITIONS, "description": "Where, relative to `near`. Default: right"},
                "color": {"type": "string", "enum": COLORS}
            }, "required": ["label"]}
        }},
        {"type": "function", "function": {
            "name": "insert_step",
            "description": "Put a new step INTO an existing flow, right after a shape (\"add X after Y\", \"between Y and Z\"): the arrows that left that shape now go through the new step, and the later shapes move along to make room. Returns the new shape's id.",
            "parameters": {"type": "object", "properties": {
                "after": id("Id or label of the shape the new step comes after"),
                "label": {"type": "string", "description": "The new step's text"},
                "kind": {"type": "string", "enum": KINDS, "description": "Default: rounded"},
                "color": {"type": "string", "enum": COLORS}
            }, "required": ["after", "label"]}
        }},
        {"type": "function", "function": {
            "name": "connect",
            "description": "Draw an arrow from one shape to another.",
            "parameters": {"type": "object", "properties": {
                "from": id("Id or label of the shape the arrow starts at"),
                "to": id("Id or label of the shape the arrow points to"),
                "label": {"type": "string", "description": "Optional text on the arrow"},
                "style": {"type": "string", "enum": ARROWS, "description": "Default: flow"},
                "color": {"type": "string", "enum": COLORS}
            }, "required": ["from", "to"]}
        }},
        {"type": "function", "function": {
            "name": "style_shapes",
            "description": "Restyle shapes or arrows when asked for a look (\"make the database red\", \"use Georgia\", \"thicker dashed lines\", \"hand-drawn style\", \"dark boxes with white text\"). Only the values given change. Colours: a colour name or a hex colour like #0A2540.",
            "parameters": {"type": "object", "properties": {
                "ids": {"type": "array", "items": {"type": "string"}, "description": "Ids or labels of the shapes and arrows; or [\"all\"], [\"shapes\"] or [\"arrows\"] for the whole board"},
                "fill": {"type": "string", "description": "Fill colour, or none"},
                "line": {"type": "string", "description": "Line / border colour, or none"},
                "text": {"type": "string", "description": "Text colour"},
                "font": {"type": "string", "description": "Font name, e.g. Inter, Georgia, Helvetica"},
                "font_size": {"type": "number"},
                "bold": {"type": "boolean"},
                "corners": {"type": "string", "enum": ["sharp", "rounded"]},
                "line_width": {"type": "number"},
                "line_style": {"type": "string", "enum": ["solid", "dashed", "dotted"]},
                "shadow": {"type": "boolean"},
                "hand_drawn": {"type": "boolean"}
            }, "required": ["ids"]}
        }},
        {"type": "function", "function": {
            "name": "update_label",
            "description": "Change the text of a shape or an arrow.",
            "parameters": {"type": "object", "properties": {
                "id": id("Id or label of the shape or arrow"),
                "text": {"type": "string"}
            }, "required": ["id", "text"]}
        }},
        {"type": "function", "function": {
            "name": "set_kind",
            "description": "Change what kind of shape a shape is (e.g. make a box a circle, a decision diamond or a sticky note). Keeps its text and colour.",
            "parameters": {"type": "object", "properties": {
                "id": id("Id or label of the shape (a shape without text: its id from the board list, or its kind, e.g. \"the drawing\")"),
                "kind": {"type": "string", "enum": KINDS}
            }, "required": ["id", "kind"]}
        }},
        {"type": "function", "function": {
            "name": "set_color",
            "description": "Change the colour of a shape.",
            "parameters": {"type": "object", "properties": {
                "id": id("Id or label of the shape (a shape without text: its id from the board list, or its kind, e.g. \"the drawing\")"),
                "color": {"type": "string", "enum": COLORS}
            }, "required": ["id", "color"]}
        }},
        {"type": "function", "function": {
            "name": "move_shape",
            "description": "Move a shape next to another shape.",
            "parameters": {"type": "object", "properties": {
                "id": id("Id or label of the shape to move"),
                "near": id("Id or label of the shape to move it next to"),
                "position": {"type": "string", "enum": POSITIONS}
            }, "required": ["id", "near"]}
        }},
        {"type": "function", "function": {
            "name": "expand_into_board",
            "description": "Open a shape as its own new board (linked from the shape) to work it out in detail. The board switches to the new, empty board: draw on it with the other tools.",
            "parameters": {"type": "object", "properties": {
                "id": id("Id or label of the shape to expand"),
                "title": {"type": "string", "description": "The new board's name. Default: the shape's label"}
            }, "required": ["id"]}
        }},
        {"type": "function", "function": {
            "name": "delete",
            "description": "Delete a shape (with its arrows) or an arrow.",
            "parameters": {"type": "object", "properties": {
                "id": id("Id or label of the shape or arrow")
            }, "required": ["id"]}
        }}
    ])
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub label: String,
    pub edge: bool,
    pub source: String,
    pub target: String,
    /// "sticky note", "circle", "freehand drawing"… (see summary::kind_of); empty for arrows.
    pub kind: String,
    /// The project file this shape shows, if it is a file on the board.
    pub file: Option<String>,
}

/// What is on the board: the shapes and arrows the AI may refer to.
#[derive(Default, Debug)]
pub struct Board {
    pub items: Vec<Item>,
}

impl Board {
    pub fn from_xml(xml: &str) -> Self {
        let mut items = Vec::new();
        let Ok(doc) = roxmltree::Document::parse(xml) else { return Self { items } };
        for cell in doc.descendants().filter(|n| n.has_tag_name("mxCell")) {
            let wrapper = cell
                .parent_element()
                .filter(|p| p.has_tag_name("UserObject") || p.has_tag_name("object"));
            let id = wrapper.and_then(|w| w.attribute("id")).or(cell.attribute("id")).unwrap_or("");
            let raw = wrapper.and_then(|w| w.attribute("label")).or(cell.attribute("value")).unwrap_or("");
            let edge = cell.attribute("edge") == Some("1");
            if id.is_empty() || (!edge && cell.attribute("vertex") != Some("1")) {
                continue;
            }
            if cell.attribute("style").unwrap_or("").contains("edgeLabel") {
                continue;
            }
            let size = cell.children().find(|g| g.has_tag_name("mxGeometry")).and_then(|g| {
                let n = |a: &str| g.attribute(a)?.parse::<f64>().ok().map(|f| f.round() as i64);
                Some((n("width")?, n("height")?))
            });
            items.push(Item {
                id: id.into(),
                label: crate::summary::plain_text(raw),
                edge,
                source: cell.attribute("source").unwrap_or("").into(),
                target: cell.attribute("target").unwrap_or("").into(),
                kind: if edge { String::new() } else { crate::summary::kind_of(cell.attribute("style").unwrap_or(""), size) },
                file: wrapper.and_then(|w| w.attribute("patoboard-file")).map(String::from),
            });
        }
        Self { items }
    }

    /// The id of a shape whose label is exactly `label` (ignoring case and spaces).
    pub fn existing_shape(&self, label: &str) -> Option<String> {
        let l = label.trim();
        if l.chars().count() < 2 {
            return None;
        }
        self.items.iter().find(|i| !i.edge && i.label.trim().eq_ignore_ascii_case(l)).map(|i| i.id.clone())
    }

    /// Finds a shape or arrow by id, else by its label (exact, then unique partial match).
    pub fn resolve(&self, reference: &str, allow_edges: bool) -> Result<&Item, String> {
        let r = reference.trim();
        let pool = || self.items.iter().filter(|i| allow_edges || !i.edge);
        if let Some(i) = pool().find(|i| i.id == r) {
            return Ok(i);
        }
        let low = r.to_lowercase();
        let exact: Vec<_> = pool().filter(|i| !i.label.is_empty() && i.label.to_lowercase() == low).collect();
        if exact.len() == 1 {
            return Ok(exact[0]);
        }
        if exact.len() > 1 {
            return Err(format!("Several shapes are labelled \"{r}\"; use the id ({}).", ids(&exact)));
        }
        let partial: Vec<_> = pool().filter(|i| !low.is_empty() && i.label.to_lowercase().contains(&low)).collect();
        match partial.len() {
            1 => return Ok(partial[0]),
            0 => {}
            _ => return Err(format!("\"{r}\" matches several shapes; use the id ({}).", ids(&partial))),
        }
        // "the drawing", "the database", "the circle": a shape by its kind, when only one is that kind.
        let what = low.trim_start_matches("the ").trim_start_matches("a ").trim();
        if what.len() >= 3 {
            let by_kind: Vec<_> = pool().filter(|i| !i.edge && i.kind.contains(what)).collect();
            match by_kind.len() {
                1 => return Ok(by_kind[0]),
                0 => {}
                _ => return Err(format!("There are several {what} shapes; use the id ({}).", ids(&by_kind))),
            }
        }
        // Small models misspell, drop accents or quotes, or swap word order: the shape whose
        // words (normalized, also Arabic letter forms) overlap most, if it is clearly the one.
        let want: std::collections::HashSet<String> = crate::index::words(r).into_iter().collect();
        if !want.is_empty() {
            let mut scored: Vec<(f32, &Item)> = pool()
                .filter(|i| !i.label.is_empty())
                .map(|i| {
                    let have: std::collections::HashSet<String> = crate::index::words(&i.label).into_iter().collect();
                    let common = want.intersection(&have).count() as f32;
                    (common / want.union(&have).count().max(1) as f32, i)
                })
                .filter(|(score, _)| *score >= 0.5)
                .collect();
            scored.sort_by(|a, b| b.0.total_cmp(&a.0));
            if let Some((best, item)) = scored.first() {
                if scored.get(1).is_none_or(|(next, _)| next < best) {
                    return Ok(item);
                }
            }
        }
        Err(format!("There is no shape \"{r}\" on the board."))
    }

    /// Remembers a shape the AI just made, so later calls can refer to it.
    pub fn add(&mut self, item: Item) {
        self.items.retain(|i| i.id != item.id);
        self.items.push(item);
    }

    pub fn remove(&mut self, id: &str) {
        self.items.retain(|i| i.id != id && i.source != id && i.target != id);
    }

    pub fn rename(&mut self, id: &str, label: &str) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            i.label = label.into();
        }
    }

    /// A short listing for the model: shapes, then arrows.
    pub fn describe(&self) -> String {
        if self.items.is_empty() {
            return "(empty)\n".into();
        }
        let mut out = String::new();
        for i in self.items.iter().filter(|i| !i.edge).take(200) {
            out.push_str(&format!("  {} \"{}\"\n", i.id, i.label));
        }
        for i in self.items.iter().filter(|i| i.edge).take(200) {
            out.push_str(&format!("  {} → {}{}\n", i.source, i.target, if i.label.is_empty() { String::new() } else { format!(" \"{}\"", i.label) }));
        }
        out
    }

    fn name(&self, id: &str) -> String {
        match self.items.iter().find(|i| i.id == id) {
            Some(i) if !i.label.is_empty() => format!("“{}”", i.label),
            // A shape without text is named by its kind: "the freehand drawing".
            Some(i) if !i.kind.is_empty() => format!("the {}", i.kind.split(" (").next().unwrap_or(&i.kind)),
            _ => "a shape".into(),
        }
    }
}

/// The shape kind for a diagram shape, by what its label says it is. Small models pick kinds
/// almost at random (a wallet as a document, the browser as a person), so the label decides
/// for the kinds that mean something specific; the model's own choice is kept only for checks,
/// a mind map's centre and notes. Everything else is a plain step.
/// "approach counter" → "Approach counter": labels on a board start with a capital letter.
pub fn capitalized(label: &str) -> String {
    let mut c = label.chars();
    match c.next() {
        Some(f) if f.is_lowercase() => f.to_uppercase().chain(c).collect(),
        _ => label.to_string(),
    }
}

/// "Mobile app (rectangle)" → ("Mobile app", Some("rectangle")): models sometimes write the
/// kind into the label.
pub fn split_kind(label: &str) -> (String, Option<String>) {
    let t = label.trim();
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let (Some(i), true) = (t.rfind(open), t.ends_with(close)) {
            let inner = t[i + 1..t.len() - 1].trim().to_lowercase().replace([' ', '-'], "_");
            let inner = inner.trim_end_matches("_shape").to_string();
            if KINDS.contains(&inner.as_str()) && i > 0 {
                return (t[..i].trim().to_string(), Some(inner));
            }
        }
    }
    (t.to_string(), None)
}

/// An arrow's style read from its label, when the model gave none: "has many" is one-to-many,
/// "is a" inherits, "publishes events" is dashed…
pub fn style_from_label(label: &str) -> Option<&'static str> {
    let l = format!(" {} ", label.to_lowercase().replace(['-', '_'], " "));
    let any = |w: &[&str]| w.iter().any(|x| l.contains(x));
    if any(&["many to many", " n:m ", " m:n ", " *:* ", " n:n "]) {
        Some("many-to-many")
    } else if any(&["one to many", "has many", " 1:n ", " 1:* ", " 1..* ", " 1 n ", "many ", " 0..* "]) {
        Some("one-to-many")
    } else if any(&["one to one", " 1:1 ", "has one "]) {
        Some("one-to-one")
    } else if any(&[" is a ", " is an ", "inherits", "extends", "kind of", "type of", "subclass"]) {
        Some("inherits")
    } else if any(&[" has a ", " has an ", "contains", "composed of", "part of", "consists of", " has "]) {
        Some("contains")
    } else if any(&["publish", "subscribe", " event", "async", "notif"]) {
        Some("dashed")
    } else {
        None
    }
}

pub fn kind_for(label: &str, asked: Option<&str>) -> &'static str {
    let l = label.trim().to_lowercase();
    let words: Vec<&str> = l.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |w: &[&str]| w.iter().any(|x| words.contains(x));
    let has_ar = |w: &[&str]| w.iter().any(|x| l.contains(x));
    if has(&["start", "begin", "end", "finish", "stop", "complete", "done"]) && words.len() <= 3 || has_ar(&["البداية", "بداية", "ابدأ", "النهاية", "نهاية", "انتهاء"]) {
        return "ellipse";
    }
    if has(&["database", "db"]) || has_ar(&["قاعدة بيانات", "قاعدة البيانات"]) {
        return "cylinder";
    }
    // Queues, caches and file stores: stored data, not a database.
    if has(&["queue", "cache", "bucket", "kafka", "redis", "rabbitmq", "sqs", "storage", "datastore"]) || l.contains("data store") || has_ar(&["طابور", "تخزين"]) {
        return if asked == Some("cylinder") { "cylinder" } else { "data_store" };
    }
    // A cloud is something outside; the app's own gateway or service is a box.
    if asked == Some("cloud") && has(&["gateway", "service", "server", "app", "api", "backend", "frontend"]) {
        return "rectangle";
    }
    // A person shape is for a person or role ("Customer", "Store manager"), not a step that
    // mentions one ("Customer walks in"): at most two words, and no verb after the role.
    let roles = ["user", "users", "customer", "customers", "client", "admin", "person", "employee", "manager", "visitor", "barista", "staff"];
    // Words that can stand before a role ("store manager", "new customer"); a verb can't.
    let qualifiers = ["store", "shop", "sales", "project", "product", "account", "office", "end", "new", "regular", "guest",
        "support", "team", "delivery", "hr", "it", "system", "site", "front", "desk", "head"];
    let role_last = words.last().is_some_and(|w| roles.contains(w));
    let qualified = words.len() == 1 || (words.len() == 2 && qualifiers.contains(&words[0]));
    if role_last && qualified
        || has_ar(&["المستخدم", "مستخدم", "العميل", "عميل", "الزبون", "موظف", "المريض", "مريض", "الطبيب", "طبيب", "الممرض", "الطالب", "المعلم", "المدير"]) && l.split_whitespace().count() <= 2 {
        return "person";
    }
    let papers = ["document", "documents", "report", "reports", "invoice", "invoices", "receipt", "receipts", "contract", "contracts",
        "form", "forms", "slip", "slips", "letter", "letters"];
    if has(&papers) && words.len() <= 6 || has_ar(&["تقرير", "مستند", "فاتورة", "عقد"]) {
        // Several papers ("invoice and packing slips", "reports") are a stack of documents.
        let several = words.iter().filter(|w| papers.contains(w)).count() > 1 || words.iter().any(|w| papers.contains(w) && w.ends_with('s'));
        return if several || asked == Some("multi_document") { "multi_document" } else { "document" };
    }
    if has(&["internet", "cloud"]) && words.len() <= 3 || has_ar(&["الإنترنت", "السحابة"]) {
        return "cloud";
    }
    if l.ends_with('?') || l.ends_with('؟') {
        return "decision";
    }
    // The model's own choice counts, except the kinds small models put on anything (a person
    // for "Browser", a document for "Generate wallet"): those need the label to agree, above.
    match asked {
        Some(k) if !["person", "document", "multi_document"].contains(&k) => KINDS.iter().find(|x| **x == k).copied().unwrap_or("rounded"),
        _ => "rounded",
    }
}

/// A label used for three or more shapes ("Yes"/"No" and the like are fine): a sign the
/// model filled the diagram with copies instead of real steps.
fn repeated_label(labels: &[String]) -> Option<String> {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for l in labels {
        let k = l.trim().to_lowercase();
        if k.chars().count() > 3 && !["yes", "no", "نعم", "لا"].contains(&k.as_str()) {
            *counts.entry(k).or_default() += 1;
        }
    }
    counts.into_iter().find(|(_, n)| *n >= 3).map(|(k, _)| k)
}

/// A person figure says "this one is a human" next to systems (a user, a browser, a server).
/// Without systems (an org chart, a team, a customer's steps) every role is a box, and a
/// diagram mostly of roles is an org chart (no start and end ovals). Returns that.
fn people_as_boxes(nodes: &mut [Value]) -> bool {
    const ROLES: &[&str] = &["owner", "manager", "barista", "cashier", "ceo", "cto", "cfo", "director", "lead", "head", "engineer",
        "designer", "developer", "staff", "chef", "cook", "waiter", "waitress", "employee", "assistant", "president", "founder",
        "team", "supervisor", "intern", "accountant", "admin", "customer", "user", "client", "مدير", "موظف", "مالك", "رئيس", "فريق"];
    const SYSTEMS: &[&str] = &["browser", "server", "app", "website", "site", "system", "api", "service", "network", "phone",
        "computer", "email", "database", "internet", "cloud", "خادم", "تطبيق", "موقع", "نظام"];
    let words = |n: &Value| -> Vec<String> {
        n["label"].as_str().unwrap_or("").to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
    };
    let roles = nodes.iter().filter(|n| words(n).iter().any(|w| ROLES.contains(&w.as_str()))).count();
    let systems = nodes.iter().any(|n| {
        matches!(n["kind"].as_str(), Some("cylinder" | "cloud" | "document")) || words(n).iter().any(|w| SYSTEMS.contains(&w.as_str()))
    });
    if !systems {
        for n in nodes.iter_mut().filter(|n| n["kind"] == "person") {
            n["kind"] = json!("rounded");
        }
    }
    !systems && roles >= 2 && roles * 2 >= nodes.len()
}

/// In a process drawn on an empty board, the first step (no arrow in) and the last steps (no
/// arrow out) are ovals, as in standard flowcharts. Not for mind maps and trees: their centre
/// has many branches, and their leaves are ideas, not ends.
fn mark_start_and_end(nodes: &mut [Value], arrows: &[Value], fresh: bool) {
    if !fresh || nodes.len() < 3 || arrows.is_empty() {
        return;
    }
    // Only a process has a start and an end: not a timeline, an architecture, a database
    // design or a class diagram (special shapes or arrow styles say it is one of those).
    let special = ["step", "card", "cube", "data_store", "cylinder", "cloud", "block_arrow"];
    if nodes.iter().any(|n| n["kind"].as_str().is_some_and(|k| special.contains(&k)))
        || arrows.iter().any(|a| a["style"].as_str().is_some_and(|s| s != "flow")) {
        return;
    }
    let key = |v: &Value| v["key"].as_str().map(String::from);
    let outs = |k: &str| arrows.iter().filter(|a| key(&a["from"]).as_deref() == Some(k)).count();
    let ins = |k: &str| arrows.iter().filter(|a| key(&a["to"]).as_deref() == Some(k)).count();
    let keys: Vec<String> = nodes.iter().filter_map(|n| n["key"].as_str().map(String::from)).collect();
    // A process: no shape branches into more than two (a decision's yes / no).
    if keys.iter().any(|k| outs(k) > 2) {
        return;
    }
    for n in nodes.iter_mut() {
        let Some(k) = n["key"].as_str().map(String::from) else { continue };
        let plain = matches!(n["kind"].as_str(), Some("rounded" | "rectangle") | None);
        if plain && (ins(&k) == 0 || outs(&k) == 0) {
            n["kind"] = json!("ellipse");
        }
    }
}

/// Where to put new shapes: next to `near` when it names a shape on the board. Small models
/// fill the optional `near` with "none", "top", "start" or a shape that isn't there: that
/// means free space, not an error (an error made them retry and narrate instead of drawing).
fn optional_near(board: &Board, args: &Map<String, Value>) -> Option<String> {
    let n = text(args, "near")?;
    board.resolve(&n, false).ok().map(|i| i.id.clone())
}

fn ids(items: &[&Item]) -> String {
    items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>().join(", ")
}

fn text(args: &Map<String, Value>, key: &str) -> Option<String> {
    args.get(key).and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn pick(args: &Map<String, Value>, key: &str, allowed: &[&str], default: Option<&str>) -> Result<Option<String>, String> {
    match text(args, key) {
        None => Ok(default.map(String::from)),
        Some(v) => {
            let v = v.to_lowercase();
            if allowed.contains(&v.as_str()) {
                Ok(Some(v))
            } else {
                Err(format!("\"{key}\" must be one of: {}.", allowed.join(", ")))
            }
        }
    }
}

/// A colour: a name from COLORS, "none" when allowed, or a hex colour.
fn colour(args: &Map<String, Value>, key: &str, none_ok: bool) -> Result<Option<String>, String> {
    let Some(v) = text(args, key) else { return Ok(None) };
    let v = v.trim().to_lowercase();
    let hex = v.starts_with('#') && matches!(v.len(), 4 | 7) && v[1..].chars().all(|c| c.is_ascii_hexdigit());
    if COLORS.contains(&v.as_str()) || hex || (none_ok && v == "none") {
        Ok(Some(if hex { v.to_uppercase() } else { v }))
    } else {
        Err(format!("\"{key}\" must be a colour name ({}), or a hex colour like #0A2540.", COLORS.join(", ")))
    }
}

/// A number within limits, if given.
fn number(args: &Map<String, Value>, key: &str, min: f64, max: f64) -> Result<Option<f64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let n = v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().trim_end_matches("px").trim().parse().ok()));
            match n {
                Some(n) if (min..=max).contains(&n) => Ok(Some(n)),
                _ => Err(format!("\"{key}\" must be a number from {min} to {max}.")),
            }
        }
    }
}

/// A font name: letters, digits, spaces and dashes only.
fn font(args: &Map<String, Value>) -> Result<Option<String>, String> {
    match text(args, "font") {
        None => Ok(None),
        Some(f) => {
            let f = f.split(',').next().unwrap_or("").trim().trim_matches(|c| c == '"' || c == '\'').to_string();
            if f.is_empty() || f.len() > 40 || !f.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-') {
                Err("\"font\" must be a font name, e.g. Inter or Georgia.".into())
            } else {
                Ok(Some(f))
            }
        }
    }
}

/// A checked call, ready for the board: `{op, …, ids resolved}` plus a readable `step`.
pub fn check(name: &str, arguments: &str, board: &Board, files: &[crate::index::Listed]) -> Result<Value, String> {
    let args: Map<String, Value> = if arguments.trim().is_empty() {
        Map::new()
    } else {
        serde_json::from_str(arguments).map_err(|_| "The arguments are not valid JSON.".to_string())?
    };
    let need = |key: &str| text(&args, key).ok_or_else(|| format!("\"{key}\" is required."));
    let mut out = match name {
        "write_code" => {
            let path = crate::code::check_path(&need("path")?)?;
            let code = crate::code::unescaped(args.get("code").and_then(Value::as_str).unwrap_or(""));
            crate::code::check_code(&code)?;
            json!({"op": "write_code", "path": path, "code": code, "near": optional_near(board, &args), "step": format!("Write {path}")})
        }
        "run_code" => {
            let path = crate::code::check_path(&need("path")?)?;
            json!({"op": "run_code", "path": path, "step": format!("Run {path}")})
        }
        "add_shape" => {
            let label = need("label")?;
            if board.existing_shape(&label).is_some() {
                return Err(format!("\"{label}\" is already on the board: refer to it by its label instead of adding it again."));
            }
            if label.chars().count() > 300 {
                return Err("The label is too long (300 characters at most).".into());
            }
            let near = optional_near(board, &args);
            let step = match &near {
                Some(n) => format!("Add “{label}” {} {}", pick(&args, "position", POSITIONS, Some("right"))?.map(|p| match p.as_str() {
                    "below" => "below",
                    "above" => "above",
                    "left" => "left of",
                    _ => "right of",
                }).unwrap_or("next to"), board.name(n)),
                None => format!("Add “{label}”"),
            };
            json!({
                "op": "add_shape", "label": label,
                "kind": pick(&args, "kind", KINDS, Some("rounded"))?,
                "near": near,
                "position": pick(&args, "position", POSITIONS, Some("right"))?,
                "color": colour(&args, "color", false)?,
                "step": step,
            })
        }
        "connect" => {
            let from = board.resolve(&need("from")?, false)?.id.clone();
            let to = board.resolve(&need("to")?, false)?.id.clone();
            if from == to {
                return Err("An arrow needs two different shapes.".into());
            }
            if board.items.iter().any(|i| i.edge && i.source == from && i.target == to) {
                return Err(format!("{} and {} are already connected; don't add the same arrow again.", board.name(&from), board.name(&to)));
            }
            json!({"op": "connect", "from": from, "to": to, "label": text(&args, "label"),
                   "style": pick(&args, "style", ARROWS, None)?, "color": colour(&args, "color", false)?,
                   "step": format!("Connect {} → {}", board.name(&from), board.name(&to))})
        }
        "update_label" => {
            let item = board.resolve(&need("id")?, true)?;
            let t = text(&args, "text").unwrap_or_default();
            if t.trim() == item.label.trim() {
                return Err(format!("{} already has that label: nothing to change.", board.name(&item.id)));
            }
            json!({"op": "update_label", "id": item.id, "text": t,
                   "step": format!("Rename {} to “{t}”", board.name(&item.id))})
        }
        "insert_step" => {
            let after = board.resolve(&need("after")?, false)?.id.clone();
            let label = need("label")?;
            if label.chars().count() > 300 {
                return Err("The label is too long (300 characters at most).".into());
            }
            if board.existing_shape(&label).is_some() {
                return Err(format!("\"{label}\" is already on the board."));
            }
            json!({"op": "insert_step", "after": after, "label": label,
                   "kind": pick(&args, "kind", KINDS, Some("rounded"))?, "color": colour(&args, "color", false)?,
                   "step": format!("Insert “{label}” after {}", board.name(&after))})
        }
        "set_kind" => {
            let item = board.resolve(&need("id")?, false)?;
            let kind = pick(&args, "kind", KINDS, None)?.ok_or("\"kind\" is required.")?;
            let shown = match kind.as_str() {
                "rounded" => "rounded box",
                "rectangle" => "box",
                "sticky" => "sticky note",
                "decision" => "decision diamond",
                "text" => "text",
                other => other,
            };
            json!({"op": "set_kind", "id": item.id, "kind": kind,
                   "step": format!("Make {} a {shown}", board.name(&item.id))})
        }
        "style_shapes" => {
            let refs: Vec<String> = match args.get("ids") {
                Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
                Some(Value::String(s)) => vec![s.clone()],
                _ => return Err("\"ids\" must list the shapes or arrows, or be [\"all\"].".into()),
            };
            if refs.is_empty() {
                return Err("\"ids\" is empty.".into());
            }
            let scope = refs.iter().find_map(|r| match r.trim().to_lowercase().as_str() {
                "all" | "everything" | "board" => Some("all"),
                "shapes" => Some("shapes"),
                "arrows" | "lines" => Some("arrows"),
                _ => None,
            });
            let mut ids = Vec::new();
            if scope.is_none() {
                for r in &refs {
                    let item = board.resolve(r, true)?;
                    if !ids.contains(&item.id) {
                        ids.push(item.id.clone());
                    }
                }
            }
            let line_style = pick(&args, "line_style", &["solid", "dashed", "dotted"], None)?;
            let corners = pick(&args, "corners", &["sharp", "rounded"], None)?;
            let style = json!({
                "fill": colour(&args, "fill", true)?, "line": colour(&args, "line", true)?, "text": colour(&args, "text", false)?,
                "font": font(&args)?, "font_size": number(&args, "font_size", 6.0, 96.0)?, "bold": args.get("bold").and_then(Value::as_bool),
                "corners": corners, "line_width": number(&args, "line_width", 0.0, 12.0)?, "line_style": line_style,
                "shadow": args.get("shadow").and_then(Value::as_bool), "hand_drawn": args.get("hand_drawn").and_then(Value::as_bool),
            });
            if style.as_object().is_some_and(|o| o.values().all(Value::is_null)) {
                return Err("Say what to change: fill, line, text, font, font_size, bold, corners, line_width, line_style, shadow or hand_drawn.".into());
            }
            let what = match scope {
                Some("all") => "the whole board".to_string(),
                Some(s) => format!("all {s}"),
                None => ids.iter().map(|i| board.name(i)).collect::<Vec<_>>().join(", "),
            };
            json!({"op": "style_shapes", "ids": ids, "scope": scope, "style": style, "step": format!("Restyle {what}")})
        }
        "set_color" => {
            let item = board.resolve(&need("id")?, false)?;
            let color = colour(&args, "color", false)?.ok_or("\"color\" is required.")?;
            json!({"op": "set_color", "id": item.id, "color": color,
                   "step": format!("Colour {} {color}", board.name(&item.id))})
        }
        "move_shape" => {
            let item = board.resolve(&need("id")?, false)?.id.clone();
            let near = board.resolve(&need("near")?, false)?.id.clone();
            if item == near {
                return Err("A shape can't be moved next to itself.".into());
            }
            let position = pick(&args, "position", POSITIONS, Some("below"))?;
            json!({"op": "move_shape", "id": item, "near": near, "position": position,
                   "step": format!("Move {} {} {}", board.name(&item), position.as_deref().unwrap_or("below"), board.name(&near))})
        }
        "add_diagram" => {
            let nodes = args.get("nodes").and_then(|v| v.as_array()).ok_or("\"nodes\" must be a list of shapes.")?;
            if nodes.is_empty() || nodes.len() > 80 {
                return Err("A diagram needs 1 to 80 shapes.".into());
            }
            let mut keys: Vec<String> = Vec::new();
            let mut out_nodes = Vec::new();
            let mut reused: Vec<(String, String)> = Vec::new();
            for (i, n) in nodes.iter().enumerate() {
                let (mut label, in_label) = split_kind(n["label"].as_str().or(n.as_str()).unwrap_or(""));
                // "Decision: Password wrong?" → a decision labelled "Password wrong?".
                let mut asked_kind = n["kind"].as_str().map(|k| k.to_lowercase()).or(in_label);
                for p in ["decision:", "check:", "قرار:"] {
                    if label.to_lowercase().starts_with(p) {
                        label = label[p.len()..].trim().to_string();
                        asked_kind = Some("decision".into());
                    }
                }
                if label.is_empty() {
                    return Err(format!("Shape {} has no label.", i + 1));
                }
                let label = capitalized(&label);
                if label.chars().count() > 200 {
                    return Err("A label is too long (200 characters at most).".into());
                }
                let key = n["key"].as_str().map(str::trim).filter(|k| !k.is_empty()).map(String::from).unwrap_or_else(|| label.clone());
                if keys.contains(&key) {
                    return Err(format!("Two shapes use the key \"{key}\"; keys must differ."));
                }
                let asked = asked_kind.filter(|k| KINDS.contains(&k.as_str()));
                let kind = kind_for(&label, asked.as_deref()).to_string();
                let color = n.as_object().and_then(|o| colour(o, "color", false).ok().flatten());
                keys.push(key.clone());
                // A shape already on the board with this label is reused, not drawn again:
                // small models often redraw the whole diagram to add one part.
                let existing = board.items.iter().find(|i| !i.edge && !i.label.is_empty() && i.label.trim().eq_ignore_ascii_case(&label));
                match existing {
                    Some(i) => reused.push((key.clone(), i.id.clone())),
                    None => out_nodes.push(json!({"key": key, "label": label, "kind": kind, "color": color})),
                }
            }
            let new_labels: Vec<String> = out_nodes.iter().map(|n| n["label"].as_str().unwrap_or("").to_string()).collect();
            if let Some(yn) = new_labels.iter().find(|l| ["yes", "no", "نعم", "لا", "true", "false"].contains(&l.trim().to_lowercase().as_str())) {
                return Err(format!("\"{yn}\" is not a shape: put \"yes\" / \"no\" on the arrows out of the decision (the arrow's label) and draw only real steps."));
            }
            if let Some(rep) = repeated_label(&new_labels) {
                return Err(format!("\"{rep}\" is used for several shapes: give every shape its own short label."));
            }
            // An arrow end is a new shape's key (or its label), or a shape already on the board.
            let end = |r: &str| -> Result<Value, String> {
                let r = r.trim();
                if let Some((_, id)) = reused.iter().find(|(k, _)| k == r) {
                    return Ok(json!({"id": id}));
                }
                if let Some(k) = keys.iter().find(|k| k.as_str() == r) {
                    return Ok(json!({"key": k}));
                }
                if let Some(n) = out_nodes.iter().find(|n| n["label"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(r))) {
                    return Ok(json!({"key": n["key"]}));
                }
                board.resolve(r, false).map(|i| json!({"id": i.id}))
            };
            let mut arrows = Vec::new();
            for a in args.get("arrows").and_then(|v| v.as_array()).into_iter().flatten() {
                let (Some(f), Some(t)) = (a["from"].as_str(), a["to"].as_str()) else {
                    return Err("Every arrow needs \"from\" and \"to\".".into());
                };
                let (f, t) = (end(f)?, end(t)?);
                if f == t {
                    continue;
                }
                // An arrow between two shapes already on the board that are already connected is skipped.
                if let (Some(fi), Some(ti)) = (f["id"].as_str(), t["id"].as_str()) {
                    if board.items.iter().any(|i| i.edge && i.source == fi && i.target == ti) {
                        continue;
                    }
                }
                // An arrow labelled with the name of a shape it joins says nothing: no label.
                let mut label = a["label"].as_str().unwrap_or("").trim().to_string();
                let names = [a["from"].as_str().unwrap_or(""), a["to"].as_str().unwrap_or("")];
                let named = |k: &str| out_nodes.iter().find(|n| n["key"].as_str() == Some(k)).and_then(|n| n["label"].as_str()).unwrap_or(k).to_string();
                // Also a label that only repeats a word of a shape it joins ("Approaches" on the arrow
                // into "Approaches counter").
                let low = label.to_lowercase();
                let repeats = |k: &str| {
                    let n = named(k).to_lowercase();
                    n.trim() == low || k.trim().eq_ignore_ascii_case(&label)
                        || (!low.is_empty() && !low.contains(' ') && n.split_whitespace().any(|w| w.trim_matches(|c: char| !c.is_alphanumeric()) == low))
                };
                // A decision's branches keep their option ("Card" into "Pay by card").
                let from_decision = out_nodes.iter().any(|n| n["key"].as_str() == Some(names[0]) && n["kind"] == "decision");
                if !from_decision && names.iter().any(|k| !k.is_empty() && repeats(k)) {
                    label.clear();
                }
                let style = a["style"].as_str().map(|v| v.to_lowercase()).filter(|v| ARROWS.contains(&v.as_str()) && v != "flow")
                    .or_else(|| style_from_label(&label).map(String::from));
                let color = a.as_object().and_then(|o| colour(o, "color", false).ok().flatten());
                let arrow = json!({"from": f, "to": t, "label": label, "style": style, "color": color});
                if !arrows.iter().any(|x: &Value| x["from"] == arrow["from"] && x["to"] == arrow["to"]) {
                    arrows.push(arrow);
                }
            }
            if out_nodes.is_empty() && arrows.is_empty() {
                return Err("All of these shapes and arrows are already on the board. Add only what is new, connected to the shapes there.".into());
            }
            // A database design: its tables are cards, not database cylinders; and a link table
            // the model made up from the others' names ("Member Book Loan") and joined to
            // nothing is left out.
            if arrows.iter().any(|a| a["style"].as_str().is_some_and(|s| s.starts_with("one-to") || s == "many-to-many")) {
                for n in out_nodes.iter_mut() {
                    if n["kind"] == "cylinder" {
                        n["kind"] = json!("card");
                    }
                }
                let joined = |k: &str| arrows.iter().any(|a| a["from"]["key"].as_str() == Some(k) || a["to"]["key"].as_str() == Some(k));
                let stem = |w: &str| w.to_lowercase().trim_end_matches('s').to_string();
                let names: Vec<(String, Vec<String>)> = out_nodes.iter()
                    .map(|n| (n["key"].as_str().unwrap_or("").to_string(), n["label"].as_str().unwrap_or("").split_whitespace().map(stem).collect()))
                    .collect();
                out_nodes.retain(|n| {
                    let key = n["key"].as_str().unwrap_or("");
                    if joined(key) {
                        return true;
                    }
                    let words: Vec<String> = n["label"].as_str().unwrap_or("").split_whitespace().map(stem).collect();
                    let from_others = words.iter().filter(|w| names.iter().any(|(k, ws)| k != key && ws.contains(w))).count();
                    from_others < 2
                });
            }
            // An org chart is not a process: no start and end ovals.
            let org_chart = people_as_boxes(&mut out_nodes);
            mark_start_and_end(&mut out_nodes, &arrows, board.items.is_empty() && !org_chart);
            let near = optional_near(board, &args);
            let layout = pick(&args, "layout", &["tree", "down", "right"], Some("tree"))?;
            json!({"op": "add_diagram", "nodes": out_nodes, "arrows": arrows, "layout": layout, "near": near,
                   "step": format!("Draw a diagram of {} shapes and {} arrows", out_nodes.len(), arrows.len())})
        }
        "add_flowchart" => {
            let steps: Vec<String> = args
                .get("steps")
                .and_then(|v| v.as_array())
                .ok_or("\"steps\" must be a list of labels.")?
                .iter()
                .filter_map(|v| v.as_str().or_else(|| v["label"].as_str()))
                .map(|s| capitalized(s.trim()))
                .filter(|s| !s.is_empty())
                .collect();
            if !(2..=30).contains(&steps.len()) {
                return Err("A flowchart needs 2 to 30 steps.".into());
            }
            if steps.iter().any(|s| s.chars().count() > 200) {
                return Err("A step's label is too long (200 characters at most).".into());
            }
            let mut near = optional_near(board, &args);
            // Steps already on the board are not drawn again: leading ones are where the new
            // steps continue from; one later in the list is a mistake to point out.
            let mut steps = steps;
            while let Some(first) = steps.first() {
                match board.existing_shape(first) {
                    Some(id) if steps.len() > 1 => {
                        near = Some(id);
                        steps.remove(0);
                    }
                    _ => break,
                }
            }
            if let Some(rep) = repeated_label(&steps) {
                return Err(format!("\"{rep}\" is used for several steps: give every step its own short label saying what happens."));
            }
            if let Some(dup) = steps.iter().find(|s| board.existing_shape(s).is_some()) {
                return Err(format!("\"{dup}\" is already on the board: don't draw it again. Draw only the NEW steps, in order, \
                    with near set to the shape they come after."));
            }
            if steps.len() < 2 {
                return Err("Only one new step: use add_shape with near, then connect.".into());
            }
            // Like `near`: "none" or a file that isn't there means no source, not an error.
            let source = text(&args, "source").and_then(|f| crate::index::find_file(files, &f).ok().map(|l| l.rel.clone()));
            let direction = pick(&args, "direction", &["right", "down"], Some("down"))?;
            let step = match &source {
                Some(f) => format!("Draw {} steps from {f}", steps.len()),
                None => format!("Draw {} connected steps", steps.len()),
            };
            json!({"op": "add_flowchart", "steps": steps, "direction": direction, "near": near, "source": source, "step": step})
        }
        "expand_into_board" => {
            let item = board.resolve(&need("id")?, false)?;
            let title = text(&args, "title").unwrap_or_else(|| item.label.clone());
            let title = if title.is_empty() { "New board".to_string() } else { title.chars().take(80).collect() };
            json!({"op": "expand_into_board", "id": item.id, "title": title,
                   "step": format!("Open {} as its own board", board.name(&item.id))})
        }
        "delete" => {
            let item = board.resolve(&need("id")?, true)?;
            let what = if item.edge { "the arrow".to_string() } else { board.name(&item.id) };
            json!({"op": "delete", "id": item.id, "step": format!("Delete {what}")})
        }
        other => return Err(format!("There is no tool \"{other}\".")),
    };
    // Nulls are left out, so the UI only sees what was set.
    if let Some(o) = out.as_object_mut() {
        o.retain(|_, v| !v.is_null());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Board {
        Board::from_xml(crate::board::STARTER_BOARD)
    }

    #[test]
    fn reads_shapes_and_arrows() {
        let b = board();
        assert_eq!(b.items.iter().filter(|i| !i.edge).count(), 3);
        assert_eq!(b.items.iter().filter(|i| i.edge).count(), 2);
    }

    #[test]
    fn refers_by_id_or_label() {
        let b = board();
        assert_eq!(b.resolve("s2", false).unwrap().id, "s2");
        assert_eq!(b.resolve("verify EMAIL", false).unwrap().id, "s2");
        assert_eq!(b.resolve("first project", false).unwrap().id, "s3");
        assert!(b.resolve("Pay", false).is_err());
        assert!(b.resolve("e1", false).is_err(), "arrows only when allowed");
        assert_eq!(b.resolve("e1", true).unwrap().id, "e1");
    }

    #[test]
    fn checks_calls() {
        let mut b = board();
        let c = check("add_shape", r#"{"label":"Resend link","near":"Verify email","position":"below"}"#, &b, &[]).unwrap();
        assert_eq!(c["op"], "add_shape");
        assert_eq!(c["near"], "s2");
        assert_eq!(c["kind"], "rounded");
        assert_eq!(c["step"], "Add “Resend link” below “Verify email”");
        assert!(c.get("color").is_none());

        b.add(Item { id: "n1".into(), label: "Resend link".into(), edge: false, source: String::new(), target: String::new(), kind: String::new(), file: None });
        let c = check("connect", r#"{"from":"s2","to":"Resend link"}"#, &b, &[]).unwrap();
        assert_eq!((c["from"].as_str(), c["to"].as_str()), (Some("s2"), Some("n1")));
        assert_eq!(c["step"], "Connect “Verify email” → “Resend link”");

        assert!(check("add_shape", r#"{"label":"x","kind":"spiral"}"#, &b, &[]).unwrap_err().contains("kind"));
        assert!(check("connect", r#"{"from":"s1","to":"s1"}"#, &b, &[]).is_err());
        assert!(check("connect", r#"{"from":"s1"}"#, &b, &[]).unwrap_err().contains("\"to\""));
        assert!(check("delete", r#"{"id":"Nope"}"#, &b, &[]).unwrap_err().contains("no shape"));
        assert!(check("draw_xml", "{}", &b, &[]).is_err());
        assert!(check("add_shape", "{not json", &b, &[]).is_err());
        assert_eq!(check("set_color", r#"{"id":"s1","color":"Green"}"#, &b, &[]).unwrap()["color"], "green");
        let ins = check("insert_step", r#"{"after":"Verify email","label":"Check spam folder"}"#, &b, &[]).unwrap();
        assert_eq!((ins["after"].as_str(), ins["step"].as_str()), (Some("s2"), Some("Insert “Check spam folder” after “Verify email”")));
        let k = check("set_kind", r#"{"id":"s1","kind":"Circle"}"#, &b, &[]).unwrap();
        assert_eq!((k["op"].as_str(), k["kind"].as_str()), (Some("set_kind"), Some("circle")));
        assert!(check("set_kind", r#"{"id":"s1","kind":"blob"}"#, &b, &[]).unwrap_err().contains("kind"));
        assert_eq!(check("delete", r#"{"id":"e1"}"#, &b, &[]).unwrap()["step"], "Delete the arrow");

        b.remove("s2");
        assert!(b.resolve("e1", true).is_err(), "its arrows go with it");
    }
}

#[cfg(test)]
mod flow_tests {
    use super::*;

    #[test]
    fn checks_flowcharts() {
        let b = Board::from_xml(crate::board::STARTER_BOARD);
        let files = vec![crate::index::Listed { rel: "docs/spec.pdf".into(), name: "spec.pdf".into(), kind: "pdf", size: 1 }];
        let c = check("add_flowchart", r#"{"steps":["Open link","Check expiry","Show error"],"source":"spec.pdf","near":"Verify email"}"#, &b, &files).unwrap();
        assert_eq!(c["steps"].as_array().unwrap().len(), 3);
        assert_eq!(c["source"], "docs/spec.pdf");
        assert_eq!(c["direction"], "down");
        assert_eq!(c["near"], "s2");
        assert_eq!(c["step"], "Draw 3 steps from docs/spec.pdf");
        assert!(check("add_flowchart", r#"{"steps":["only one"]}"#, &b, &files).is_err());
        // Steps already on the board: the first is where the chart continues; later ones are refused.
        let c = check("add_flowchart", r#"{"steps":["Verify email","Resend link","Done"]}"#, &b, &files).unwrap();
        assert_eq!((c["near"].as_str(), c["steps"].as_array().unwrap().len()), (Some("s2"), 2));
        assert!(check("add_flowchart", r#"{"steps":["Deliver","Verify email"]}"#, &b, &files).unwrap_err().contains("already on the board"));
        assert!(check("add_shape", r#"{"label":"verify email"}"#, &b, &[]).unwrap_err().contains("already on the board"));
        assert!(check("add_flowchart", r#"{"steps":["التحضير","التحضير","التحضير","التحضير"]}"#, &b, &files).unwrap_err().contains("several"));
        // A made-up "near" places the chart in free space instead of failing.
        for near in ["none", "top of the board", "Nowhere"] {
            let c = check("add_flowchart", &format!(r#"{{"steps":["a","b"],"near":"{near}"}}"#), &b, &files).unwrap();
            assert!(c["near"].is_null(), "{near}");
        }
        assert!(check("add_flowchart", r#"{"steps":["a","b"],"source":"none"}"#, &b, &files).unwrap()["source"].is_null());
        assert_eq!(definitions(false, true).as_array().unwrap().len(), 13);
        assert_eq!(definitions(true, true).as_array().unwrap().len(), 14);
        let d = check("add_diagram", r#"{"nodes":[{"key":"g","label":"Grandparents"},{"key":"p","label":"Parents"},{"key":"u","label":"Uncle"},{"key":"c","label":"Child"}],
            "arrows":[{"from":"g","to":"p"},{"from":"g","to":"Uncle"},{"from":"p","to":"c"},{"from":"p","to":"c"},{"from":"Sign up","to":"g"}]}"#, &b, &files).unwrap();
        assert_eq!(d["nodes"].as_array().unwrap().len(), 4);
        assert_eq!(d["arrows"].as_array().unwrap().len(), 4, "the repeated arrow is dropped");
        assert_eq!(d["arrows"][1]["to"]["key"], "u", "a label works as a key");
        assert_eq!(d["arrows"][3]["from"]["id"], "s1", "an existing shape by label");
        assert!(check("add_diagram", r#"{"nodes":[{"key":"a","label":"A"},{"key":"a","label":"B"}]}"#, &b, &files).is_err());
        // Redrawing what is there reuses it: only the new shape and its arrow are drawn.
        let r = check("add_diagram", r#"{"nodes":[{"key":"a","label":"Sign up"},{"key":"b","label":"Verify email"},{"key":"c","label":"Resend link"}],
            "arrows":[{"from":"a","to":"b"},{"from":"b","to":"c"}]}"#, &b, &files).unwrap();
        assert_eq!(r["nodes"].as_array().unwrap().len(), 1);
        assert_eq!(r["arrows"].as_array().unwrap().len(), 1, "s1 → s2 exists already");
        assert_eq!(r["arrows"][0]["from"]["id"], "s2");
        assert!(check("add_diagram", r#"{"nodes":[{"key":"a","label":"Sign up"},{"key":"b","label":"Verify email"}],"arrows":[{"from":"a","to":"b"}]}"#, &b, &files)
            .unwrap_err().contains("already on the board"));
        assert!(check("connect", r#"{"from":"s1","to":"s2"}"#, &b, &files).unwrap_err().contains("already connected"));
        let e = check("expand_into_board", r#"{"id":"Verify email"}"#, &b, &files).unwrap();
        assert_eq!((e["id"].as_str(), e["title"].as_str()), (Some("s2"), Some("Verify email")));
        assert_eq!(definitions(true, false).as_array().unwrap().len(), 2);
    }

    #[test]
    fn tells_questions_from_change_requests() {
        assert!(wants_change("Add a step after Verify email"));
        assert!(wants_change("turn @spec.pdf into a flowchart"));
        assert!(wants_change("please connect them"));
        assert!(wants_change("أضف خطوة بعد التحقق من البريد"));
        assert!(wants_change("وارسم مخططا للعملية"));
        assert!(!wants_change("How much does the Pro plan cost?"));
        assert!(!wants_change("What is missing in this flow?"));
        assert!(!wants_change("Summarize this board"));
        assert!(!wants_change("لخص هذه اللوحة"));
        assert!(!wants_change("ما رأيك حول التصميم؟"));
        assert!(!wants_change("When does the verification link expire?"));
        assert!(wants_change("قم بتحويل شجرة العائلة هذه الى شجرة العائلة المالكة في السعودية"));
        assert!(is_question("What is missing in this flow"));
        assert!(is_question("لخص هذه اللوحة"));
        assert!(is_question("هل هذا صحيح"));
        assert!(!is_question("قم بتحويل شجرة العائلة"));
        assert!(!is_question("the Saudi royal family instead"));
        let mut b = Board::default();
        b.add(Item { id: "a".into(), label: "Verify e-mail address".into(), edge: false, source: String::new(), target: String::new(), kind: String::new(), file: None });
        b.add(Item { id: "c".into(), label: "إعادة إرسال الرابط".into(), edge: false, source: String::new(), target: String::new(), kind: String::new(), file: None });
        assert_eq!(b.resolve("verify email address", false).unwrap().id, "a");
        assert_eq!(b.resolve("اعادة ارسال الرابط", false).unwrap().id, "c");
        assert!(b.resolve("Payment", false).is_err());
        assert!(is_open_question("What do you see in the part of the board I selected? Which arrows connect them?"));
        assert!(is_open_question("كيف أربط هذه الخطوات؟"));
        assert!(!is_open_question("Connect sign up to verify email"));
        assert!(!is_open_question("Can you add a step?"));
        assert!(!wants_change("ما الذي ينقص هذه العملية؟"));
    }
}

#[cfg(test)]
mod kind_tests {
    use super::*;

    #[test]
    fn an_org_chart_is_all_boxes_but_a_user_among_things_stays_a_person() {
        let b = Board::default();
        let org = check("add_diagram", r#"{"nodes":[{"key":"o","label":"Owner"},{"key":"m","label":"Store manager"},{"key":"b1","label":"Barista 1"},{"key":"c","label":"Cashier"}],
            "arrows":[{"from":"o","to":"m"},{"from":"m","to":"b1"},{"from":"m","to":"c"}]}"#, &b, &[]).unwrap();
        assert!(org["nodes"].as_array().unwrap().iter().all(|n| n["kind"] == "rounded"), "no figures, no ovals: {org}");
        let web = check("add_diagram", r#"{"nodes":[{"key":"u","label":"User"},{"key":"b","label":"Browser"},{"key":"s","label":"Web server"},{"key":"d","label":"Database"}],
            "arrows":[{"from":"u","to":"b"},{"from":"b","to":"s"},{"from":"s","to":"d"}]}"#, &b, &[]).unwrap();
        assert!(web["nodes"].as_array().unwrap().iter().any(|n| n["kind"] == "person"), "{web}");
    }

    #[test]
    fn arrows_dont_repeat_the_names_of_their_shapes() {
        let b = Board::default();
        let d = check("add_diagram", r#"{"nodes":[{"key":"c","label":"افتتاح المقهى"},{"key":"m","label":"القائمة"},{"key":"s","label":"التسويق"}],
            "arrows":[{"from":"c","to":"m","label":"القائمة"},{"from":"c","to":"s","label":"partly"}]}"#, &b, &[]).unwrap();
        let labels: Vec<&str> = d["arrows"].as_array().unwrap().iter().map(|a| a["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["", "partly"]);
        let d = check("add_diagram", r#"{"nodes":[{"key":"a","label":"Walks in"},{"key":"b","label":"Approaches counter"},{"key":"c","label":"Pay?"},{"key":"d","label":"Pay by card"}],
            "arrows":[{"from":"a","to":"b","label":"Approaches"},{"from":"b","to":"c"},{"from":"c","to":"d","label":"Card"}]}"#, &b, &[]).unwrap();
        let labels: Vec<&str> = d["arrows"].as_array().unwrap().iter().map(|a| a["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["", "", "Card"]);
        assert_eq!(kind_for("Customer walks in", None), "rounded");
        assert_eq!(kind_for("Customer", None), "person");
        assert_eq!(kind_for("Store manager", None), "person");
        assert_eq!(kind_for("Greet customer", None), "rounded");
    }

    #[test]
    fn a_process_starts_and_ends_with_ovals_but_a_mind_map_does_not() {
        let mut flow = vec![json!({"key": "a", "kind": "rounded"}), json!({"key": "b", "kind": "rounded"}), json!({"key": "c", "kind": "decision"}), json!({"key": "d", "kind": "rounded"})];
        let arrows = vec![json!({"from": {"key": "a"}, "to": {"key": "b"}}), json!({"from": {"key": "b"}, "to": {"key": "c"}}), json!({"from": {"key": "c"}, "to": {"key": "d"}}), json!({"from": {"key": "c"}, "to": {"key": "b"}})];
        mark_start_and_end(&mut flow, &arrows, true);
        let kinds: Vec<&str> = flow.iter().map(|n| n["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["ellipse", "rounded", "decision", "ellipse"]);
        let mut map = vec![json!({"key": "m", "kind": "circle"}), json!({"key": "x", "kind": "rounded"}), json!({"key": "y", "kind": "rounded"}), json!({"key": "z", "kind": "rounded"})];
        let spokes = vec![json!({"from": {"key": "m"}, "to": {"key": "x"}}), json!({"from": {"key": "m"}, "to": {"key": "y"}}), json!({"from": {"key": "m"}, "to": {"key": "z"}})];
        mark_start_and_end(&mut map, &spokes, true);
        assert!(map.iter().skip(1).all(|n| n["kind"] == "rounded"));
    }

    #[test]
    fn new_shapes_arrows_and_styles() {
        let b = Board::from_xml(r#"<mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
            <mxCell id="s1" value="API" style="rounded=1;" vertex="1" parent="1"/>
            <mxCell id="s2" value="Orders DB" style="shape=cylinder3;" vertex="1" parent="1"/></root></mxGraphModel>"#);
        // The model's specific kinds are kept; person and document still need the label to agree.
        assert_eq!(kind_for("Payment service", Some("cube")), "cube");
        assert_eq!(kind_for("Wait 2 days", Some("delay")), "delay");
        assert_eq!(kind_for("Generate wallet", Some("document")), "rounded");
        // Arrow styles and colours, hex included.
        let c = check("connect", r##"{"from":"API","to":"Orders DB","style":"dashed","color":"#0a2540"}"##, &b, &[]).unwrap();
        assert_eq!((c["style"].as_str(), c["color"].as_str()), (Some("dashed"), Some("#0A2540")));
        assert!(check("connect", r#"{"from":"API","to":"Orders DB","style":"wiggly"}"#, &b, &[]).is_err());
        let d = check("add_diagram", r#"{"nodes":[{"key":"a","label":"Users table"},{"key":"b","label":"Orders table"}],
            "arrows":[{"from":"a","to":"b","style":"one-to-many"}]}"#, &b, &[]).unwrap();
        assert_eq!(d["arrows"][0]["style"], "one-to-many");
        // Restyling: by ids or the whole board, values checked.
        let s = check("style_shapes", r##"{"ids":["all"],"font":"Inter","line_width":2,"fill":"blue"}"##, &b, &[]).unwrap();
        assert_eq!((s["scope"].as_str(), s["style"]["font"].as_str(), s["style"]["fill"].as_str()), (Some("all"), Some("Inter"), Some("blue")));
        let s = check("style_shapes", r#"{"ids":["Orders DB"],"line_style":"dotted"}"#, &b, &[]).unwrap();
        assert_eq!(s["ids"][0], "s2");
        assert!(check("style_shapes", r#"{"ids":["all"]}"#, &b, &[]).is_err());
        assert!(check("style_shapes", r#"{"ids":["all"],"fill":"blurple"}"#, &b, &[]).is_err());
        assert!(check("style_shapes", r#"{"ids":["all"],"font":"<script>"}"#, &b, &[]).is_err());
    }

    #[test]
    fn repairs_small_model_habits() {
        assert_eq!(split_kind("Mobile App (parallelogram)"), ("Mobile App".to_string(), Some("parallelogram".to_string())));
        assert_eq!(split_kind("Wait [delay]"), ("Wait".to_string(), Some("delay".to_string())));
        assert_eq!(split_kind("Revenue (2027)"), ("Revenue (2027)".to_string(), None));
        assert_eq!(style_from_label("has many"), Some("one-to-many"));
        assert_eq!(style_from_label("1:N"), Some("one-to-many"));
        assert_eq!(style_from_label("many-to-many"), Some("many-to-many"));
        assert_eq!(style_from_label("is a"), Some("inherits"));
        assert_eq!(style_from_label("publishes events"), Some("dashed"));
        assert_eq!(style_from_label("sends order"), None);
        assert_eq!(kind_for("Message Queue", Some("cloud")), "data_store");
        assert_eq!(kind_for("API Gateway", Some("cloud")), "rectangle");
        assert_eq!(kind_for("Stripe", Some("cloud")), "cloud");
        assert_eq!(kind_for("Print invoice and packing slips", Some("rounded")), "multi_document");
        assert_eq!(kind_for("Send invoice", None), "document");
        assert_eq!(kind_for("المريض", Some("rounded")), "person");
        let b = Board::default();
        let d = check("add_diagram", r#"{"nodes":[{"key":"m","label":"Members","kind":"cylinder"},{"key":"l","label":"Loans (cylinder)"}],
            "arrows":[{"from":"m","to":"l","label":"has many"}]}"#, &b, &[]).unwrap();
        assert_eq!(d["nodes"][1]["label"], "Loans");
        assert_eq!((d["nodes"][0]["kind"].as_str(), d["nodes"][1]["kind"].as_str()), (Some("card"), Some("card")));
        assert_eq!(d["arrows"][0]["style"], "one-to-many");
        // A made-up link table joined to nothing is left out; a real lone table stays.
        let d = check("add_diagram", r#"{"nodes":[{"key":"m","label":"Members"},{"key":"l","label":"Loans"},{"key":"x","label":"Member Book Loan"},{"key":"f","label":"Fines"}],
            "arrows":[{"from":"m","to":"l","style":"one-to-many"}]}"#, &b, &[]).unwrap();
        let labels: Vec<&str> = d["nodes"].as_array().unwrap().iter().map(|n| n["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["Members", "Loans", "Fines"]);
    }

    #[test]
    fn picks_kinds_by_meaning() {
        assert_eq!(kind_for("Start", Some("document")), "ellipse");
        assert_eq!(kind_for("End", None), "ellipse");
        assert_eq!(kind_for("Orders database", Some("person")), "cylinder");
        assert_eq!(kind_for("User", Some("rounded")), "person");
        assert_eq!(kind_for("Browser", Some("person")), "rounded");
        assert_eq!(kind_for("Generate wallet", Some("document")), "rounded");
        assert_eq!(kind_for("Password correct?", None), "decision");
        assert_eq!(kind_for("Check password", Some("decision")), "decision");
        assert_eq!(kind_for("Planning a wedding", Some("circle")), "circle");
        assert_eq!(kind_for("قاعدة البيانات", None), "cylinder");
        assert_eq!(kind_for("البداية", Some("rounded")), "ellipse");
        assert_eq!(kind_for("Send the invoice to the customer by email", None), "rounded");
    }

    #[test]
    fn finds_a_shape_by_its_kind_when_it_is_the_only_one() {
        let xml = r#"<mxfile><diagram><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
          <mxCell id="a" value="Ship" style="ellipse;" vertex="1" parent="1"><mxGeometry width="80" height="80" as="geometry"/></mxCell>
          <mxCell id="b" value="" style="shape=stencil(abc);" vertex="1" parent="1"><mxGeometry width="100" height="40" as="geometry"/></mxCell>
          <mxCell id="c" value="Users" style="shape=cylinder3;" vertex="1" parent="1"><mxGeometry width="60" height="80" as="geometry"/></mxCell>
          <mxCell id="d" value="Other" style="shape=cylinder3;" vertex="1" parent="1"><mxGeometry width="60" height="80" as="geometry"/></mxCell>
        </root></mxGraphModel></diagram></mxfile>"#;
        let b = Board::from_xml(xml);
        assert_eq!(b.resolve("the drawing", false).unwrap().id, "b");
        assert_eq!(b.resolve("circle", false).unwrap().id, "a");
        assert!(b.resolve("the database", false).unwrap_err().contains("several"));
        assert_eq!(b.resolve("Ship", false).unwrap().id, "a");
    }
}

