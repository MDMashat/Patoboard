//! The agent loop: the model answers, or asks for board tools; checked calls are applied
//! on the board, their results go back to the model, and it continues until it answers.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::{chat, index, tools};

/// The project's files, for the file tools.
pub struct Files {
    pub root: std::path::PathBuf,
    pub listed: Vec<index::Listed>,
    /// Offer `search_files` (the "all project files" scope).
    pub search: bool,
    /// The model's memory in tokens: long tool work is condensed to stay inside it.
    pub ctx: usize,
    /// Code files may be written and run (Settings → Code files).
    pub code: bool,
}

/// For the last message: (offer the board tools, it clearly asks for a change).
/// Tools are offered unless it is a question; the AI is pushed to act only when a change
/// was clearly asked for.
pub fn board_tools_for(messages: &[Value]) -> (bool, bool) {
    let q = messages.iter().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str()).unwrap_or("");
    // "What … connect …?" asks about the board; it is not a change request.
    let strict = tools::wants_change(q) && !tools::is_open_question(q);
    (strict || !tools::is_question(q), strict)
}

/// Small models follow a rule best when it is next to the question: the last message gets a
/// short reminder not to invent facts (the user doesn't see it; it is not saved).
/// A short search query for the facts a request needs, in the request's language.
/// Looks the question up on Wikipedia: English (the richest) and, for an Arabic question,
/// Arabic too. The model writes the queries and picks the pages that fit from the top titles
/// (Wikipedia's own ranking is rough). `shown(query)` reports what is being searched.
///
/// Health and research questions are also looked up in PubMed and OpenAlex (journal articles,
/// see `scholar`). `removed` are sources you deleted from the board: never used again there.
/// `shown(site, query)` reports what is being searched.
pub async fn web_look_up(
    port: u16,
    question: &str,
    removed: &[String],
    use_sources: crate::websearch::Sources,
    cancel: &AtomicBool,
    mut shown: impl FnMut(&str, &str),
) -> Vec<crate::websearch::Hit> {
    // English Wikipedia (the largest), and the one in the question's own language.
    let own = crate::websearch::language_of(question);
    let fit = crate::scholar::fits(question);
    let mut hits: Vec<crate::websearch::Hit> = Vec::new();
    let mut english = None;
    // With journal articles coming, Wikipedia gives the background in one page.
    let wiki_n = if fit.research { 1 } else { 2 };
    let mut langs = vec![("en", wiki_n)];
    if own != "en" {
        langs.push((own, 1));
    }
    let mut own_query = None;
    for (lang, n) in langs {
        if cancel.load(Ordering::Relaxed) {
            continue;
        }
        let Some(q) = subject_query(port, question, lang, cancel).await else { continue };
        if lang == own {
            own_query = Some(q.clone());
        }
        if lang == "en" {
            english = Some(q.clone());
        }
        // Wikipedia off: the subject's name is still needed for Wikidata.
        if !use_sources.wikipedia {
            continue;
        }
        shown("Wikipedia", &q);
        // Wikipedia's search returns loosely related pages too ("Human microbiome" for a diabetes
        // question): a title must share a word with the query or the question.
        let titles: Vec<String> = crate::websearch::titles(&q, lang)
            .await
            .into_iter()
            .filter(|t| !removed.iter().any(|r| r.ends_with(&format!("/{}", t.replace(' ', "_")))))
            .filter(|t| shares_words(t, &format!("{q} {question}"), 1))
            .collect();
        if titles.is_empty() {
            continue;
        }
        let chosen = choose_titles(port, question, &titles, n, cancel).await;
        hits.extend(crate::websearch::pages(&chosen, lang).await);
    }
    // Wikidata: the subject's facts (dates, places, people, numbers…), named in the question's language.
    if use_sources.wikidata && !cancel.load(Ordering::Relaxed) {
        if let Some(q) = english.clone().or(own_query) {
            shown("Wikidata", &q);
            if let Some(h) = crate::wikidata::facts(&q, own).await {
                let label = h.cite.title.clone();
                if !removed.contains(&h.url) && !hits.iter().any(|x| x.url == h.url) && shares_words(&label, &format!("{q} {question}"), 1) {
                    hits.push(h);
                }
            }
        }
    }
    // Journal articles: searched in English (the language of nearly all of them), by topic
    // ("caffeine sleep quality") rather than by a subject's name.
    if fit.research && (use_sources.pubmed || use_sources.openalex) && !cancel.load(Ordering::Relaxed) {
        if let Some(q) = search_query(port, question, "en", cancel).await.or(english) {
            let mut found = Vec::new();
            if fit.medical && use_sources.pubmed {
                shown("PubMed", &q);
                found.extend(crate::scholar::pubmed(&q, 6).await);
            }
            if use_sources.openalex && !cancel.load(Ordering::Relaxed) {
                shown("OpenAlex", &q);
                found.extend(crate::scholar::openalex(&q, 6).await);
            }
            found.retain(|h| !removed.contains(&h.url) && !hits.iter().any(|x| x.url == h.url));
            // An article's title must be about the query: all of a short query's main words,
            // two thirds of a longer one's.
            let n = key_words(&q).len();
            let need = if n <= 2 { n.max(1) } else { (n * 2).div_ceil(3) };
            found.retain(|h| shares_words(&h.title, &q, need));
            if !found.is_empty() {
                let titles: Vec<String> = found.iter().map(|h| format!("{} ({})", h.title, h.cite.year)).collect();
                let chosen = choose_titles(port, question, &titles, 2, cancel).await;
                for c in chosen {
                    if let Some(i) = titles.iter().position(|t| *t == c) {
                        hits.push(found[i].clone());
                    }
                }
            }
        }
    }
    hits
}

/// The `n` titles most likely to answer the question (falls back to Wikipedia's order).
async fn choose_titles(port: u16, question: &str, titles: &[String], n: usize, cancel: &AtomicBool) -> Vec<String> {
    let list: String = titles.iter().enumerate().map(|(i, t)| format!("{}. {t}\n", i + 1)).collect();
    let ask = vec![
        json!({"role": "system", "content": "You pick sources. Reply with their numbers only."}),
        json!({"role": "user", "content": format!(
            "Question: \"{}\"\n\nSources:\n{list}\nWhich {n} of these most likely contain the answer? Reply with their numbers only, best first, like: 3, 5",
            crate::index::cut(question, 400))}),
    ];
    let mut out: Vec<String> = Vec::new();
    if let Ok(a) = chat::stream(port, &ask, None, false, cancel, |_, _| {}).await {
        for num in a.text.split(|c: char| !c.is_ascii_digit()).filter_map(|d| d.parse::<usize>().ok()) {
            if let Some(t) = titles.get(num.wrapping_sub(1)) {
                if !out.contains(t) {
                    out.push(t.clone());
                }
            }
            if out.len() == n {
                break;
            }
        }
    }
    if out.is_empty() {
        out = titles.iter().take(n).cloned().collect();
    }
    out
}

/// The name of what a question is about ("Eiffel Tower"), as a Wikipedia article title in
/// `lang`: Wikipedia and Wikidata find things by name, and "eiffel tower construction height"
/// finds other towers.
pub async fn subject_query(port: u16, question: &str, lang: &str, cancel: &AtomicBool) -> Option<String> {
    let ask = vec![
        json!({"role": "system", "content": "You name the subject of a request. Reply with the name only."}),
        json!({"role": "user", "content": format!(
            "Request: \"{}\"\n\nWhat is the main person, place, thing, event or idea it is about? Reply with its name only, \
             as the title of its Wikipedia article in {} (1 to 5 words), without what is asked about it.",
            crate::index::cut(question, 500), crate::websearch::language_name(lang))}),
    ];
    let a = chat::stream(port, &ask, None, false, cancel, |_, _| {}).await.ok()?;
    let q = a.text.lines().map(str::trim).find(|l| !l.is_empty())?.trim_matches(['"', '“', '”', '«', '»', '\'', '.']).trim().to_string();
    let q = without_drawing_words(&q);
    (!q.is_empty() && q.chars().count() <= 80).then_some(q)
}

/// A search query in the language of the Wikipedia it is for (`lang`: "en", "ar", "fr"…).
pub async fn search_query(port: u16, question: &str, lang: &str, cancel: &AtomicBool) -> Option<String> {
    let ask = vec![
        json!({"role": "system", "content": "You write search queries for Wikipedia. Reply with the query only."}),
        json!({"role": "user", "content": format!(
            "Request: \"{}\"\n\nWrite a Wikipedia search query of 2 to 6 words (the names of the people, places or things it is about) \
             to find the facts it needs, in {}.",
            crate::index::cut(question, 500), crate::websearch::language_name(lang))}),
    ];
    let a = chat::stream(port, &ask, None, false, cancel, |_, _| {}).await.ok()?;
    let q = a.text.lines().map(str::trim).find(|l| !l.is_empty())?.trim_matches(['"', '“', '”', '«', '»', '\'', '.']).trim().to_string();
    let q = without_drawing_words(&q);
    (!q.is_empty() && q.chars().count() <= 100).then_some(q)
}

fn remind_about_facts(messages: &mut [Value], factual: bool) {
    // With web results in the prompt, the AI uses them (with citations) instead of placeholders.
    let has_web = messages.first().and_then(|m| m["content"].as_str()).is_some_and(|s| s.contains(chat::WEB_MARK));
    let Some(last) = messages.iter_mut().rev().find(|m| m["role"] == "user") else { return };
    let Some(text) = last["content"].as_str().map(String::from) else { return };
    let arabic = text.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
    let note = if factual && has_web && arabic {
        "(مهم: استخدم الحقائق الموجودة في نتائج الويب أعلاه واذكر مصدرها هكذا [1]. ما لا تغطيه النتائج لا تخترعه: استخدم عناصر مؤقتة مثل \"الاسم؟\" واسألني.)"
    } else if factual && has_web {
        "(Important: use the facts in the web results above and cite them like [1]. Don't invent what they don't cover: use placeholders like \"Name?\" and ask me.)"
    } else if factual && arabic {
        "(مهم: هذا الطلب يعتمد على حقائق حقيقية قد لا تعرفها بدقة. لا تكتب أسماء أو تواريخ أو علاقات من ذاكرتك. ارسم الهيكل فقط بعناصر مؤقتة مثل \"الاسم؟\"، ثم اطلب مني الأسماء والتفاصيل الصحيحة بسؤال قصير.)"
    } else if factual {
        "(Important: this request depends on real-world facts you may not know exactly. Do not write names, dates or relations from memory. Draw only the structure with placeholders like \"Name?\", then ask me for the correct names and details in one short question.)"
    } else if has_web && arabic {
        "(أجب من نتائج الويب أعلاه واذكر مصدرها هكذا [1]. ما لا تذكره النتائج قل إنك لا تعرفه.)"
    } else if has_web {
        "(Answer from the web results above and cite them like [1]. If they don't say it, say you don't know.)"
    } else if arabic {
        "(تذكير: لا تخترع أسماء أشخاص حقيقيين أو تواريخ أو أرقامًا. أما المعرفة العامة وطريقة عمل الأشياء فنفّذها مباشرة.)"
    } else {
        "(Reminder: don't invent names of real people, dates or figures. General knowledge and how things work: just do it.)"
    };
    // The note is for the model only: answers that echoed it ("No names were invented.") read oddly.
    let quiet = if arabic { " لا تذكر هذا التذكير في ردك." } else { " Never mention this reminder in your reply." };
    last["content"] = json!(format!("{text}\n\n{note}{quiet}"));
}

/// Asks the model whether the request depends on specific real-world facts (real people,
/// history, dates, statistics). One short, quick answer: "yes" or "no".
pub async fn needs_real_facts(port: u16, messages: &[Value], cancel: &AtomicBool) -> bool {
    let q = messages.iter().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str()).unwrap_or("");
    // "How X works" is general knowledge the model has; encyclopedia pages about it pulled
    // the drawing off course (a history of Bitcoin instead of how a payment flows).
    if explains_how_something_works(q) {
        return false;
    }
    let ask = vec![
        json!({"role": "system", "content": "You classify requests. Answer with one word: yes or no."}),
        json!({"role": "user", "content": format!(
            "Request: \"{}\"\n\nAnswer yes ONLY if doing this correctly needs specific facts about particular real people, families, \
             organisations, places or events — names, family relations, dates, statistics, prices — that are not given in the request \
             and that are easy to get wrong (for example: a royal family tree, a company's revenue, the timeline of a war). \
             Answer no for general knowledge and for how things work or could be done (for example: how an LLM works, a login flow, \
             a SWOT, a project plan, a mind map of ideas). Answer yes or no.",
            crate::index::cut(q, 600))}),
    ];
    match chat::stream(port, &ask, None, false, cancel, |_, _| {}).await {
        Ok(a) => a.text.trim().to_lowercase().starts_with("yes") || a.text.trim().starts_with("نعم"),
        Err(_) => false,
    }
}

/// "how bitcoin works", "how does DNS work", "how to bake bread", "كيف يعمل الإنترنت".
pub fn explains_how_something_works(q: &str) -> bool {
    let t = q.to_lowercase();
    let words: Vec<&str> = t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |w: &str| words.contains(&w);
    (has("how") && (has("work") || has("works") || has("working") || has("to")))
        || ["steps", "recipe", "process", "workflow", "procedure", "routine"].iter().any(|w| has(w))
        || ["كيف يعمل", "كيف تعمل", "طريقة عمل", "آلية عمل", "خطوات", "طريقة", "كيفية", "وصفة", "مراحل"].iter().any(|w| t.contains(w))
}

/// Whether the request is to draw a new diagram (a flowchart, a process, a mind map…), not a
/// small change to what is there.
/// "draw / design / make / sketch …" (English or Arabic).
fn asks_to_draw(q: &str) -> bool {
    let q = q.to_lowercase();
    ["draw", "design", "sketch", "map out", "diagram", "chart", "ارسم", "صمم", "خطط"].iter().any(|w| q.contains(w))
}

fn wants_new_diagram(messages: &[Value], board_empty: bool) -> bool {
    let q = messages.iter().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str()).unwrap_or("").to_lowercase();
    let make = ["draw", "design", "make", "create", "build", "sketch", "map out", "ارسم", "صمم", "اصنع", "أنشئ", "انشئ", "اعمل"];
    // Nouns that always mean a new diagram…
    let strong = ["flowchart", "flow chart", "diagram", "mind map", "mindmap", "chart", "tree", "مخطط", "خريطة", "شجرة"];
    // …and ones that also come up in small edits ("the same size as the other steps"): only
    // on an empty board.
    let weak = ["flow", "process", "map", "steps", "plan", "خطوات", "عملية", "خطة"];
    make.iter().any(|w| q.contains(w))
        && (strong.iter().any(|w| q.contains(w)) || board_empty && weak.iter().any(|w| q.contains(w)))
}

