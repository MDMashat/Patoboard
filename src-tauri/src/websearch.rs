//! Looking facts up for the AI on Wikipedia (Arabic or English). Off unless you turn it on in
//! Settings; when on, only the search words and the page names leave the Mac, and every page
//! used is shown under the answer.
//!
//! Wikipedia has an open API that allows this kind of use (with a User-Agent that names the
//! app, see `web::client`). General web search engines either need an API key or forbid
//! automated use, so they are not used.

use serde_json::Value;

/// A page found for a question: its title, address and text (cut to fit).
#[derive(Clone, Debug)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub text: String,
    /// What its reference says (authors, journal…).
    pub cite: crate::project::Ref,
}

/// Which sources may be searched (Settings → Answers): all of them unless turned off.
#[derive(Clone, Copy, Debug)]
pub struct Sources {
    pub wikipedia: bool,
    pub wikidata: bool,
    pub pubmed: bool,
    pub openalex: bool,
}

impl Default for Sources {
    fn default() -> Self {
        Self { wikipedia: true, wikidata: true, pubmed: true, openalex: true }
    }
}

/// How much of each page the AI gets.
const PAGE_CHARS: usize = 2500;

/// The language of a question, as a Wikipedia language code ("ar", "fr", "zh"…), so the
/// Wikipedia in that language is searched as well as English. Told by its writing system, and for
/// Latin-script languages by their most common small words; "en" when unsure.
pub fn language_of(text: &str) -> &'static str {
    let mut counts: std::collections::HashMap<&'static str, usize> = std::collections::HashMap::new();
    for c in text.chars() {
        let lang = match c as u32 {
            0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => "ar",
            0x0590..=0x05FF => "he",
            0x0400..=0x04FF => "ru",
            0x0370..=0x03FF => "el",
            0x0900..=0x097F => "hi",
            0x0E00..=0x0E7F => "th",
            0x3040..=0x30FF => "ja",
            0xAC00..=0xD7AF | 0x1100..=0x11FF => "ko",
            0x4E00..=0x9FFF => "zh",
            _ => continue,
        };
        *counts.entry(lang).or_default() += 1;
    }
    // Japanese mixes kana with Chinese characters: any kana means Japanese.
    if counts.contains_key("ja") {
        return "ja";
    }
    if let Some((lang, _)) = counts.into_iter().max_by_key(|(_, n)| *n) {
        return lang;
    }
    // Latin script: the language whose common words appear most (at least two of them).
    const WORDS: &[(&str, &[&str])] = &[
        ("fr", &["le", "la", "les", "des", "est", "une", "pour", "dans", "qui", "que", "avec", "sur", "pas", "comment", "pourquoi", "quel", "quelle", "et", "été", "elle", "il", "du", "au", "quand", "où", "sont", "ont"]),
        ("es", &["el", "los", "las", "una", "por", "para", "con", "qué", "cómo", "es", "del", "que", "se", "porque", "cuál", "y", "cuándo", "dónde", "fue", "son"]),
        ("de", &["der", "die", "das", "und", "ist", "nicht", "wie", "ein", "eine", "mit", "für", "was", "warum", "wer", "auf"]),
        ("pt", &["os", "uma", "para", "com", "não", "como", "que", "é", "do", "da", "por", "quem", "qual", "porque"]),
        ("it", &["il", "lo", "gli", "una", "per", "con", "che", "è", "come", "perché", "del", "della", "chi", "quale"]),
        ("tr", &["ve", "bir", "bu", "için", "ile", "nedir", "nasıl", "neden", "kim", "ne", "değil", "mi"]),
        ("id", &["yang", "dan", "di", "ini", "itu", "dengan", "untuk", "apa", "bagaimana", "mengapa", "siapa", "adalah"]),
        ("nl", &["de", "het", "een", "en", "van", "is", "niet", "hoe", "wat", "waarom", "wie", "voor"]),
    ];
    let words: Vec<String> = text.to_lowercase().split(|c: char| !c.is_alphanumeric()).map(String::from).collect();
    // ("a" is left out: it is a word in French, Spanish and Italian too.)
    let english = ["the", "and", "is", "of", "what", "how", "why", "who", "for", "with", "in", "was", "were", "when", "where", "does"];
    let en = words.iter().filter(|w| english.contains(&w.as_str())).count();
    WORDS
        .iter()
        .map(|(lang, list)| (*lang, words.iter().filter(|w| list.contains(&w.as_str())).count()))
        .filter(|(_, n)| *n >= 2 && *n > en)
        .max_by_key(|(_, n)| *n)
        .map(|(lang, _)| lang)
        .unwrap_or("en")
}

