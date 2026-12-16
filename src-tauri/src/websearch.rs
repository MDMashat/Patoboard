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

/// How much of each page the AI gets.
const PAGE_CHARS: usize = 2500;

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