/// Asks the model (thinking first) for the diagram's content as a plain list: the steps in
/// their real order with short labels, checks and their branches.
/// How to draw the kind of diagram the request is about: the shapes and arrow styles that fit,
/// with an example. Only the parts the request needs (each costs memory on every step).
pub fn diagram_guide(question: &str) -> String {
    let q = question.to_lowercase();
    let any = |w: &[&str]| w.iter().any(|x| q.contains(x));
    let mut kinds = vec!["ellipse: start or end of a process", "rounded: a step", "decision: a check or choice", "person: a person or role",
        "cylinder: a database", "document: a document", "cloud: the internet or an outside service", "sticky: a note"];
    let mut arrows: Vec<&str> = Vec::new();
    let mut examples: Vec<&str> = Vec::new();
    let mut layout = "";
    if any(&["flowchart", "flow chart", "process", "workflow", "procedure", "مخطط انسيابي", "خطوات", "عملية"]) {
        kinds.extend(["manual_input: something a person types in", "delay: waiting", "subprocess: a step documented elsewhere",
            "multi_document: several printed papers", "parallelogram: data in or out"]);
    }
    if any(&["architecture", "system", "service", "api", "server", "backend", "infrastructure", "microservice", "app ", "بنية", "نظام", "خادم", "تطبيق"]) {
        kinds.extend(["rectangle: an app or service", "data_store: a queue, cache or file storage", "cube: a server"]);
        arrows.extend(["flow: a call or request", "dashed: an async event or message"]);
        examples.push(r#"{"from":"orders","to":"queue","style":"dashed"}"#);
    }
    if any(&["entity", " er ", "erd", "database design", "schema", "table", "جدول", "جداول"]) {
        kinds.push("card: a database table — one per table the request names, no extra link tables");
        arrows.extend(["one-to-one", "one-to-many", "many-to-many — one arrow for EVERY relationship the request mentions, between the tables themselves"]);
        examples.push(r#"{"from":"members","to":"loans","style":"one-to-many"}"#);
    }
    if any(&["uml", "class", "inherit", "subclass", "kind of", "kinds of", "extends", "composition", "وراثة"]) {
        kinds.push("rectangle: a class");
        arrows.extend(["inherits: from the child class to its parent", "contains: from the whole to its part"]);
        examples.extend([r#"{"from":"car","to":"vehicle","style":"inherits"}"#, r#"{"from":"car","to":"engine","style":"contains"}"#]);
    }
    if any(&["timeline", "roadmap", "milestone", "quarter", "q1", "phase", "stages", "schedule", "خارطة طريق", "جدول زمني", "مراحل"]) {
        kinds.push("step: a stage of a timeline (a chevron), left to right");
        examples.push(r#"{"key":"q1","label":"Q1 Research","kind":"step"}"#);
        layout = " Use layout \"right\" for a timeline.";
    }
    if any(&["mind map", "mindmap", "brainstorm", "خريطة ذهنية"]) {
        kinds.push("circle: the centre of a mind map");
        arrows.push("line: a link with no direction");
    }
    let mut out = format!("Shape kinds by meaning — {}.", kinds.join("; "));
    if !arrows.is_empty() {
        out.push_str(&format!(" Arrow styles — {}; otherwise flow.", arrows.join("; ")));
    }
    if !examples.is_empty() {
        out.push_str(&format!(" For example: {}.", examples.join(" ")));
    }
    out.push_str(layout);
    out.push_str(" The kind goes in \"kind\" and the arrow style in \"style\", never in a label.");
    out
}

/// The restyling tool is offered only when the request is about looks (it costs memory, and
/// small models restyle when they shouldn't).
fn wants_look(question: &str) -> bool {
    let q = question.to_lowercase();
    ["style", "look", "font", "bold", "colo", "dashed", "dotted", "thick", "thin", "border", "shadow", "hand-drawn", "hand drawn",
        "sketch", "theme", "dark", "corner", "outline", "#", "red", "blue", "green", "yellow", "orange", "purple", "pink", "gray", "grey", "black", "white",
        "نمط", "خط", "ستايل", "مظهر", "ظل", "لون", "سميك", "منقط", "متقطع"]
        .iter()
        .any(|w| q.contains(w))
}

async fn plan_diagram(port: u16, messages: &[Value], cancel: &AtomicBool) -> Option<String> {
    let guide = diagram_guide(messages.iter().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str()).unwrap_or(""));
    let mut ask: Vec<Value> = messages.to_vec();
    ask.push(json!({"role": "user", "content":
        format!("[Patoboard — before drawing] Plan the diagram first; don't call any tool. Think about what really happens, in order. \
         Then write ONLY the plan, in English (the labels are put in the user's language when drawing):\n\
         - one line per shape: `key: label (kind)` — the label 2 to 6 words, a concrete action or thing (not a sentence); \
           the kind fits what the shape IS, as in standard diagrams. {guide}\n\
         - then one line per arrow: `key -> key [style]` (style only when not a plain flow), or for a decision's branches `key -> key: yes` / `: no` when it asks a \
           yes-or-no question, and the options themselves when it is a choice (`: card` / `: cash`, not yes / no). \
           Each branch leads to that option's next real step (\"Pay by card\"), never to a shape named only after the option. \
           \"yes\" and \"no\" are only ever arrow labels, never shapes.\n\
         Use 6 to 14 shapes for a process, more for a mind map; for a system, database or class diagram, exactly the parts the request names. Every step belongs to the topic (no unrelated steps). \
         List the shapes in the order things happen, starting with what the person who starts the process does first; \
         each step happens once (no second pass through the same steps).")}));
    let a = chat::stream(port, &ask, None, true, cancel, |_, _| {}).await.ok()?;
    let plan = a.text.trim().to_string();
    if std::env::var("PATOBOARD_DEBUG").is_ok() {
        eprintln!("  PLAN:\n{plan}");
    }
    (plan.lines().filter(|l| !l.trim().is_empty()).count() >= 3).then_some(plan)
}

/// Labels that slip into another script: Chinese/Japanese/Korean characters in any label
/// (small Qwen models do this), and non-Arabic words inside an Arabic label when the user
/// writes Arabic. They are taken out of the call's labels; the rest of the label stays.
fn clean_labels(arguments: &str, question: &str) -> String {
    let Ok(mut args) = serde_json::from_str::<Value>(arguments) else { return arguments.to_string() };
    let is_ar = |c: char| ('\u{0600}'..='\u{06FF}').contains(&c);
    let cjk = |c: char| ('\u{3040}'..='\u{30FF}').contains(&c) || ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{AC00}'..='\u{D7AF}').contains(&c);
    let arabic = question.chars().any(is_ar);
    let fix = |t: &str| -> String {
        let t: String = t.chars().filter(|c| !cjk(*c)).collect();
        if arabic && t.chars().any(is_ar) {
            // Keep the words that have no foreign letters (Arabic words, numbers, punctuation).
            let kept: Vec<&str> = t.split_whitespace().filter(|w| !w.chars().any(|c| c.is_alphabetic() && !is_ar(c))).collect();
            if !kept.is_empty() {
                return kept.join(" ");
            }
        }
        t.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let mut changed = false;
    let mut fix_at = |v: &mut Value| {
        if let Some(t) = v.as_str() {
            let f = fix(t);
            if f != t && !f.is_empty() {
                *v = json!(f);
                changed = true;
            }
        }
    };
    for k in ["label", "text"] {
        fix_at(&mut args[k]);
    }
    for list in ["nodes", "steps"] {
        if let Some(items) = args[list].as_array_mut() {
            for n in items {
                if n.is_string() { fix_at(n) } else { fix_at(&mut n["label"]) }
            }
        }
    }
    if changed { args.to_string() } else { arguments.to_string() }
}

/// New labels in English when the user writes Arabic (the plan is in English; the model
/// sometimes forgets to translate it): refused, so they are drawn in Arabic.
fn wrong_language(arguments: &str, question: &str) -> Option<String> {
    let is_ar = |c: char| ('\u{0600}'..='\u{06FF}').contains(&c);
    if !question.chars().any(is_ar) {
        return None;
    }
    let args: Value = serde_json::from_str(arguments).ok()?;
    let mut labels: Vec<String> = Vec::new();
    for n in args["nodes"].as_array().into_iter().flatten() {
        labels.extend(n["label"].as_str().or(n.as_str()).map(String::from));
    }
    for st in args["steps"].as_array().into_iter().flatten() {
        labels.extend(st.as_str().or(st["label"].as_str()).map(String::from));
    }
    labels.extend(args["label"].as_str().map(String::from));
    let english = labels.iter().filter(|l| !l.chars().any(is_ar) && l.chars().any(|c| c.is_ascii_alphabetic())).count();
    (english > 0 && english * 2 >= labels.len()).then(|| "The user writes Arabic: write every label in Arabic (translate them), then draw again.".into())
}

/// Colour and shape changes the request didn't ask for (small models like to "finish" a new
/// shape by making it a red diamond): refused, with the reason for the model.
fn unrequested(tool: &str, question: &str) -> Option<String> {
    let q = question.to_lowercase();
    let any = |w: &[&str]| w.iter().any(|x| q.contains(x));
    let colours = ["colo", "red", "orange", "yellow", "green", "blue", "purple", "pink", "gray", "grey", "white", "black", "highlight",
        "لون", "أحمر", "احمر", "أخضر", "اخضر", "أزرق", "ازرق", "أصفر", "اصفر", "برتقالي", "بنفسجي", "وردي", "رمادي"];
    let shapes = ["shape", "kind", "circle", "ellipse", "oval", "diamond", "decision", "hexagon", "triangle", "cylinder", "cloud",
        "sticky", "note", "rectangle", "box", "turn", "convert", "make it", "into a", "شكل", "دائرة", "معين", "حول", "اجعل"];
    let looks = ["style", "look", "font", "bold", "dashed", "dotted", "thick", "thin", "line", "border", "shadow", "hand", "sketch",
        "theme", "dark", "light", "corner", "round", "sharp", "outline", "#", "نمط", "خط", "ستايل", "مظهر", "ظل", "سميك", "رفيع", "منقط", "متقطع"];
    match tool {
        "set_color" if !any(&colours) => Some("The user didn't ask for a colour change: leave colours as they are.".into()),
        "style_shapes" if !any(&looks) && !any(&colours) => Some("The user didn't ask for a different look: leave the style as it is.".into()),
        // A kind change needs both a shape word and a change verb: "Add a step from the decision"
        // names a decision but asks for no reshaping.
        "set_kind" if !any(&shapes) || !any(&["turn", "convert", "change", "make", "reshape", "into", "اجعل", "حول", "حوّل", "غير", "غيّر", "بدل"]) =>
            Some("The user didn't ask to change a shape's kind: leave it as it is.".into()),
        _ => None,
    }
}

/// Rewrites add_shape as insert_step when the user asked for a step after / between / before
/// existing ones and the shape it goes next to already has an arrow leading on.
fn as_insertion(name: &str, arguments: &str, board: &tools::Board, question: &str) -> (String, String) {
    let keep = (name.to_string(), arguments.to_string());
    if name != "add_shape" {
        return keep;
    }
    let q = question.to_lowercase();
    let words: Vec<&str> = q.split(|c: char| !c.is_alphanumeric()).collect();
    let asked = ["after", "between", "before"].iter().any(|w| words.contains(w)) || ["بعد", "بين", "قبل"].iter().any(|w| q.contains(w));
    let Ok(args) = serde_json::from_str::<Value>(arguments) else { return keep };
    let (Some(near), Some(label)) = (args["near"].as_str(), args["label"].as_str()) else { return keep };
    let Ok(item) = board.resolve(near, false) else { return keep };
    let leads_on = board.items.iter().any(|i| i.edge && i.source == item.id && !i.target.is_empty());
    if !asked || !leads_on {
        return keep;
    }
    let mut out = json!({"after": item.id, "label": label});
    for k in ["kind", "color"] {
        if !args[k].is_null() {
            out[k] = args[k].clone();
        }
    }
    ("insert_step".into(), out.to_string())
}

/// Whether a reply is just the question again (same words, maybe with a little around it).
fn repeats_question(reply: &str, question: &str) -> bool {
    let norm = |t: &str| t.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>();
    let (r, q) = (norm(reply), norm(question));
    !q.is_empty() && r.len() <= q.len() + 3 && q.iter().all(|w| r.contains(w))
}

/// Whether a reply ends by asking the user something (a clarifying question).
fn asks_user(text: &str) -> bool {
    let tail: String = text.trim().chars().rev().take(240).collect::<Vec<_>>().into_iter().rev().collect();
    tail.contains('?') || tail.contains('؟')
}

/// Whether a reply says it changed the board ("I added…", "Renamed…", "أضفت…").
fn claims_edits(text: &str) -> bool {
    let t = text.to_lowercase();
    ["i added", "i've added", "i have added", "added ", "renamed", "i renamed", "i connected", "i've updated", "i updated", "i changed",
     "i've converted", "i converted", "i drew", "i've drawn", "أضفت", "اضفت", "غيرت", "غيّرت", "عدلت", "عدّلت", "حولت", "حوّلت", "رسمت", "تمت إضافة", "تم تحويل"]
        .iter()
        .any(|p| t.contains(p))
}

/// Whether a reply is a tool call written as text instead of made (`{"name": "add_diagram", "arguments": …`).
fn looks_like_call(text: &str) -> bool {
    // Also after a sentence: "Now I will run it: ```json {"name": "run_code", …}".
    let Some(name) = text.find("\"name\"") else { return false };
    text[..name].contains('{') && (text[name..].contains("\"arguments\"") || text[name..].contains("\"parameters\""))
}

const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "from", "that", "this", "what", "how", "does", "about", "into", "their", "there",
    "which", "when", "where", "research", "study", "studies", "evidence", "based", "according", "options", "effect", "effects",
    "type", "types", "kind", "kinds", "main",
];

/// Words about the drawing, not the topic: they only confuse a search.
const DRAWING_WORDS: &[&str] = &[
    "flowchart", "flowcharts", "flow chart", "diagram", "diagrams", "mind map", "mindmap", "chart", "draw", "drawing",
    "board", "steps", "step", "process", "processes", "map", "timeline", "graph",
    "مخطط", "مخططا", "خريطة ذهنية", "ارسم", "رسم", "خطوات", "لوحة",
];

/// A search query without the words about the drawing ("diabetes treatment flowchart" → "diabetes treatment").
pub fn without_drawing_words(q: &str) -> String {
    let mut out = format!(" {} ", q.to_lowercase());
    for w in DRAWING_WORDS {
        out = out.replace(&format!(" {w} "), " ");
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() { q.to_string() } else { out }
}

/// The main words of a text (4 letters or more, not common words), cut to a short stem so
/// "treatments" meets "treatment".
fn key_words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        if w.chars().count() >= 4 && !STOP_WORDS.contains(&w) {
            let stem: String = w.chars().take(6).collect();
            if !out.contains(&stem) {
                out.push(stem);
            }
        }
    }
    out
}

/// Whether `title` has at least `need` of the main words of `query`.
fn shares_words(title: &str, query: &str, need: usize) -> bool {
    let t = key_words(title);
    key_words(query).iter().filter(|w| t.contains(w)).count() >= need
}

/// Whether an answer says it ran code ("The script has been executed…", "تم تشغيل الكود").
fn claims_a_run(text: &str) -> bool {
    let t = text.to_lowercase();
    ["has been executed", "was executed", "i ran the", "i've run", "i have run", "after running", "running the script", "the script ran",
     "the script has been run", "executed the script", "تم تشغيل", "شغلت الكود", "شغّلت", "بعد تشغيل"]
        .iter()
        .any(|w| t.contains(w))
}

/// The answer as it streams, without a tool call the model is writing out as text (JSON with
/// nodes, arrows or a tool name): the user sees the sentence before it, not the JSON. If it
/// was a call, the app draws it when the answer ends.
fn without_call(text: &str) -> String {
    let start = [text.find("```"), text.find('{')].into_iter().flatten().min();
    let Some(i) = start else { return text.to_string() };
    let rest = &text[i..];
    let keys = ["\"nodes\"", "\"arrows\"", "\"name\"", "\"arguments\"", "\"steps\"", "\"label\"", "\"key\""];
    // Just started: too early to tell, so hold it back for a moment.
    if rest.len() < 40 || keys.iter().any(|k| rest.contains(k)) {
        text[..i].trim_end().to_string()
    } else {
        text.to_string()
    }
}

/// A complete tool call written as text: `{"name": "add_diagram", "arguments": {…}}`.
fn call_in_text(text: &str, round: usize) -> Option<chat::ToolCall> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    let v: Value = serde_json::from_str(&text[start..=end]).ok()?;
    let name = v["name"].as_str()?.to_string();
    let args = if v["arguments"].is_object() { &v["arguments"] } else { &v["parameters"] };
    if !args.is_object() {
        return None;
    }
    Some(chat::ToolCall { id: format!("text_call_{round}"), name, arguments: args.to_string() })
}

/// Keeps the prompt inside `ctx`: when it gets near the end, the tool steps of this answer
/// (calls and results) except the latest are replaced by one note listing what was done.
fn condense_steps(messages: &mut Vec<Value>, edits: &[String], ctx: usize, tools: &Value) {
    let size = |m: &[Value]| chat::estimate_tokens(&Value::Array(m.to_vec()).to_string()) + chat::estimate_tokens(&tools.to_string());
    let room = (ctx / 4).clamp(1024, 3072);
    if size(messages) + room < ctx {
        return;
    }
    // The steps: assistant messages with tool calls, and tool results.
    let is_step = |m: &Value| m["role"] == "tool" || (m["role"] == "assistant" && m["tool_calls"].is_array());
    let steps: Vec<usize> = (0..messages.len()).filter(|&i| is_step(&messages[i])).collect();
    // Keep the latest call and its results (the model needs them to go on).
    let Some(&last_call) = steps.iter().rev().find(|&&i| messages[i]["role"] == "assistant") else { return };
    let old: Vec<usize> = steps.into_iter().filter(|&i| i < last_call).collect();
    if old.is_empty() {
        return;
    }
    let first = old[0];
    let done = if edits.is_empty() { "(no changes yet)".to_string() } else { edits.iter().map(|e| format!("- {e}")).collect::<Vec<_>>().join("\n") };
    let note = json!({"role": "user", "content": format!(
        "[Patoboard note — not from the user] To save memory, your earlier tool steps in this answer were condensed. \
         Done so far:\n{done}")});
    let mut kept: Vec<Value> = Vec::new();
    for (i, m) in messages.drain(..).enumerate() {
        if i == first {
            kept.push(note.clone());
        }
        if !old.contains(&i) {
            kept.push(m);
        }
    }
    *messages = kept;
}

/// How an answer ended.
#[derive(Default)]
pub struct Outcome {
    /// Tokens: the last step's prompt (what the model last had in mind), everything it wrote,
    /// and everything processed over all steps.
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    /// The first step's prompt: the growth to `prompt_tokens` is the AI's own work (tool calls
    /// and their results).
    pub first_prompt_tokens: u64,
    /// What the answer's tokens were spent on (filled in by the caller).
    pub usage: Option<crate::project::Usage>,
    /// What the sources it looked up say about themselves (for their references).
    pub refs: Vec<crate::project::Ref>,
    pub text: String,
    pub stopped: bool,
    /// Board edits made, in order.
    pub edits: Vec<String>,
    /// Project files the AI read or found, in order.
    pub sources: Vec<String>,
    /// The text the AI wrote on the board (new shapes and renames), for the fact check.
    pub labels: Vec<String>,
}

/// The text a board edit writes: new shapes' labels, flowchart steps, a new label.
fn written_labels(call: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["label", "text"] {
        if let Some(s) = call[key].as_str() {
            out.push(s.to_string());
        }
    }
    for n in call["nodes"].as_array().into_iter().flatten() {
        if let Some(s) = n["label"].as_str() {
            out.push(s.to_string());
        }
    }
    for s in call["steps"].as_array().into_iter().flatten().filter_map(|s| s.as_str()) {
        out.push(s.to_string());
    }
    if call["op"] == "connect" {
        out.clear();
    }
    out
}

const PART_CHARS: usize = 6000;

/// At most this many tool rounds per answer, so a confused model can't loop forever.
const MAX_ROUNDS: usize = 30;
/// How many times the model is asked "is it all there?" when it stops after a change request.
const MAX_CHECKS: usize = 2;

/// Runs one answer. `emit(event, payload)` reports progress ("ai-delta", "ai-status");
/// `apply(calls)` applies checked calls on the board and returns `[{call, ok, id?, error?}]`.
#[allow(clippy::too_many_arguments)]
pub async fn run<F: std::future::Future<Output = Value>>(
    port: u16,
    mut messages: Vec<Value>,
    mut board: tools::Board,
    files: Files,
    sources_in: Vec<String>,
    thinking: bool,
    cancel: &AtomicBool,
    mut emit: impl FnMut(&str, Value),
    mut apply: impl FnMut(Vec<Value>) -> F,
) -> Result<Outcome, String> {
    let (editing, strict) = board_tools_for(&messages);
    // The user's own words, before any note Patoboard adds to them.
    let question = messages.iter().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str()).unwrap_or("").to_string();
    // Small models invent real-world facts with confidence. A quick yes/no question tells
    // whether this request depends on them; then the model is told to use placeholders and ask.
    let factual = editing && needs_real_facts(port, &messages, cancel).await;
    if factual {
        emit("ai-status", json!({"state": "thinking"}));
    }
    remind_about_facts(&mut messages, factual);
    if std::env::var("PATOBOARD_DEBUG").is_ok() {
        eprintln!("  editing={editing} strict={strict} factual={factual} new_diagram={}", wants_new_diagram(&messages, board.items.is_empty()));
    }
    // A new diagram is planned before it is drawn: small models that go straight to the tool
    // write vague, sentence-long or out-of-order steps. Planning (with thinking) fixes most of it.
    // Also any drawing on an empty board ("Draw this on the board: how a customer orders…"
    // from the New board dialog names no "flowchart" or "diagram" but is one).
    let fresh = editing && board.items.is_empty() && asks_to_draw(&question);
    if editing && strict && !factual && (wants_new_diagram(&messages, board.items.is_empty()) || fresh) && !cancel.load(Ordering::Relaxed) {
        emit("ai-status", json!({"state": "planning"}));
        if let Some(plan) = plan_diagram(port, &messages, cancel).await {
            let arabic = question.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
            let labels_note = if arabic { " Write every label in Arabic (translate the plan's labels), and reply to the user in Arabic." } else { "" };
            messages.push(json!({"role": "user", "content": format!(
                "[Patoboard plan — written by you a moment ago, not by the user]\n{plan}\n\n\
                 Now draw exactly this plan in ONE add_diagram call: every shape with its short label in \"label\" and its kind \
                 from the plan in \"kind\" (never in the label), decisions with their branch labels from the plan, and every arrow \
                 from the plan with its [style] in \"style\".{labels_note} \
                 Afterwards, tell the user in one plain sentence what you drew (no kinds, keys or brackets).")}));
        }
    }
    // How to draw this kind of diagram, for the drawing itself (the plan has it too).
    if editing && messages.first().is_some_and(|m| m["role"] == "system") {
        let sys = format!("{}\n\n{}", messages[0]["content"].as_str().unwrap_or(""), diagram_guide(&question));
        messages[0]["content"] = json!(sys);
    }
    let mut tool_list = tools::definitions(files.search, editing);
    if !wants_look(&question) {
        if let Some(list) = tool_list.as_array_mut() {
            list.retain(|t| t["function"]["name"] != "style_shapes");
        }
    }
    // Code files: offered when asked for, or when one is on the board to run again.
    let code_on_board = board.items.iter().any(|i| i.file.as_deref().is_some_and(|f| crate::code::check_path(f).is_ok()));
    if files.code && (crate::code::wanted(&question) || (editing && code_on_board)) {
        if let (Some(list), Some(more)) = (tool_list.as_array_mut(), tools::code_tools().as_array()) {
            list.extend(more.iter().cloned());
        }
    }
    let mut checks = 0;
    // Edits made when the model was last asked to check (it is asked again only after new ones).
    let mut checked_at: Option<usize> = None;
    // Set when a change was asked for and nothing was done yet: the next turn must call a tool.
    let mut force = false;
    let mut bad_calls = 0;
    let mut overflowed = false;
    let mut sources = sources_in;
    let mut idx: Option<index::Index> = None;
    let mut texts: Vec<String> = Vec::new();
    let mut narration = String::new();
    let (mut first_prompt, mut last_prompt, mut completion, mut total) = (0u64, 0u64, 0u64, 0u64);
    let mut echoed = false;
    let mut run_nudged = false;
    let mut code_nudged = false;
    // The last code run ended in an error (cleared when the model acts on it).
    let mut run_failed = false;
    let mut fix_nudges = 0;

    let mut reasoning = String::new();
    let mut edits: Vec<String> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    let mut stopped = false;

    for round in 0..MAX_ROUNDS {
        let before = texts.join("\n\n");
        let thought = reasoning.clone();
        let join = |t: &str| {
            if before.is_empty() { t.to_string() } else if t.is_empty() { before.clone() } else { format!("{before}\n\n{t}") }
        };
        let mut last = Instant::now() - Duration::from_secs(1);
        // Thinking makes small models slow and wordy when drawing; it is kept for questions.
        let forced = std::mem::take(&mut force);
        // Each tool step adds its call and result: near the end of the model's memory, the
        // older steps are condensed into one note of what was done.
        condense_steps(&mut messages, &edits, files.ctx, &tool_list);
        let a = chat::stream_with(port, &messages, Some(&tool_list), forced, thinking && !editing, cancel, |r, t| {
            // A few updates a second is smooth enough and keeps the window light.
            if last.elapsed() >= Duration::from_millis(50) {
                emit("ai-delta", json!({"reasoning": format!("{thought}{r}"), "text": join(&without_call(t))}));
                last = Instant::now();
            }
        })
        .await;
        let mut a = match a {
            Ok(a) => a,
            // A tool call the engine couldn't read (cut off, or broken JSON): the model is told
            // and tries again, instead of the whole answer failing.
            // Over the model's memory: condense this answer's earlier steps and the earlier
            // conversation, then try once more, instead of failing.
            Err(e) if !overflowed && (e.contains("Context size") || e.contains("context size") || e.contains("exceed")) => {
                overflowed = true;
                condense_steps(&mut messages, &edits, files.ctx / 2, &tool_list);
                // Earlier turns of the conversation: keep the system message and the last request.
                let last_user = messages.iter().rposition(|m| m["role"] == "user" && !m["content"].as_str().unwrap_or("").starts_with("[Patoboard"));
                if let Some(lu) = last_user {
                    let mut i = 1;
                    messages.retain(|_| { let keep = i == 1 || i - 1 >= lu; i += 1; keep });
                }
                continue;
            }
            Err(e) if bad_calls < 2 && (e.contains("parse tool call") || e.contains("tool call")) => {
                bad_calls += 1;
                messages.push(json!({"role": "user", "content":
                    "[Patoboard check — not from the user] Your last tool call was cut off or was not valid JSON, so nothing happened. \
                     Call the tool again with smaller pieces: only the shapes that are NEW (not the ones already on the board), \
                     at most 12 per call, connected by id to the shapes already there."}));
                force = editing;
                continue;
            }
            Err(e) => return Err(e),
        };
        reasoning.push_str(&a.reasoning);
        if a.prompt_tokens > 0 {
            if first_prompt == 0 {
                first_prompt = a.prompt_tokens;
            }
            last_prompt = a.prompt_tokens;
        }
        completion += a.completion_tokens;
        total += a.prompt_tokens + a.completion_tokens;
        // Words that come with tool calls are the model talking to itself ("Let me try again
        // with…"): shown while it works, but the answer is what it says once it is done.
        if !a.text.is_empty() {
            if a.tool_calls.is_empty() {
                texts.push(a.text.clone());
            } else {
                narration = a.text.clone();
            }
        }
        emit("ai-delta", json!({"reasoning": reasoning, "text": texts.join("\n\n")}));
        if a.stopped {
            stopped = true;
            break;
        }
        // A tool call written out as text (```json {"name": …): the engine didn't take it as a
        // call, usually because it was cut off when the model's memory ran out. It is never shown
        // as the answer: the model tries again in smaller pieces, then the user is told.
        // Some models write the call as text in a ```json block: a complete one is made as a call.
        if a.tool_calls.is_empty() && looks_like_call(&a.text) {
            if let Some(call) = call_in_text(&a.text, round) {
                if texts.last() == Some(&a.text) {
                    texts.pop();
                }
                a.tool_calls = vec![call];
                a.text = String::new();
            }
        }
        if a.tool_calls.is_empty() && looks_like_call(&a.text) {
            texts.pop();
            if bad_calls < 2 && !cancel.load(Ordering::Relaxed) {
                bad_calls += 1;
                messages.push(json!({"role": "user", "content":
                    "[Patoboard check — not from the user] Your tool call came out as text, so nothing happened. \
                     Call the tool itself, with smaller pieces: at most 8 shapes per call."}));
                force = editing;
                continue;
            }
            let arabic = question.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
            texts.push(if arabic {
                "لم يكتمل الرسم: نفدت ذاكرة النموذج. ارفع الذاكرة من الإعدادات ← نموذج الذكاء الاصطناعي، أو اطلب خطوات أقل.".into()
            } else {
                "The drawing was cut off: the model ran out of memory. Raise Memory in Settings → AI model, or ask for fewer steps.".into()
            });
            break;
        }
        if a.tool_calls.is_empty() {
            // Small models often make one change and stop. When the user asked for changes,
            // the model sees the board as it is now and is asked whether everything is done.
            // A reply that only promises work ("Let me add…", "I'll connect…") gets a nudge too.
            // A reply that promises work, or says it changed the board when nothing changed,
            // gets a nudge; so does stopping after a clear change request.
            // A question back to the user is a good answer: the AI asks rather than invents.
            // "What is missing in this flow?" answered with "What is missing in this flow?":
            // the model repeated the question. Ask once more for an actual answer.
            if !echoed && repeats_question(&a.text, &question) {
                echoed = true;
                messages.push(json!({"role": "assistant", "content": a.text}));
                messages.push(json!({"role": "user", "content": "[Patoboard check — not from the user] You only repeated the question. \
                    Answer it now, using the board above."}));
                texts.pop();
                continue;
            }
            // "Write a script… and run it": written, then "let's run it" and nothing. The model is
            // told to make the run (you still approve it).
            // Asked for code, and none written or run: small models copy an earlier "The script has
            // been executed…" and make up its output. Nothing has run: it is told so.
            let coded = edits.iter().any(|e| e.starts_with("Write ") || e.starts_with("Run "));
            if !coded && !code_nudged && crate::code::wanted(&question) && crate::code::asks_to_run(&question) && !cancel.load(Ordering::Relaxed) {
                code_nudged = true;
                let on_board: Vec<String> = board.items.iter().filter_map(|i| i.file.clone()).filter(|f| crate::code::check_path(f).is_ok()).collect();
                let what = if on_board.is_empty() {
                    "Call write_code to save the script now, then run_code.".to_string()
                } else {
                    format!("Code files on the board: {}. To run one of them again, call run_code with its path (don't rewrite it); \
                             for new code, call write_code first.", on_board.join(", "))
                };
                messages.push(json!({"role": "assistant", "content": a.text}));
                messages.push(json!({"role": "user", "content": format!(
                    "[Patoboard check — not from the user] No code has been run in this answer, so there are no results yet: \
                     don't describe any. {what}")}));
                texts.pop();
                force = true;
                continue;
            }
            // The last run failed and the model says it will fix it ("Let's save and run the
            // corrected script"): it is told to do so with the tools.
            if run_failed && fix_nudges < 2 && !cancel.load(Ordering::Relaxed) {
                fix_nudges += 1;
                run_failed = false;
                messages.push(json!({"role": "assistant", "content": a.text}));
                messages.push(json!({"role": "user", "content":
                    "[Patoboard check — not from the user] The run failed and nothing was fixed yet. If you can fix it, call write_code \
                     with the whole corrected file, then run_code; otherwise tell the user what went wrong."}));
                texts.pop();
                force = true;
                continue;
            }
            let written = edits.iter().filter_map(|e| e.strip_prefix("Write ")).last().map(String::from);
            if let Some(path) = written {
                if !run_nudged && crate::code::asks_to_run(&question) && !edits.iter().any(|e| e.starts_with("Run ")) && !cancel.load(Ordering::Relaxed) {
                    run_nudged = true;
                    messages.push(json!({"role": "assistant", "content": a.text}));
                    messages.push(json!({"role": "user", "content": format!(
                        "[Patoboard check — not from the user] You wrote {path} but did not run it. Call run_code with path \"{path}\" now; \
                         the user will approve the run.")}));
                    texts.pop();
                    force = true;
                    continue;
                }
            }
            if asks_user(&a.text) {
                break;
            }
            let promised = editing && (promises_work(&a.text) || (edits.is_empty() && claims_edits(&a.text)));
            let unfinished = strict && checks < MAX_CHECKS && checked_at != Some(edits.len());
            if editing && checks < MAX_CHECKS + 2 && (promised || unfinished) && !cancel.load(Ordering::Relaxed) {
                checks += 1;
                checked_at = Some(edits.len());
                messages.push(json!({"role": "assistant", "content": a.text}));
                let arabic = question.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
                let mut check = completion_check(&board, &edits);
                if arabic {
                    check.push_str("\n(The user writes Arabic: if you reply, reply in Arabic.)");
                }
                messages.push(json!({"role": "user", "content": check}));
                // Nothing changed yet although a change was asked for: words alone won't do.
                force = edits.is_empty();
                // This check's own reply replaces the "I'm done" text if the model continues.
                if !a.text.is_empty() {
                    texts.pop();
                }
                emit("ai-status", json!({"state": "checking"}));
                continue;
            }
            break;
        }

        // The model's turn, as the engine expects to see it again in the next round.
        let ids: Vec<String> = a
            .tool_calls
            .iter()
            .enumerate()
            .map(|(n, c)| if c.id.is_empty() { format!("call_{round}_{n}") } else { c.id.clone() })
            .collect();
        messages.push(json!({
            "role": "assistant",
            "content": a.text,
            "tool_calls": a.tool_calls.iter().zip(&ids).map(|(c, id)| json!({
                "id": id, "type": "function", "function": {"name": c.name, "arguments": c.arguments}
            })).collect::<Vec<_>>(),
        }));

        // Check every call; good ones go to the board, bad ones straight back to the model.
        let mut results: HashMap<String, Value> = HashMap::new();
        let mut ready = Vec::new();
        for (c, id) in a.tool_calls.iter().zip(&ids) {
            if tools::FILE_TOOLS.contains(&c.name.as_str()) {
                let r = file_tool(&c.name, &c.arguments, &files, &mut idx, &mut emit).await;
                for rel in r.1 {
                    if !sources.contains(&rel) {
                        emit("ai-source", json!({"rel": rel}));
                        sources.push(rel);
                    }
                }
                results.insert(id.clone(), r.0);
                continue;
            }
            // Stray Chinese characters, or Latin/Cyrillic words inside Arabic labels, are taken
            // out (refusing the call made the model give up instead of fixing it).
            let arguments = clean_labels(&c.arguments, &question);
            let c = &chat::ToolCall { id: c.id.clone(), name: c.name.clone(), arguments };
            if let Some(why) = wrong_language(&c.arguments, &question) {
                results.insert(id.clone(), json!({"ok": false, "error": why}));
                continue;
            }
            if let Some(why) = unrequested(&c.name, &question) {
                results.insert(id.clone(), json!({"ok": false, "error": why}));
                continue;
            }
            // "Add X after Y" answered with add_shape next to a step that already leads on:
            // small models rarely pick insert_step, so the call becomes one.
            let (name, args) = as_insertion(&c.name, &c.arguments, &board, &question);
            match tools::check(&name, &args, &board, &files.listed) {
                Ok(mut call) => {
                    call["call"] = json!(id);
                    ready.push(call);
                }
                Err(e) => {
                    results.insert(id.clone(), json!({"ok": false, "error": e}));
                }
            }
        }
        if !ready.is_empty() {
            emit("ai-status", json!({"state": "editing"}));
            let applied = apply(ready.clone()).await;
            for r in applied.as_array().into_iter().flatten() {
                let Some(id) = r["call"].as_str() else { continue };
                let Some(call) = ready.iter().find(|c| c["call"] == id) else { continue };
                if r["ok"] == true {
                    edits.push(call["step"].as_str().unwrap_or("").to_string());
                    labels.extend(written_labels(call));
                    remember(&mut board, call, r);
                    let mut ok = json!({"ok": true});
                    if call["op"] == "run_code" {
                        run_failed = r["exit"].as_i64() != Some(0);
                    }
                    if call["op"] == "write_code" {
                        run_failed = false;
                    }
                    for k in ["id", "ids", "keys", "exit", "output"] {
                        if !r[k].is_null() {
                            ok[k] = r[k].clone();
                        }
                    }
                    results.insert(id.to_string(), ok);
                } else {
                    let e = r["error"].as_str().unwrap_or("It could not be done.");
                    results.insert(id.to_string(), json!({"ok": false, "error": e}));
                }
            }
        }
        for id in &ids {
            let content = results.remove(id).unwrap_or(json!({"ok": false, "error": "Not done: the user stopped the AI."}));
            if content["ok"] == false && std::env::var("PATOBOARD_DEBUG").is_ok() {
                eprintln!("  REJECTED: {}", content["error"]);
            }
            messages.push(json!({"role": "tool", "tool_call_id": id, "content": content.to_string()}));
        }
        if cancel.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        emit("ai-status", json!({"state": "thinking"}));
    }

    let mut text = texts.join("\n\n");
    // "What is missing in this flow? The flow is missing…": the question repeated first.
    let q = question.trim();
    if !q.is_empty() && text.trim_start().to_lowercase().starts_with(&q.to_lowercase()) && text.trim().len() > q.len() + 10 {
        text = text.trim_start()[q.len()..].trim_start().to_string();
    }
    if text.is_empty() && (stopped || edits.is_empty()) {
        text = narration;
    }
    if text.is_empty() && !edits.is_empty() && !stopped {
        text = "Done: the changes are on the board.".into();
    }
    // An answer that says code ran when nothing ran: its "results" are made up.
    if !edits.iter().any(|e| e.starts_with("Run ")) && claims_a_run(&text) {
        let arabic = question.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
        text.push_str(if arabic {
            "\n\n⚠️ **تنبيه:** لم يُشغَّل أي كود في هذه الإجابة، فهذه النتائج ليست من تشغيله."
        } else {
            "\n\n⚠️ **Note:** no code was run in this answer, so these results did not come from running it."
        });
    }
    Ok(Outcome {
        prompt_tokens: last_prompt,
        completion_tokens: completion,
        total_tokens: total,
        first_prompt_tokens: first_prompt,
        usage: None,
        refs: Vec::new(),
        text,
        stopped,
        edits,
        sources,
        labels,
    })
}

/// Searches the project's files for a question before the model answers (small models
/// rarely decide to search by themselves). Returns (path, passage) pairs, best first.
pub fn retrieve(root: &std::path::Path, question: &str, k: usize) -> Vec<(String, String)> {
    let mut i = index::Index::load(root);
    if i.refresh(root) > 0 {
        let _ = i.save(root);
    }
    let hits = i.search(question, k);
    // Weak matches (a word in common) are left out: they would only distract the model.
    let top = hits.first().map(|h| h.score).unwrap_or(0.0);
    hits.into_iter().filter(|h| h.score >= top * 0.35).map(|h| (h.rel, index::cut(&h.text, 900))).collect()
}

/// Runs `read_file` or `search_files`. Returns the result for the model and the files used.
async fn file_tool(
    name: &str,
    arguments: &str,
    files: &Files,
    idx: &mut Option<index::Index>,
    emit: &mut impl FnMut(&str, Value),
) -> (Value, Vec<String>) {
    let args: serde_json::Map<String, Value> = serde_json::from_str(arguments).unwrap_or_default();
    let arg = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let err = |e: String| (json!({"ok": false, "error": e}), Vec::new());
    match name {
        "read_file" => {
            let f = match index::find_file(&files.listed, &arg("path")) {
                Ok(f) => f.clone(),
                Err(e) => return err(e),
            };
            emit("ai-status", json!({"state": "reading", "detail": f.name}));
            let path = files.root.join(&f.rel);
            let text = match tokio::task::spawn_blocking(move || index::extract(&path)).await {
                Ok(Ok(Some(t))) => t,
                Ok(Ok(None)) => return err(format!("{} has no text to read (it is a {} file).", f.rel, f.kind)),
                _ => return err(format!("{} could not be read.", f.rel)),
            };
            if text.trim().is_empty() {
                return err(format!("{} has no readable text (a scanned PDF?).", f.rel));
            }
            let chars: Vec<char> = text.chars().collect();
            let parts = chars.len().div_ceil(PART_CHARS).max(1);
            let part = args.get("part").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, parts as u64) as usize;
            let slice: String = chars[(part - 1) * PART_CHARS..(part * PART_CHARS).min(chars.len())].iter().collect();
            (json!({"ok": true, "path": f.rel, "part": part, "parts": parts, "text": slice}), vec![f.rel])
        }
        "search_files" => {
            if !files.search {
                return err("Searching all files is off. Ask the user to turn on “All project files”.".into());
            }
            let q = arg("query");
            if q.is_empty() {
                return err("\"query\" is required.".into());
            }
            emit("ai-status", json!({"state": "searching", "detail": q}));
            if idx.is_none() {
                // Brings the saved index up to date (only new and changed files are read).
                let root = files.root.clone();
                let built = tokio::task::spawn_blocking(move || {
                    let mut i = index::Index::load(&root);
                    if i.refresh(&root) > 0 {
                        let _ = i.save(&root);
                    }
                    i
                })
                .await
                .unwrap_or_default();
                *idx = Some(built);
            }
            let hits = idx.as_ref().map(|i| i.search(&q, 6)).unwrap_or_default();
            if hits.is_empty() {
                return (json!({"ok": true, "results": [], "note": "Nothing matched. Try other words."}), Vec::new());
            }
            let mut used = Vec::new();
            for h in &hits {
                if !used.contains(&h.rel) {
                    used.push(h.rel.clone());
                }
            }
            let results: Vec<Value> = hits
                .into_iter()
                .map(|h| json!({"path": h.rel, "passage": h.passage, "text": index::cut(&h.text, 700)}))
                .collect();
            (json!({"ok": true, "results": results}), used)
        }
        _ => err(format!("There is no tool \"{name}\".")),
    }
}