/// A language's name in English, for the model ("fr" → "French").
pub fn language_name(code: &str) -> &'static str {
    match code {
        "ar" => "Arabic", "he" => "Hebrew", "ru" => "Russian", "el" => "Greek", "hi" => "Hindi", "th" => "Thai",
        "ja" => "Japanese", "ko" => "Korean", "zh" => "Chinese", "fr" => "French", "es" => "Spanish", "de" => "German",
        "pt" => "Portuguese", "it" => "Italian", "tr" => "Turkish", "id" => "Indonesian", "nl" => "Dutch",
        _ => "English",
    }
}

/// The titles Wikipedia finds for a query (best first by its ranking, which is rough).
pub async fn titles(query: &str, lang: &str) -> Vec<String> {
    let Ok(client) = crate::web::client(12) else { return Vec::new() };
    let api = format!("https://{lang}.wikipedia.org/w/api.php");
    let found: Option<Value> = async {
        client
            .get(&api)
            .query(&[("action", "query"), ("list", "search"), ("srsearch", query), ("srlimit", "8"), ("format", "json"), ("utf8", "1")])
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()
    }
    .await;
    found.map(|f| search_titles(&f)).unwrap_or_default()
}

/// The text of these pages (cut to fit), with their addresses.
pub async fn pages(titles: &[String], lang: &str) -> Vec<Hit> {
    let Ok(client) = crate::web::client(12) else { return Vec::new() };
    let api = format!("https://{lang}.wikipedia.org/w/api.php");
    let mut hits = Vec::new();
    for title in titles {
        let page: Option<Value> = async {
            client
                .get(&api)
                .query(&[("action", "query"), ("prop", "extracts"), ("explaintext", "1"), ("redirects", "1"), ("titles", title.as_str()), ("format", "json"), ("utf8", "1")])
                .send()
                .await
                .ok()?
                .json()
                .await
                .ok()
        }
        .await;
        let Some(text) = page.as_ref().and_then(extract_text) else { continue };
        let url = reqwest::Url::parse(&format!("https://{lang}.wikipedia.org/wiki/{}", title.replace(' ', "_")))
            .map(|u| u.to_string())
            .unwrap_or_default();
        let cite = crate::project::Ref {
            url: url.clone(),
            title: title.clone(),
            kind: "wikipedia".into(),
            venue: if lang == "ar" { "ويكيبيديا، الموسوعة الحرة" } else { "Wikipedia, The Free Encyclopedia" }.into(),
            at: crate::util::now_ms(),
            ..Default::default()
        };
        hits.push(Hit { title: title.clone(), url, text: crate::index::cut(&clean(&text), PAGE_CHARS), cite });
    }
    hits
}