/// Whether a reply announces work instead of doing it.
fn promises_work(text: &str) -> bool {
    let t = text.to_lowercase();
    ["let me ", "i'll ", "i will ", "i’ll ", "next, i", "now i'll", "i am going to", "i'm going to", "سأ", "دعني", "سوف "]
        .iter()
        .any(|p| t.contains(p))
}

/// The "is it all there?" message: the board now, what was done, and how to answer.
fn completion_check(board: &tools::Board, edits: &[String]) -> String {
    if edits.is_empty() {
        return format!(
            "[Patoboard check — not from the user] You have not changed the board: no tool was called, so nothing you \
             described exists yet. Make the change now by calling the tools, without inventing facts you are not sure of (use \
             placeholders like \"Name?\" and say what is missing) (add_diagram can add several shapes and their \
             arrows in one call; connect them to the shapes already there by id).\n\nThe board now:\n{}",
            board.describe()
        );
    }
    let mut s = String::from(
        "[Patoboard check — not from the user] Look again at the user's request. Is ALL of it on the board now? \
         If anything is missing (more steps, arrows, labels, colours, another board), continue with the tools now. \
         If you need facts you are not sure of (real names, dates, numbers), ask the user one short question instead of inventing them. \
         If it is all done, call no tool and reply TO THE USER, in the user's language (Arabic if they wrote Arabic), \
         in one or two friendly sentences saying what you drew or changed (for example \"I drew the login flow, with a check \
         for a wrong password.\"). Don't mention this check, \"the request\" or \"the user\".\n",
    );
    if !edits.is_empty() {
        s.push_str("\nDone so far:\n");
        for e in edits {
            s.push_str(&format!("- {e}\n"));
        }
    }
    s.push_str("\nThe board now:\n");
    s.push_str(&board.describe());
    s
}