/// The page titles of a `list=search` answer, best first.
fn search_titles(v: &Value) -> Vec<String> {
    v["query"]["search"]
        .as_array()
        .map(|a| a.iter().filter_map(|r| r["title"].as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// The plain text of a `prop=extracts` answer.
fn extract_text(v: &Value) -> Option<String> {
    let pages = v["query"]["pages"].as_object()?;
    pages.values().find_map(|p| p["extract"].as_str().filter(|t| !t.trim().is_empty()).map(String::from))
}

/// Section headings ("== Early life ==") become plain lines; empty lines are squeezed.
fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut blank = false;
    for line in text.lines() {
        let l = line.trim().trim_matches('=').trim();
        if l.is_empty() {
            if !blank && !out.is_empty() {
                out.push('\n');
            }
            blank = true;
            continue;
        }
        blank = false;
        out.push_str(l);
        out.push('\n');
    }
    out.trim().to_string()
}

/// Whether a message asks to look something up ("search", "latest", "ابحث"…).
pub fn asks_to_search(text: &str) -> bool {
    let t = text.to_lowercase();
    ["search", "look up", "lookup", "google", "wikipedia", "on the web", "online", "latest", "who is", "who was", "when did", "when was",
     // "متى" alone is too wide ("ومتى يحتاج المريض…" asks about the board): only dates of events.
     "ابحث", "بحث", "ويكيبيديا", "من هو", "من هي", "متى ولد", "متى توفي", "متى تأسس", "متى حدث", "متى بدأ", "متى انتهى", "متى كان",
     "الإنترنت", "الانترنت"]
        .iter()
        .any(|k| t.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_wikipedia_answers() {
        let found = json!({"query": {"search": [{"title": "House of Saud", "snippet": "…"}, {"title": "Ibn Saud"}]}});
        assert_eq!(search_titles(&found), ["House of Saud", "Ibn Saud"]);
        let page = json!({"query": {"pages": {"123": {"title": "Ibn Saud", "extract": "Abdulaziz ibn Saud was…\n\n\n== Early life ==\nBorn in Riyadh."}}}});
        let text = extract_text(&page).unwrap();
        assert_eq!(clean(&text), "Abdulaziz ibn Saud was…\n\nEarly life\nBorn in Riyadh.");
        assert!(extract_text(&json!({"query": {"pages": {"-1": {"missing": ""}}}})).is_none());
    }

    #[test]
    fn tells_the_question_language() {
        assert_eq!(language_of("How does Bitcoin mining work?"), "en");
        assert_eq!(language_of("ما هي عاصمة اليابان؟"), "ar");
        assert_eq!(language_of("Comment fonctionne la photosynthèse dans les plantes ?"), "fr");
        assert_eq!(language_of("¿Cómo funciona el sistema solar y por qué gira?"), "es");
        assert_eq!(language_of("Wie funktioniert die Photosynthese und was ist das?"), "de");
        assert_eq!(language_of("Как работает фотосинтез?"), "ru");
        assert_eq!(language_of("光合作用是如何运作的"), "zh");
        assert_eq!(language_of("光合成はどのように機能しますか"), "ja");
        assert_eq!(language_of("Draw a flowchart of la vie en rose"), "en", "a foreign phrase in English stays English");
        assert_eq!(language_of("Quand la tour Eiffel a-t-elle été construite et qui l'a conçue ?"), "fr");
        assert_eq!(language_of("When was the Eiffel Tower built and how tall is it?"), "en");
        assert_eq!(language_name("fr"), "French");
    }

    #[test]
    fn notices_search_requests() {
        assert!(!asks_to_search("اشرح لي خطوات المخطط على اللوحة، ومتى يحتاج المريض إلى دواء إضافي."));
        assert!(asks_to_search("متى ولد الملك عبدالعزيز؟"));
        assert!(asks_to_search("Search the web for the founders of Patagonia"));
        assert!(asks_to_search("ابحث عن تاريخ تأسيس الرياض"));
        assert!(!asks_to_search("Add a step after verify email"));
    }

    /// Asks the real Wikipedia: `cargo test real_wikipedia -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_wikipedia() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for (q, lang) in [("Descendants of Ibn Saud", "en"), ("عبد العزيز آل سعود", "ar")] {
            let t = rt.block_on(titles(q, lang));
            eprintln!("{t:?}");
            let hits = rt.block_on(pages(&t[..1], lang));
            for h in &hits {
                eprintln!("{} — {}\n{}\n", h.title, h.url, crate::index::cut(&h.text, 200));
            }
            assert!(!hits.is_empty(), "{q}");
        }
    }
}