/// Keeps the AI's picture of the board current, so later calls can refer to new shapes.
fn remember(board: &mut tools::Board, call: &Value, result: &Value) {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    match call["op"].as_str() {
        Some("write_code") => {
            if let Some(id) = result["id"].as_str() {
                let path = s(&call["path"]);
                if !board.items.iter().any(|i| i.file.as_deref() == Some(path.as_str())) {
                    board.add(tools::Item { id: id.to_string(), label: path.clone(), kind: "file".into(), file: Some(path), ..Default::default() });
                }
            }
        }
        Some("add_shape") => board.add(tools::Item {
            id: s(&result["id"]),
            label: s(&call["label"]),
            kind: s(&call["kind"]),
            ..Default::default()
        }),
        Some("connect") => board.add(tools::Item {
            id: s(&result["id"]),
            label: s(&call["label"]),
            edge: true,
            source: s(&call["from"]),
            target: s(&call["to"]),
            kind: String::new(),
            file: None,
        }),
        Some("add_diagram") => {
            let nodes = call["nodes"].as_array().cloned().unwrap_or_default();
            let ids = &result["keys"];
            for n in &nodes {
                let key = n["key"].as_str().unwrap_or("");
                if let Some(id) = ids[key].as_str() {
                    board.add(tools::Item { id: id.into(), label: s(&n["label"]), kind: s(&n["kind"]), ..Default::default() });
                }
            }
            let end = |e: &Value| e["id"].as_str().map(String::from).or_else(|| e["key"].as_str().and_then(|k| ids[k].as_str()).map(String::from));
            for (n, a) in call["arrows"].as_array().into_iter().flatten().enumerate() {
                if let (Some(f), Some(t)) = (end(&a["from"]), end(&a["to"])) {
                    board.add(tools::Item { id: format!("diagram-edge-{n}-{f}"), label: s(&a["label"]), edge: true, source: f, target: t, kind: String::new(), file: None });
                }
            }
        }
        Some("insert_step") => {
            let new = s(&result["id"]);
            let after = s(&call["after"]);
            // The arrows that left `after` now leave the new step, and `after` leads to it.
            for i in board.items.iter_mut().filter(|i| i.edge && i.source == after) {
                i.source = new.clone();
            }
            board.add(tools::Item { id: new.clone(), label: s(&call["label"]), kind: s(&call["kind"]), ..Default::default() });
            board.add(tools::Item { id: format!("{new}-in"), edge: true, source: after, target: new, ..Default::default() });
        }
        Some("set_kind") => {
            if let Some(item) = board.items.iter_mut().find(|i| i.id == s(&call["id"])) {
                item.kind = s(&call["kind"]);
            }
        }
        Some("add_flowchart") => {
            let steps = call["steps"].as_array().cloned().unwrap_or_default();
            let ids: Vec<String> = result["ids"].as_array().into_iter().flatten().map(s).collect();
            for (id, label) in ids.iter().zip(steps) {
                board.add(tools::Item { id: id.clone(), label: s(&label), kind: "rounded rectangle".into(), ..Default::default() });
            }
            // The arrows it drew: from `near` to the first step, then step to step.
            let mut prev = call["near"].as_str().map(String::from);
            for (n, id) in ids.iter().enumerate() {
                if let Some(p) = prev {
                    board.add(tools::Item { id: format!("{id}-in{n}"), edge: true, source: p, target: id.clone(), ..Default::default() });
                }
                prev = Some(id.clone());
            }
        }
        // The board switched to a new, empty one.
        Some("expand_into_board") => *board = tools::Board::default(),
        Some("update_label") => board.rename(call["id"].as_str().unwrap_or(""), call["text"].as_str().unwrap_or("")),
        Some("delete") => board.remove(call["id"].as_str().unwrap_or("")),
        _ => {}
    }
}

#[cfg(test)]
mod how_tests {
    use super::explains_how_something_works as how;

    #[test]
    fn wants_arabic_labels_for_arabic_requests() {
        let q = "ارسم مخططًا لخطوات تحضير القهوة";
        assert!(super::wrong_language(r#"{"steps":["ابدأ","Heat water","Brew coffee"]}"#, q).is_some());
        assert!(super::wrong_language(r#"{"steps":["ابدأ","تسخين الماء","API"]}"#, q).is_none());
        assert!(super::wrong_language(r#"{"steps":["Heat water"]}"#, "draw coffee steps").is_none());
    }

    #[test]
    fn cleans_labels_in_mixed_scripts() {
        let q = "ارسم مخططًا لخطوات تحضير القهوة";
        let steps = |a: &str| -> Vec<String> {
            let v: serde_json::Value = serde_json::from_str(&super::clean_labels(a, q)).unwrap();
            v["steps"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
        };
        assert_eq!(steps(r#"{"steps":["تسخين الماء","وضع القهوة في壶"]}"#), ["تسخين الماء", "وضع القهوة في"]);
        assert_eq!(steps(r#"{"steps":["وضع القهوة في الق glass","измطأ الحبوب"]}"#), ["وضع القهوة في الق", "الحبوب"]);
        let same = r#"{"label":"Send to API"}"#;
        assert_eq!(super::clean_labels(same, "add a step"), same);
    }

    #[test]
    fn refuses_unrequested_colour_and_shape_changes() {
        // The guide has only what the request needs.
        let er = super::diagram_guide("Draw the database design: tables for members and loans");
        assert!(er.contains("one-to-many") && er.contains("card") && !er.contains("inherits") && !er.contains("step:"));
        let uml = super::diagram_guide("Draw a UML class diagram");
        assert!(uml.contains("inherits") && !uml.contains("one-to-many"));
        let plain = super::diagram_guide("add a note about the budget");
        assert!(!plain.contains("Arrow styles") && plain.len() < 400, "{}", plain.len());
        assert!(super::diagram_guide("draw our 2027 roadmap").contains("\"step\"") );
        assert_eq!(super::without_call("Here it is:\n```json\n{\"nodes\": [{\"key\": \"a\""), "Here it is:");
        assert_eq!(super::without_call("Use {braces} in a sentence that is long enough to be read."), "Use {braces} in a sentence that is long enough to be read.");
        assert!(super::wants_look("make it hand-drawn") && !super::wants_look("add a Refunds step after Ship"));
        assert!(super::unrequested("set_color", "Add a Cancel order step from the decision").is_some());
        assert!(super::unrequested("set_kind", "Add a Cancel order step from the decision").is_some(), "names a decision, asks no reshaping");
        assert!(super::unrequested("set_kind", "make the note a circle").is_none());
        assert!(super::unrequested("set_kind", "Add a step called Deliver after Ship").is_some());
        assert!(super::unrequested("set_color", "make the drawing blue").is_none());
        assert!(super::unrequested("set_kind", "Turn Ship into a hexagon").is_none());
        assert!(super::unrequested("add_shape", "anything").is_none());
    }

    #[test]
    fn adding_after_a_step_in_a_flow_becomes_an_insertion() {
        let xml = r#"<mxfile><diagram><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
          <mxCell id="a" value="Order coffee" vertex="1" parent="1"><mxGeometry width="80" height="40" as="geometry"/></mxCell>
          <mxCell id="b" value="Pay" vertex="1" parent="1"><mxGeometry width="80" height="40" as="geometry"/></mxCell>
          <mxCell id="e" edge="1" source="a" target="b" parent="1"/>
        </root></mxGraphModel></diagram></mxfile>"#;
        let board = crate::tools::Board::from_xml(xml);
        let call = r#"{"label":"Ask for a loyalty card","near":"Order coffee","position":"below"}"#;
        let (name, args) = super::as_insertion("add_shape", call, &board, "add a step Ask for a loyalty card right after Order coffee");
        assert_eq!(name, "insert_step");
        assert!(args.contains("\"after\":\"a\""), "{args}");
        // Not asked "after", or next to the last step: an ordinary new shape.
        assert_eq!(super::as_insertion("add_shape", call, &board, "add a loyalty card note").0, "add_shape");
        let last = r#"{"label":"Leave","near":"Pay"}"#;
        assert_eq!(super::as_insertion("add_shape", last, &board, "add Leave after Pay").0, "add_shape");
    }

    #[test]
    fn spots_a_repeated_question() {
        assert!(super::repeats_question("What is missing in this flow?", "What is missing in this flow?"));
        assert!(super::repeats_question("**What is missing in this flow?**", "what is missing in this flow"));
        assert!(!super::repeats_question("Nothing handles a failed payment: add a step for it.", "What is missing in this flow?"));
    }

    #[test]
    fn spots_how_it_works_requests() {
        assert!(how("design a flowchart of how bitcoin works"));
        assert!(how("How does DNS work?"));
        assert!(how("how to onboard a new hire"));
        assert!(how("ارسم مخطط كيف يعمل الإنترنت"));
        assert!(how("ارسم مخططًا لخطوات تحضير القهوة"));
        assert!(how("draw the steps to onboard a new hire"));
        assert!(!how("draw the family tree of the House of Saud"));
        assert!(!how("who founded Saudi Arabia"));
        assert!(!how("list the networking events")); // "work" inside another word doesn't count
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sources_must_be_about_the_question() {
        let q = "type 2 diabetes treatment options";
        assert!(!shares_words("Human microbiome", q, 1));
        assert!(shares_words("Type 2 diabetes", q, 1));
        assert!(!shares_words("Glycogen storage disease type V", q, 1));
        assert_eq!(without_drawing_words("Diabetes Type 2 treatment flowchart"), "diabetes type 2 treatment");
        let need = 2; // "diabetes treatment": both words
        assert!(shares_words("Medical Antihyperglycaemic Treatment of Type 2 Diabetes Mellitus", q, need));
        assert!(!shares_words("Discovery of 318 new risk loci for type 2 diabetes", q, need));
        assert!(!shares_words("Proceedings of the 3rd IPLeiria's International Health Congress", q, need));
        assert!(!shares_words("Recognising, quantifying and accounting for classification uncertainty", q, need));
    }

    #[test]
    fn notices_claimed_runs() {
        assert!(claims_a_run("The script has been executed, and here is the result: ran"));
        assert!(claims_a_run("تم تشغيل الكود والنتيجة 7.3"));
        assert!(!claims_a_run("I wrote the script. Click Run to see the result."));
    }

    #[test]
    fn text_calls_and_condensing() {
        let t = "```json\n{\"name\": \"add_diagram\", \"arguments\": {\"nodes\": [{\"label\": \"A\"}]}}\n```";
        assert!(looks_like_call(t));
        let c = call_in_text(t, 2).unwrap();
        assert_eq!((c.name.as_str(), c.id.as_str()), ("add_diagram", "text_call_2"));
        assert!(c.arguments.contains("\"label\":\"A\""));
        let prose = "The script has been saved. Now, I will run it:\n```json\n{\"name\": \"run_code\", \"arguments\": {\"path\": \"scripts/a.py\"}}\n```";
        assert!(looks_like_call(prose));
        assert_eq!(call_in_text(prose, 1).unwrap().name, "run_code");
        assert!(!looks_like_call("Use a dict like {\"a\": 1} for this."));
        // Cut off: not a call (the model is asked again).
        assert!(call_in_text("```json\n{\"name\": \"add_diagram\", \"arguments\": {\"nodes\": [", 0).is_none());

        let big = "x".repeat(9000);
        let call = |id: &str| json!({"role": "assistant", "content": "", "tool_calls": [{"id": id, "type": "function", "function": {"name": "add_shape", "arguments": big}}]});
        let result = |id: &str| json!({"role": "tool", "tool_call_id": id, "content": big});
        let mut m = vec![json!({"role": "system", "content": "s"}), json!({"role": "user", "content": "q"}),
            call("a"), result("a"), call("b"), result("b"), call("c"), result("c")];
        condense_steps(&mut m, &["Add “A”".into()], 8192, &json!([]));
        let roles: Vec<&str> = m.iter().map(|x| x["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["system", "user", "user", "assistant", "tool"]);
        assert!(m[2]["content"].as_str().unwrap().contains("Add “A”"));
        assert_eq!(m[4]["tool_call_id"], "c");
        // Plenty of room: nothing changes.
        let mut small = vec![json!({"role": "system", "content": "s"}), call("a")];
        small[1]["tool_calls"][0]["function"]["arguments"] = json!("{}");
        let before = small.clone();
        condense_steps(&mut small, &[], 8192, &json!([]));
        assert_eq!(small, before);
    }

    use super::*;

    /// Asks the real model on this Mac to edit the starter board, with a stand-in board.
    /// Slow: `cargo test real_agent -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_agent_adds_and_connects() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let tmp = std::env::temp_dir().join("patoboard-agent-test");
        let server = crate::engine::find(&tmp, &home).expect("a llama-server");
        let found = crate::models::find_on_mac(&home);
        let want = std::env::var("PATOBOARD_TEST_MODEL").unwrap_or_else(|_| "qwen2.5:7b".into());
        let model = found.iter().find(|f| f.name == want).or(found.first()).expect("a model");
        eprintln!("model {}", model.name);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut engine = crate::engine::Engine::default();
            let port = engine.ensure(&server.path, &model.path, 8192, &tmp.join("engine.log")).await.unwrap();
            let summary = crate::summary::summarize(crate::board::STARTER_BOARD, &[]);
            let system = chat::system_prompt(&chat::Context {
                project: "projectA", board_title: "Main", board_summary: &summary, instructions: "", today: "2026-12-15", language: "en", mentioned: &[], file_list: &[], passages: &[], web: &[], web_numbers: &[], memory: &[],
            });
            let history = vec![crate::project::Message {
                role: "user".into(),
                text: "Add a step \"Resend link\" below \"Verify email\" and connect Verify email to it.".into(),
                at: 0, model: None, stopped: false, edits: vec![], sources: vec![], usage: None,
            }];
            let cancel = AtomicBool::new(false);
            let mut n = 0;
            let mut seen: Vec<Value> = Vec::new();
            let t = Instant::now();
            let out = run(
                port,
                chat::build(&system, &history, 8192, None),
                tools::Board::from_xml(crate::board::STARTER_BOARD),
                Files { root: tmp.clone(), listed: Vec::new(), search: false, ctx: 8192, code: true },
                Vec::new(),
                false,
                &cancel,
                |_, _| {},
                |calls: Vec<Value>| {
                    seen.extend(calls.iter().cloned());
                    let out = Value::Array(calls.iter().map(|c| { n += 1; json!({"call": c["call"], "ok": true, "id": format!("ai{n}")}) }).collect());
                    async move { out }
                },
            )
            .await
            .unwrap();
            let (text, stopped, edits) = (out.text, out.stopped, out.edits);
            eprintln!("{:?}\ncalls: {}\nedits: {edits:?}\ntext: {text}", t.elapsed(), serde_json::to_string_pretty(&seen).unwrap());
            assert!(!stopped);
            let add = seen.iter().find(|c| c["op"] == "add_shape").expect("it added a shape");
            assert!(add["label"].as_str().unwrap().to_lowercase().contains("resend"));
            let conn = seen.iter().find(|c| c["op"] == "connect").expect("it connected");
            assert_eq!(conn["from"], "s2");
            assert_eq!(conn["to"], add_id(&seen, add));
            engine.stop();
        });

        fn add_id(seen: &[Value], add: &Value) -> String {
            // The stand-in board numbers results in order: the add's id is ai<position>.
            let pos = seen.iter().position(|c| c == add).unwrap() + 1;
            format!("ai{pos}")
        }
    }

    /// File-aware answers with the real model: a flowchart from a mentioned PDF, and a fact
    /// found with search. `cargo test real_files -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_files_flowchart_and_search() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let root = std::env::temp_dir().join(format!("patoboard-files-test-{}", crate::util::short_id()));
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::write(root.join("docs/spec.md"), "# Email verification\n\n1. The user signs up.\n2. We send a verification link.\n3. The user opens the link.\n4. If the link is older than 24 hours, show \"Link expired\" and offer to resend it.\n5. Otherwise the account is verified and the user creates a first project.\n").unwrap();
        std::fs::write(root.join("notes/pricing.md"), "# Pricing\n\nThe Pro plan costs 12 dollars a month. Students pay 6.\n").unwrap();
        std::fs::write(root.join("notes/ideas.md"), "# Ideas\n\nDark mode, a mobile app, and templates.\n").unwrap();
        let server = crate::engine::find(&root, &home).expect("a llama-server");
        let want = std::env::var("PATOBOARD_TEST_MODEL").unwrap_or_else(|_| "qwen2.5:7b".into());
        let found = crate::models::find_on_mac(&home);
        let model = found.iter().find(|f| f.name == want).or(found.first()).expect("a model");
        eprintln!("model {}", model.name);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut engine = crate::engine::Engine::default();
            let port = engine.ensure(&server.path, &model.path, 8192, &root.join("engine.log")).await.unwrap();
            let listed = index::list(&root);
            let msg = |t: &str| crate::project::Message { role: "user".into(), text: t.into(), at: 0, model: None, stopped: false, edits: vec![], sources: vec![], usage: None };
            let prompt = |mentioned: &[(String, String)], list: &[String]| {
                chat::system_prompt(&chat::Context {
                    project: "projectA", board_title: "Main", board_summary: "The board is empty.", instructions: "", today: "2026-12-15", language: "en",
                    mentioned, file_list: list, passages: &[], web: &[], web_numbers: &[], memory: &[],
                })
            };

            // 1. A flowchart from a mentioned file.
            let text = std::fs::read_to_string(root.join("docs/spec.md")).unwrap();
            let system = prompt(&[("docs/spec.md".into(), text)], &[]);
            let q = "Turn @docs/spec.md into a flowchart on the board.";
            let cancel = AtomicBool::new(false);
            let mut seen: Vec<Value> = Vec::new();
            let t = Instant::now();
            let out = run(port, chat::build(&system, &[msg(q)], 8192, None), tools::Board::default(),
                Files { root: root.clone(), listed: listed.clone(), search: false, ctx: 8192, code: true }, vec!["docs/spec.md".into()], false, &cancel, |_, _| {},
                |calls: Vec<Value>| {
                    seen.extend(calls.iter().cloned());
                    let out = Value::Array(calls.iter().map(|c| {
                        let n = c["steps"].as_array().map(|a| a.len()).unwrap_or(0);
                        json!({"call": c["call"], "ok": true, "id": "x1", "ids": (1..=n).map(|i| format!("f{i}")).collect::<Vec<_>>()})
                    }).collect());
                    async move { out }
                }).await.unwrap();
            eprintln!("flowchart in {:?}: {}\n{}\ntext: {}", t.elapsed(), out.edits.join(" | "), serde_json::to_string(&seen).unwrap(), out.text);
            let chart = seen.iter().find(|c| c["op"] == "add_flowchart").expect("it used add_flowchart");
            assert!(chart["steps"].as_array().unwrap().len() >= 4);
            assert_eq!(out.sources, vec!["docs/spec.md".to_string()]);

            // 2. A fact found by searching all files.
            let list: Vec<String> = listed.iter().map(|l| l.rel.clone()).collect();
            let q2 = "How much does the Pro plan cost?";
            let passages = retrieve(&root, q2, 4);
            eprintln!("retrieved: {:?}", passages.iter().map(|p| &p.0).collect::<Vec<_>>());
            let system = chat::system_prompt(&chat::Context {
                project: "projectA", board_title: "Main", board_summary: "The board is empty.", instructions: "", today: "2026-12-15", language: "en",
                mentioned: &[], file_list: &list, passages: &passages, web: &[], web_numbers: &[], memory: &[],
            });
            let found: Vec<String> = passages.iter().map(|p| p.0.clone()).collect();
            let t = Instant::now();
            let out = run(port, chat::build(&system, &[msg(q2)], 8192, None), tools::Board::default(),
                Files { root: root.clone(), listed: listed.clone(), search: true, ctx: 8192, code: true }, found, false, &cancel, |e, p| {
                    if e == "ai-status" { eprintln!("  {p}"); }
                },
                |_calls: Vec<Value>| async { json!([]) }).await.unwrap();
            eprintln!("search in {:?}: sources {:?}\ntext: {}", t.elapsed(), out.sources, out.text);
            assert!(out.text.contains("12"));
            assert!(out.sources.contains(&"notes/pricing.md".to_string()));
            engine.stop();
        });
    }

    /// A request in several parts is finished, not just started.
    /// `cargo test real_agent_finishes -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_agent_finishes_the_whole_request() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let tmp = std::env::temp_dir().join("patoboard-agent-test");
        let server = crate::engine::find(&tmp, &home).expect("a llama-server");
        let want = std::env::var("PATOBOARD_TEST_MODEL").unwrap_or_else(|_| "qwen2.5:7b".into());
        let found = crate::models::find_on_mac(&home);
        let model = found.iter().find(|f| f.name == want).or(found.first()).expect("a model");
        eprintln!("model {}", model.name);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut engine = crate::engine::Engine::default();
            let port = engine.ensure(&server.path, &model.path, 8192, &tmp.join("engine.log")).await.unwrap();
            let summary = crate::summary::summarize(crate::board::STARTER_BOARD, &[]);
            let system = chat::system_prompt(&chat::Context {
                project: "projectA", board_title: "Main", board_summary: &summary, instructions: "", today: "2026-12-15", language: "en",
                mentioned: &[], file_list: &[], passages: &[], web: &[], web_numbers: &[], memory: &[],
            });
            let q = "Add three steps after \"Create first project\": \"Invite team\", \"Pick a template\" and \"Share board\", \
                     each connected to the one before. Then colour \"Share board\" green.";
            let history = vec![crate::project::Message { role: "user".into(), text: q.into(), at: 0, model: None, stopped: false, edits: vec![], sources: vec![], usage: None }];
            let cancel = AtomicBool::new(false);
            let mut n = 0;
            let mut seen: Vec<Value> = Vec::new();
            let t = Instant::now();
            let out = run(port, chat::build(&system, &history, 8192, None), tools::Board::from_xml(crate::board::STARTER_BOARD),
                Files { root: tmp.clone(), listed: Vec::new(), search: false, ctx: 8192, code: true }, Vec::new(), false, &cancel,
                |e, p| if e == "ai-status" && p["state"] == "checking" { eprintln!("  (asked: is it all there?)") },
                |calls: Vec<Value>| {
                    seen.extend(calls.iter().cloned());
                    let out = Value::Array(calls.iter().map(|c| {
                        n += 1;
                        let k = c["steps"].as_array().map(|a| a.len()).unwrap_or(0);
                        json!({"call": c["call"], "ok": true, "id": format!("ai{n}"), "ids": (1..=k).map(|i| format!("ai{n}_{i}")).collect::<Vec<_>>()})
                    }).collect());
                    async move { out }
                }).await.unwrap();
            eprintln!("{:?}\nedits: {:#?}\ntext: {}", t.elapsed(), out.edits, out.text);
            let labels: Vec<String> = seen.iter().flat_map(|c| {
                let mut v: Vec<String> = c["steps"].as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_lowercase()).collect()).unwrap_or_default();
                if let Some(l) = c["label"].as_str() { v.push(l.to_lowercase()); }
                v
            }).collect();
            for want in ["invite team", "pick a template", "share board"] {
                assert!(labels.iter().any(|l| l.contains(want)), "missing {want}: {labels:?}");
            }
            assert!(seen.iter().any(|c| c["op"] == "set_color" && c["color"] == "green"), "did not colour it");
            engine.stop();
        });
    }

    /// Tries any request with any model, to see how it behaves:
    /// `PATOBOARD_Q="…" PATOBOARD_MODEL_PATH=… PATOBOARD_THINK=1 cargo test real_try -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_try() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let tmp = std::env::temp_dir().join("patoboard-agent-test");
        let server = crate::engine::find(&tmp, &home).expect("a llama-server");
        let model = std::path::PathBuf::from(std::env::var("PATOBOARD_MODEL_PATH").expect("PATOBOARD_MODEL_PATH"));
        let q = std::env::var("PATOBOARD_Q").unwrap_or_else(|_| "draw a family tree of humans".into());
        let think = std::env::var("PATOBOARD_THINK").is_ok();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut engine = crate::engine::Engine::default();
            let port = engine.ensure(&server.path, &model, 8192, &tmp.join("engine.log")).await.unwrap();
            // PATOBOARD_WEB=1: the same Wikipedia look-up as the app does first.
            let mut web = Vec::new();
            if std::env::var("PATOBOARD_WEB").is_ok() {
                let c = AtomicBool::new(false);
                let one = [json!({"role": "user", "content": q})];
                let wanted = crate::websearch::asks_to_search(&q) || needs_real_facts(port, &one, &c).await;
                eprintln!("  needs facts: {wanted}");
                if wanted {
                    for h in web_look_up(port, &q, &[], Default::default(), &c, |site, q| eprintln!("  {site}: {q}")).await {
                        eprintln!("  page: {} {}", h.title, h.url);
                        web.push((h.title, h.url, h.text));
                    }
                }
            }
            // PATOBOARD_BOARD=<board file>: ask about that board instead of an empty one.
            let xml = std::env::var("PATOBOARD_BOARD").ok().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            let summary = if xml.is_empty() { "The board is empty.".to_string() } else { crate::summary::summarize(&xml, &[]) };
            if !xml.is_empty() { eprintln!("  board:\n{summary}"); }
            let system = chat::system_prompt(&chat::Context {
                project: "demo-project", board_title: "Main", board_summary: &summary, instructions: "", today: "2026-12-15", language: "en",
                mentioned: &[], file_list: &[], passages: &[], web: &web, web_numbers: &[], memory: &[],
            });
            let history = vec![crate::project::Message { role: "user".into(), text: q.clone(), at: 0, model: None, stopped: false, edits: vec![], sources: vec![], usage: None }];
            let cancel = AtomicBool::new(false);
            let mut n = 0;
            let t = Instant::now();
            let out = run(port, chat::build(&system, &history, 8192, None), tools::Board::from_xml(&xml),
                Files { root: tmp.clone(), listed: Vec::new(), search: false, ctx: 8192, code: true }, Vec::new(), think, &cancel,
                |e, p| if e == "ai-status" { eprintln!("  status {}", p["state"]) },
                |calls: Vec<Value>| {
                    for c in &calls { eprintln!("  CALL {}", c); }
                    let out = Value::Array(calls.iter().map(|c| {
                        n += 1;
                        let k = c["steps"].as_array().map(|a| a.len()).unwrap_or(0);
                        let keys: serde_json::Map<String, Value> = c["nodes"].as_array().into_iter().flatten()
                            .enumerate().map(|(i, nd)| (nd["key"].as_str().unwrap_or("").to_string(), json!(format!("ai{n}_{i}")))).collect();
                        json!({"call": c["call"], "ok": true, "id": format!("ai{n}"), "ids": (1..=k).map(|i| format!("ai{n}_{i}")).collect::<Vec<_>>(), "keys": keys})
                    }).collect());
                    async move { out }
                }).await.unwrap();
            eprintln!("{:?} think={think}\nedits: {:#?}\ntext: {}", t.elapsed(), out.edits, out.text);
            engine.stop();
        });
    }

    /// A vision model reads a picture: `PATOBOARD_MODEL_PATH=… PATOBOARD_MMPROJ=… PATOBOARD_IMAGE=…
    /// cargo test real_vision -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_vision() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let tmp = std::env::temp_dir().join("patoboard-agent-test");
        let server = crate::engine::find(&tmp, &home).expect("a llama-server");
        let model = std::path::PathBuf::from(std::env::var("PATOBOARD_MODEL_PATH").unwrap());
        let mmproj = std::path::PathBuf::from(std::env::var("PATOBOARD_MMPROJ").unwrap());
        let png = std::fs::read(std::env::var("PATOBOARD_IMAGE").unwrap()).unwrap();
        let url = format!("data:image/png;base64,{}", crate::export::encode_base64(&png));
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut engine = crate::engine::Engine::default();
            let t = Instant::now();
            let port = engine.ensure_with(&server.path, &model, Some(&mmproj), 8192, &tmp.join("engine.log")).await.unwrap();
            eprintln!("loaded in {:?}", t.elapsed());
            let messages = vec![
                json!({"role": "system", "content": "You are the AI in Patoboard. Answer briefly."}),
                json!({"role": "user", "content": [
                    {"type": "text", "text": "This is the part of the board I selected. List the steps in order."},
                    {"type": "image_url", "image_url": {"url": url}}
                ]}),
            ];
            let cancel = AtomicBool::new(false);
            let t = Instant::now();
            let a = chat::stream(port, &messages, None, false, &cancel, |_, _| {}).await.unwrap();
            eprintln!("{:?}: {}", t.elapsed(), a.text);
            let low = a.text.to_lowercase();
            assert!(low.contains("sign up") && low.contains("plan") && low.contains("pay"), "{}", a.text);
            engine.stop();
        });
    }
}

/// Real-model scenarios: everyday requests on an empty board and on a sample board, each with
/// a pass check. Slow (a minute or more per scenario):
/// `PATOBOARD_MODEL_PATH=… cargo test real_scenarios -- --ignored --nocapture`
/// (`PATOBOARD_ONLY=3` runs one scenario; `PATOBOARD_THINK=1` lets the model think.)
#[cfg(test)]
mod scenarios {
    use super::*;

    const SAMPLE: &str = r##"<mxfile><diagram name="Main"><mxGraphModel><root>
<mxCell id="0"/><mxCell id="1" parent="0"/>
<mxCell id="s1" value="Customer" style="shape=umlActor;verticalLabelPosition=bottom;html=1;" vertex="1" parent="1"><mxGeometry x="40" y="120" width="40" height="70" as="geometry"/></mxCell>
<mxCell id="s2" value="Place order" style="rounded=1;whiteSpace=wrap;html=1;arcSize=14;" vertex="1" parent="1"><mxGeometry x="140" y="120" width="150" height="60" as="geometry"/></mxCell>
<mxCell id="s3" value="In stock?" style="rhombus;whiteSpace=wrap;html=1;" vertex="1" parent="1"><mxGeometry x="350" y="105" width="140" height="90" as="geometry"/></mxCell>
<mxCell id="s4" value="Orders DB" style="shape=cylinder3;whiteSpace=wrap;html=1;fillColor=#DDF5E6;strokeColor=#2F9E6B;" vertex="1" parent="1"><mxGeometry x="370" y="260" width="80" height="100" as="geometry"/></mxCell>
<mxCell id="s5" value="Ask supplier about delays" style="shape=note;size=16;whiteSpace=wrap;html=1;fillColor=#FFE58A;strokeColor=#E6C34A;" vertex="1" parent="1"><mxGeometry x="560" y="40" width="160" height="120" as="geometry"/></mxCell>
<mxCell id="s6" value="Ship" style="ellipse;whiteSpace=wrap;html=1;fillColor=#DDEBFF;strokeColor=#3B7BD9;" vertex="1" parent="1"><mxGeometry x="560" y="200" width="80" height="80" as="geometry"/></mxCell>
<mxCell id="s7" value="" style="shape=stencil(tZRNb4MwDIbv/AoeX0oT2qVq1aQrKVr7a7FpAkXc29yuG76d+v8v3m5ghZ+/hu8n);strokeColor=#D0393E;fillColor=none;" vertex="1" parent="1"><mxGeometry x="140" y="260" width="160" height="60" as="geometry"/></mxCell>
<mxCell id="e1" edge="1" source="s1" target="s2" parent="1" style="html=1;"/>
<mxCell id="e2" edge="1" source="s2" target="s3" parent="1" style="html=1;"/>
<mxCell id="e3" value="yes" edge="1" source="s3" target="s6" parent="1" style="html=1;"/>
<mxCell id="e4" edge="1" source="s3" target="s4" parent="1" style="dashed=1;endArrow=none;html=1;"/>
</root></mxGraphModel></diagram></mxfile>"##;

    struct Case {
        name: &'static str,
        board: &'static str,
        ask: &'static str,
        check: fn(&[Value], &str) -> Result<(), String>,
    }

    fn ops<'a>(calls: &'a [Value], op: &str) -> Vec<&'a Value> {
        calls.iter().filter(|c| c["op"] == op).collect()
    }
    /// Every label the calls would write (shapes of diagrams and flowcharts, new shapes).
    fn labels(calls: &[Value]) -> Vec<String> {
        let mut out = Vec::new();
        for c in calls {
            for n in c["nodes"].as_array().into_iter().flatten() {
                out.push(n["label"].as_str().unwrap_or("").to_string());
            }
            for st in c["steps"].as_array().into_iter().flatten() {
                out.push(st.as_str().unwrap_or("").to_string());
            }
            if c["op"] == "add_shape" || c["op"] == "insert_step" {
                out.push(c["label"].as_str().unwrap_or("").to_string());
            }
        }
        out
    }
    fn drawn(calls: &[Value], min: usize) -> Result<Vec<String>, String> {
        let l = labels(calls);
        if l.len() < min {
            return Err(format!("only {} shapes drawn (want {min}+)", l.len()));
        }
        if let Some(long) = l.iter().find(|x| x.split_whitespace().count() > 8) {
            return Err(format!("a label is a sentence, not a step: {long:?}"));
        }
        let distinct: std::collections::HashSet<String> = l.iter().map(|x| x.trim().to_lowercase()).collect();
        if distinct.len() * 4 < l.len() * 3 {
            return Err(format!("labels repeat: {l:?}"));
        }
        Ok(l)
    }
    /// Nothing recoloured or reshaped that the request didn't ask for.
    fn nothing_extra(calls: &[Value]) -> Result<(), String> {
        match calls.iter().find(|c| c["op"] == "set_color" || c["op"] == "set_kind") {
            Some(c) => Err(format!("changed what wasn't asked: {}", c["step"])),
            None => Ok(()),
        }
    }
    fn no_edits(calls: &[Value], text: &str) -> Result<(), String> {
        if !calls.is_empty() {
            return Err(format!("changed the board for a question: {} calls", calls.len()));
        }
        if text.trim().len() < 20 {
            return Err("answer too short".into());
        }
        Ok(())
    }
    fn mentions(text: &str, words: &[&str]) -> Result<(), String> {
        let low = text.to_lowercase();
        match words.iter().find(|w| !low.contains(&w.to_lowercase())) {
            Some(w) => Err(format!("answer doesn't mention {w:?}")),
            None => Ok(()),
        }
    }

    fn cases() -> Vec<Case> {
        vec![
            Case { name: "bitcoin flowchart", board: "", ask: "design a flowchart of how bitcoin works", check: |c, _| {
                let l = drawn(c, 6)?.join(" | ").to_lowercase();
                // A process (transactions, miners, blocks), not a history lesson.
                for w in ["transaction", "block"] {
                    if !l.contains(w) { return Err(format!("no {w:?} step: {l}")); }
                }
                if l.contains("satoshi") || l.contains("2008") { return Err(format!("history instead of a process: {l}")); }
                if !["sign", "broadcast", "wallet", "verif", "mine"].iter().any(|w| l.contains(w)) { return Err(format!("no mechanism (signing, broadcasting, verifying, mining): {l}")); }
                let kinds: std::collections::HashSet<String> = c.iter().flat_map(|x| x["nodes"].as_array().cloned().unwrap_or_default()).map(|n| n["kind"].as_str().unwrap_or("").to_string()).collect();
                let _ = kinds; // a straight process may be all plain steps
                // Sending or signing comes before the block is made.
                let at = |w: &str| labels(c).iter().position(|x| x.to_lowercase().contains(w));
                let first_send = [at("send"), at("sign"), at("broadcast")].into_iter().flatten().min();
                if let (Some(s), Some(b)) = (first_send, at("block")) { if s > b { return Err(format!("out of order (a block before sending): {l}")); } }
                Ok(())
            }},
            Case { name: "shapes fit their meaning", board: "", ask: "draw how a web page loads: the user, the browser, the web server and the database", check: |c, _| {
                drawn(c, 4)?;
                let kinds: Vec<String> = c.iter().flat_map(|x| x["nodes"].as_array().cloned().unwrap_or_default()).map(|n| n["kind"].as_str().unwrap_or("").to_string()).collect();
                if !kinds.iter().any(|k| k == "cylinder") { return Err(format!("the database isn't a cylinder: {kinds:?}")); }
                if !kinds.iter().any(|k| k == "person") { return Err(format!("the user isn't a person: {kinds:?}")); }
                Ok(())
            }},
            Case { name: "login flow with a decision", board: "", ask: "draw a login flow, with a decision when the password is wrong", check: |c, _| {
                drawn(c, 4)?;
                let decision = c.iter().any(|x| x["nodes"].as_array().into_iter().flatten().any(|n| n["kind"] == "decision") || (x["op"] == "add_shape" && x["kind"] == "decision"));
                if !decision { return Err("no decision diamond drawn as one".into()); }
                nothing_extra(c)
            }},
            Case { name: "mind map", board: "", ask: "make a mind map for planning a wedding", check: |c, _| {
                drawn(c, 6)?;
                if ops(c, "add_diagram").is_empty() { return Err("not drawn as one diagram".into()); }
                Ok(())
            }},
            Case { name: "arabic steps", board: "", ask: "ارسم مخططًا لخطوات تحضير القهوة", check: |c, t| {
                let l = drawn(c, 4)?;
                let arabic = l.iter().filter(|s| s.chars().any(|ch| ('\u{0600}'..='\u{06FF}').contains(&ch))).count();
                if arabic * 2 < l.len() { return Err(format!("labels not in Arabic: {l:?}")); }
                if l.iter().any(|x| x.contains("شاي")) { return Err(format!("tea in a coffee recipe: {l:?}")); }
                if l.iter().any(|x| x.chars().any(|ch| ch.is_alphabetic() && !('\u{0600}'..='\u{06FF}').contains(&ch))) { return Err(format!("labels mix scripts: {l:?}")); }
                if !t.chars().any(|ch| ('\u{0600}'..='\u{06FF}').contains(&ch)) { return Err("answered in English".into()); }
                Ok(())
            }},
            Case { name: "what's missing (question)", board: SAMPLE, ask: "What is missing in this flow?", check: |c, t| {
                no_edits(c, t)?;
                if repeats_question(t, "What is missing in this flow?") { return Err("repeated the question".into()); }
                Ok(())
            }},
            Case { name: "count and colours (question)", board: SAMPLE, ask: "How many shapes are on the board, and which one is blue?", check: |c, t| {
                no_edits(c, t)?;
                mentions(t, &["7", "ship"])
            }},
            Case { name: "summarize (question)", board: SAMPLE, ask: "Summarize this board in two sentences", check: |c, t| {
                no_edits(c, t)?;
                mentions(t, &["order"])
            }},
            Case { name: "rename", board: SAMPLE, ask: "Rename Place order to Checkout", check: |c, _| {
                let r = ops(c, "update_label");
                if r.len() != 1 || r[0]["id"] != "s2" || r[0]["text"] != "Checkout" { return Err(format!("{c:?}")); }
                Ok(())
            }},
            Case { name: "recolour and reshape", board: SAMPLE, ask: "Colour the database orange and turn Ship into a hexagon", check: |c, _| {
                if !ops(c, "set_color").iter().any(|x| x["id"] == "s4" && x["color"] == "orange") { return Err("database not orange".into()); }
                if !ops(c, "set_kind").iter().any(|x| x["id"] == "s6" && x["kind"] == "hexagon") { return Err("Ship not a hexagon".into()); }
                Ok(())
            }},
            Case { name: "extend the flow", board: SAMPLE, ask: "Add a step called Deliver after Ship and connect them", check: |c, _| {
                let added = labels(c).iter().any(|l| l.eq_ignore_ascii_case("deliver"));
                if !added { return Err("no Deliver shape".into()); }
                if labels(c).iter().any(|l| l.eq_ignore_ascii_case("ship")) { return Err("drew Ship again".into()); }
                let joined = c.iter().any(|x| (x["op"] == "connect" && (x["from"] == "s6")) || (x["op"] == "add_shape" && x["near"] == "s6") || x["near"] == "s6");
                if !joined { return Err(format!("Deliver not tied to Ship: {c:?}")); }
                Ok(())
            }},
            Case { name: "delete by kind", board: SAMPLE, ask: "Delete the sticky note", check: |c, _| {
                let d = ops(c, "delete");
                if d.len() != 1 || d[0]["id"] != "s5" { return Err(format!("{c:?}")); }
                Ok(())
            }},
            Case { name: "no duplicate redraw", board: SAMPLE, ask: "Add a Cancel order step from the decision when it's out of stock", check: |c, _| {
                let l = labels(c);
                if l.iter().any(|x| x.eq_ignore_ascii_case("place order") || x.eq_ignore_ascii_case("in stock?")) { return Err(format!("redrew existing shapes: {l:?}")); }
                if !l.iter().any(|x| x.to_lowercase().contains("cancel")) { return Err("no Cancel step".into()); }
                nothing_extra(c)
            }},
        ]
    }

    #[test]
    #[ignore]
    fn real_scenarios() {
        run_cases(cases().into_iter().map(|c| (c, String::new())).collect());
    }

    /// Hard ones: architecture, ER and UML diagrams, flowchart symbols, timelines and restyling. `PATOBOARD_MODEL_PATH=… cargo test real_hard -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_hard_scenarios() {
        run_cases(hard_cases());
    }

    fn kinds_of(calls: &[Value]) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for c in calls {
            for n in c["nodes"].as_array().into_iter().flatten() {
                out.push((n["label"].as_str().unwrap_or("").to_lowercase(), n["kind"].as_str().unwrap_or("").to_string()));
            }
            if c["op"] == "add_shape" || c["op"] == "insert_step" {
                out.push((c["label"].as_str().unwrap_or("").to_lowercase(), c["kind"].as_str().unwrap_or("").to_string()));
            }
        }
        out
    }
    /// The kind of the shape whose label has one of these words.
    fn kind_with(calls: &[Value], words: &[&str]) -> Option<String> {
        kinds_of(calls).into_iter().find(|(l, _)| words.iter().any(|w| l.contains(w))).map(|(_, k)| k)
    }
    fn expect_kind(calls: &[Value], words: &[&str], ok: &[&str]) -> Result<(), String> {
        match kind_with(calls, words) {
            None => Err(format!("no shape for {words:?}")),
            Some(k) if ok.contains(&k.as_str()) => Ok(()),
            Some(k) => Err(format!("{words:?} drawn as {k}, want one of {ok:?}")),
        }
    }
    /// The arrow styles used (connect and diagram arrows).
    fn arrow_styles(calls: &[Value]) -> Vec<String> {
        let mut out = Vec::new();
        for c in calls {
            for a in c["arrows"].as_array().into_iter().flatten() {
                out.push(a["style"].as_str().unwrap_or("flow").to_string());
            }
            if c["op"] == "connect" {
                out.push(c["style"].as_str().unwrap_or("flow").to_string());
            }
        }
        out
    }
    fn hard_cases() -> Vec<(Case, String)> {
        vec![
            (Case { name: "microservices architecture", board: "", ask: "Draw the architecture of a food delivery app: a mobile app and a web app talk to an API gateway. Behind the gateway are the auth, orders, payments and notifications services. Orders and payments each have their own database. Orders publishes events to a message queue that notifications reads from. Payments calls Stripe over the internet.", check: |c, _| {
                drawn(c, 10)?;
                let dbs = kinds_of(c).iter().filter(|(l, k)| (l.contains("database") || l.contains("db")) && k == "cylinder").count();
                if dbs < 2 { return Err(format!("{dbs} databases as cylinders (want 2): {:?}", kinds_of(c))); }
                expect_kind(c, &["queue", "event"], &["data_store", "cylinder"])?;
                expect_kind(c, &["stripe"], &["cloud", "cube", "rectangle"])?;
                let styles = arrow_styles(c);
                if styles.len() < 9 { return Err(format!("only {} arrows", styles.len())); }
                nothing_extra(c)
            }}, String::new()),
            (Case { name: "library ER diagram", board: "", ask: "Draw the database design for a library as an entity-relationship diagram: tables for members, books, authors and loans. A member has many loans, a book has many loans, and books and authors are many-to-many.", check: |c, _| {
                let l = drawn(c, 4)?;
                if l.len() > 5 { return Err(format!("extra tables: {l:?}")); }
                // No table joined to nothing.
                let all_ends: Vec<String> = c.iter().flat_map(|x| x["arrows"].as_array().cloned().unwrap_or_default())
                    .flat_map(|a| [a["from"]["key"].as_str().unwrap_or("").to_string(), a["to"]["key"].as_str().unwrap_or("").to_string()]).collect();
                if let Some(n) = c.iter().flat_map(|x| x["nodes"].as_array().cloned().unwrap_or_default()).find(|n| !all_ends.contains(&n["key"].as_str().unwrap_or("").to_string())) {
                    return Err(format!("a table joined to nothing: {}", n["label"]));
                }
                // Every table takes part in a relationship.
                let ends: Vec<String> = c.iter().flat_map(|x| x["arrows"].as_array().cloned().unwrap_or_default())
                    .flat_map(|a| [a["from"]["key"].as_str().unwrap_or("").to_lowercase(), a["to"]["key"].as_str().unwrap_or("").to_lowercase()]).collect();
                let keys: Vec<(String, String)> = c.iter().flat_map(|x| x["nodes"].as_array().cloned().unwrap_or_default())
                    .map(|n| (n["key"].as_str().unwrap_or("").to_lowercase(), n["label"].as_str().unwrap_or("").to_lowercase())).collect();
                for t in ["member", "book", "author", "loan"] {
                    let Some((k, _)) = keys.iter().find(|(_, lab)| lab.contains(t)) else { return Err(format!("no {t} table")); };
                    if !ends.contains(k) { return Err(format!("the {t} table has no relationship")); }
                }
                let s = arrow_styles(c);
                let one_many = s.iter().filter(|x| *x == "one-to-many").count();
                if one_many < 2 { return Err(format!("relations not drawn as one-to-many: {s:?}")); }
                if !s.iter().any(|x| x == "many-to-many") && one_many < 4 { return Err(format!("books–authors not many-to-many: {s:?}")); }
                Ok(())
            }}, String::new()),
            (Case { name: "flowchart symbols", board: "", ask: "Make a proper flowchart with the standard symbols for processing an online order: start; the customer types in the shipping details; check if the item is in stock - if not, wait for restock and check again; charge the card (this payment process is documented separately); print the invoice and the packing slips; end.", check: |c, _| {
                drawn(c, 6)?;
                expect_kind(c, &["shipping", "details"], &["manual_input", "parallelogram"])?;
                expect_kind(c, &["stock?", "in stock"], &["decision"])?;
                expect_kind(c, &["wait", "restock"], &["delay"])?;
                expect_kind(c, &["charge", "payment"], &["subprocess"])?;
                expect_kind(c, &["invoice", "slip"], &["multi_document", "document"])?;
                Ok(())
            }}, String::new()),
            (Case { name: "UML inheritance and composition", board: "", ask: "Draw a UML class diagram: Vehicle is the base class; Car, Truck and Motorcycle are kinds of Vehicle. A Car has an Engine and has Wheels.", check: |c, _| {
                drawn(c, 6)?;
                let s = arrow_styles(c);
                if s.iter().filter(|x| *x == "inherits").count() < 3 { return Err(format!("not 3 inheritance arrows: {s:?}")); }
                if !s.iter().any(|x| x == "contains") { return Err(format!("no composition (contains) arrow: {s:?}")); }
                Ok(())
            }}, String::new()),
            (Case { name: "roadmap timeline", board: "", ask: "Draw our 2027 product roadmap as a left-to-right timeline of stages: Q1 research, Q2 private beta, Q3 public launch, Q4 scale to Europe.", check: |c, _| {
                let l = drawn(c, 4)?;
                let steps = kinds_of(c).iter().filter(|(_, k)| k == "step" || k == "block_arrow").count();
                if steps < 3 { return Err(format!("stages not drawn as timeline steps (chevrons): {:?}", kinds_of(c))); }
                let at = |w: &str| l.iter().position(|x| x.to_lowercase().contains(w));
                if let (Some(a), Some(b)) = (at("research"), at("launch")) { if a > b { return Err("out of order".into()); } }
                Ok(())
            }}, String::new()),
            (Case { name: "Arabic clinic architecture", board: "", ask: "ارسم بنية نظام حجز مواعيد لعيادة: المريض يستخدم تطبيق الجوال، والتطبيق يتصل بخادم الحجز، والخادم يحفظ المواعيد في قاعدة بيانات ويرسل رسائل تذكير عبر خدمة الرسائل النصية في السحابة", check: |c, _| {
                let l = drawn(c, 4)?;
                if l.iter().any(|x| x.chars().any(|ch| ch.is_ascii_alphabetic())) { return Err(format!("English labels: {l:?}")); }
                expect_kind(c, &["المريض"], &["person"])?;
                // The database: "قاعدة البيانات", or named after what it keeps ("المواعيد").
                if !kinds_of(c).iter().any(|(_, k)| k == "cylinder") { return Err(format!("no database cylinder: {:?}", kinds_of(c))); }
                expect_kind(c, &["الرسائل", "رسائل"], &["cloud", "cube", "rounded", "rectangle"])?;
                Ok(())
            }}, String::new()),
            (Case { name: "restyle: hand-drawn, red thick dashed database", board: SAMPLE, ask: "Make the whole board look like a hand-drawn sketch, and give the database a red, thick, dashed border.", check: |c, _| {
                let st = ops(c, "style_shapes");
                if !st.iter().any(|x| x["style"]["hand_drawn"] == true && x["scope"] == "all") { return Err(format!("not hand-drawn everywhere: {st:?}")); }
                let db = st.iter().find(|x| x["ids"].as_array().is_some_and(|a| a.iter().any(|i| i == "s4"))).ok_or("database not restyled")?;
                if db["style"]["line_style"] != "dashed" { return Err(format!("not dashed: {}", db["style"])); }
                if db["style"]["line_width"].as_f64().unwrap_or(0.0) < 2.0 { return Err(format!("not thick: {}", db["style"])); }
                if db["style"]["line"] != "red" && !db["style"]["line"].as_str().is_some_and(|x| x.starts_with('#')) { return Err(format!("border not red: {}", db["style"])); }
                Ok(())
            }}, String::new()),
            (Case { name: "a plain addition changes no style", board: SAMPLE, ask: "Add a Refunds step after Ship.", check: |c, _| {
                if let Some(x) = c.iter().find(|x| ["style_shapes", "set_color", "set_kind"].contains(&x["op"].as_str().unwrap_or(""))) {
                    return Err(format!("restyled what wasn't asked: {}", x["step"]));
                }
                if !labels(c).iter().any(|l| l.to_lowercase().contains("refund")) { return Err("no Refunds step".into()); }
                Ok(())
            }}, String::new()),
        ]
    }

    fn run_cases(list: Vec<(Case, String)>) {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let tmp = std::env::temp_dir().join("patoboard-scenarios");
        let server = crate::engine::find(&tmp, &home).expect("a llama-server");
        let model = std::path::PathBuf::from(std::env::var("PATOBOARD_MODEL_PATH").expect("PATOBOARD_MODEL_PATH"));
        // PATOBOARD_ONLY=3 or 3,6,8: just those scenarios.
        let only: Option<Vec<usize>> = std::env::var("PATOBOARD_ONLY").ok().map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect());
        let think = std::env::var("PATOBOARD_THINK").is_ok();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut failed = Vec::new();
        rt.block_on(async {
            let mut engine = crate::engine::Engine::default();
            // PATOBOARD_PORT: an engine already running the model (no second copy in memory).
            let port = match std::env::var("PATOBOARD_PORT").ok().and_then(|p| p.parse().ok()) {
                Some(p) => p,
                None => engine.ensure(&server.path, &model, 8192, &tmp.join("engine.log")).await.unwrap(),
            };
            for (n, (case, instructions)) in list.into_iter().enumerate() {
                if only.as_ref().is_some_and(|o| !o.contains(&(n + 1))) { continue; }
                let summary = if case.board.is_empty() { "The board is empty.".to_string() } else { crate::summary::summarize(case.board, &[]) };
                let arabic = case.ask.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
                let system = chat::system_prompt(&chat::Context {
                    project: "demo-project", board_title: "Main", board_summary: &summary, instructions: &instructions, today: "2026-12-16",
                    language: if arabic { "ar" } else { "en" }, mentioned: &[], file_list: &[], passages: &[], web: &[], web_numbers: &[], memory: &[],
                });
                let history = vec![crate::project::Message { role: "user".into(), text: case.ask.into(), at: 0, model: None, stopped: false, edits: vec![], sources: vec![], usage: None }];
                let cancel = AtomicBool::new(false);
                let mut seen: Vec<Value> = Vec::new();
                let mut k = 0;
                let t = Instant::now();
                let out = run(port, chat::build(&system, &history, 8192, None), tools::Board::from_xml(case.board),
                    Files { root: tmp.clone(), listed: Vec::new(), search: false, ctx: 8192, code: true }, Vec::new(), think, &cancel, |_, _| {},
                    |calls: Vec<Value>| {
                        seen.extend(calls.iter().cloned());
                        let res = Value::Array(calls.iter().map(|c| {
                            k += 1;
                            let steps = c["steps"].as_array().map(|a| a.len()).unwrap_or(0);
                            let keys: serde_json::Map<String, Value> = c["nodes"].as_array().into_iter().flatten().enumerate()
                                .map(|(i, nd)| (nd["key"].as_str().unwrap_or("").to_string(), json!(format!("new{k}_{i}")))).collect();
                            json!({"call": c["call"], "ok": true, "id": format!("new{k}"), "ids": (1..=steps).map(|i| format!("new{k}_{i}")).collect::<Vec<_>>(), "keys": keys})
                        }).collect());
                        async move { res }
                    }).await;
                let (verdict, text) = match out {
                    Ok(o) => ((case.check)(&seen, &o.text), o.text),
                    Err(e) => (Err(format!("error: {e}")), String::new()),
                };
                eprintln!("\n#{} {} — {:.0}s — {}", n + 1, case.name, t.elapsed().as_secs_f32(), match &verdict { Ok(()) => "PASS".to_string(), Err(e) => format!("FAIL: {e}") });
                for c in &seen { eprintln!("    {}", c["step"].as_str().unwrap_or("?")); }
                eprintln!("    labels: {:?}", labels(&seen));
                let kinds: Vec<String> = seen.iter().flat_map(|x| x["nodes"].as_array().cloned().unwrap_or_default())
                    .map(|n| format!("{}={}", n["label"].as_str().unwrap_or(""), n["kind"].as_str().unwrap_or("?"))).collect();
                if !kinds.is_empty() { eprintln!("    kinds: {kinds:?}"); }
                eprintln!("    answer: {}", text.replace('\n', " ").chars().take(300).collect::<String>());
                if verdict.is_err() { failed.push(case.name); }
                // PATOBOARD_DUMP=<folder>: the calls of each scenario, to replay on a real board.
                if let Ok(dir) = std::env::var("PATOBOARD_DUMP") {
                    let _ = std::fs::create_dir_all(&dir);
                    let file = std::path::Path::new(&dir).join(format!("{:02}.json", n + 1));
                    let _ = std::fs::write(file, json!({"name": case.name, "ask": case.ask, "board": case.board,
                        "pass": verdict.is_ok(), "calls": seen}).to_string());
                }
            }
            engine.stop();
        });
        eprintln!("\nFailed: {failed:?}");
    }
}
/// The look-up alone, without the model's "does it need facts?" decision:
/// `PATOBOARD_MODEL_PATH=… PATOBOARD_Q="Quand la tour Eiffel…" cargo test real_look_up -- --ignored --nocapture`.
#[cfg(test)]
mod look_up_tests {
    #[test]
    #[ignore]
    fn real_look_up() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let tmp = std::env::temp_dir().join("patoboard-agent-test");
        let server = crate::engine::find(&tmp, &home).expect("a llama-server");
        let model = std::path::PathBuf::from(std::env::var("PATOBOARD_MODEL_PATH").unwrap());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut engine = crate::engine::Engine::default();
            let port = engine.ensure(&server.path, &model, 8192, &tmp.join("engine.log")).await.unwrap();
            let c = std::sync::atomic::AtomicBool::new(false);
            let q = std::env::var("PATOBOARD_Q").unwrap();
            for h in super::web_look_up(port, &q, &[], Default::default(), &c, |s, q| eprintln!("  {s}: {q}")).await { eprintln!("  HIT {} {} {}", h.title, h.url, h.text.len()); }
            engine.stop();
        });
    }
}
