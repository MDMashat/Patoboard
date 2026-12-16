//! Looking facts up in trusted research sources, next to Wikipedia: PubMed (the US National
//! Library of Medicine's index of medical journals) for health questions, and OpenAlex (an open
//! index of peer-reviewed journal articles) for research questions. Both have free official APIs
//! meant for this kind of use. Only the search words leave the computer.
//!
//! Each article comes with its abstract (what the AI reads) and what an IEEE reference needs.

use serde_json::Value;

use crate::project::Ref;
use crate::websearch::Hit;

/// How much of each abstract the AI gets.
const ABSTRACT_CHARS: usize = 1800;
const EUTILS: &str = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils";

/// Which trusted sources fit a question, besides Wikipedia.
#[derive(Debug, Default, PartialEq)]
pub struct Fit {
    pub medical: bool,
    pub research: bool,
}

/// Health and medicine words (English and Arabic).
const MEDICAL: &[&str] = &[
    "health", "medical", "medicine", "disease", "symptom", "treatment", "therapy", "drug", "dose", "vaccine", "virus",
    "infection", "cancer", "diabetes", "heart", "blood", "pressure", "sleep", "diet", "nutrition", "obesity", "pregnan",
    "patient", "clinical", "diagnos", "surgery", "mental", "depression", "anxiety", "caffeine", "vitamin", "exercise",
    "chronic", "pain", "allerg", "asthma", "covid", "antibiotic", "hospital", "nurs", "pharma",
    "صحة", "صحي", "طب", "مرض", "أمراض", "علاج", "دواء", "أدوية", "لقاح", "فيروس", "عدوى", "سرطان", "سكري", "قلب", "ضغط الدم",
    "نوم", "تغذية", "سمنة", "حمل", "مريض", "تشخيص", "جراحة", "اكتئاب", "قلق", "فيتامين", "رياضة", "ألم", "مستشفى", "كافيين",
];

/// Words that ask what research shows (English and Arabic).
const RESEARCH: &[&str] = &[
    "research", "study", "studies", "studied", "evidence", "scientific", "science", "paper", "papers", "journal",
    "peer-reviewed", "meta-analysis", "systematic review", "trial", "experiment", "findings", "literature", "academic",
    "according to science", "proven", "effect of", "effects of", "impact of",
    "دراسة", "دراسات", "بحث علمي", "أبحاث", "الأبحاث", "علمي", "علمية", "دليل علمي", "أدلة", "مجلة علمية", "تجربة سريرية",
    "مراجعة منهجية", "تأثير",
];

/// Which research sources fit the question. Wikipedia is always searched; these add to it.
pub fn fits(question: &str) -> Fit {
    let q = question.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| q.contains(w));
    let research = has(RESEARCH);
    let medical = has(MEDICAL);
    Fit { medical, research: research || medical }
}

/// Articles PubMed finds for an English query: (title, PubMed address, abstract, reference).
pub async fn pubmed(query: &str, n: usize) -> Vec<Hit> {
    let Ok(client) = crate::web::client(15) else { return Vec::new() };
    let term = format!("({query}) AND hasabstract AND english[lang]");
    let found: Option<Value> = async {
        client
            .get(format!("{EUTILS}/esearch.fcgi"))
            .query(&[("db", "pubmed"), ("retmode", "json"), ("retmax", &n.to_string()), ("sort", "relevance"), ("term", &term), ("tool", "patoboard")])
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()
    }
    .await;
    let ids: Vec<String> = found
        .as_ref()
        .and_then(|f| f["esearchresult"]["idlist"].as_array())
        .map(|a| a.iter().filter_map(|i| i.as_str().map(String::from)).collect())
        .unwrap_or_default();
    if ids.is_empty() {
        return Vec::new();
    }
    let joined = ids.join(",");
    let summary: Option<Value> = async {
        client
            .get(format!("{EUTILS}/esummary.fcgi"))
            .query(&[("db", "pubmed"), ("retmode", "json"), ("id", joined.as_str()), ("tool", "patoboard")])
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()
    }
    .await;
    let xml = async {
        client
            .get(format!("{EUTILS}/efetch.fcgi"))
            .query(&[("db", "pubmed"), ("retmode", "xml"), ("id", joined.as_str()), ("tool", "patoboard")])
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()
    }
    .await
    .unwrap_or_default();
    let Some(summary) = summary else { return Vec::new() };
    let abstracts = pubmed_abstracts(&xml);
    let now = crate::util::now_ms();
    ids.iter()
        .filter_map(|id| {
            let r = &summary["result"][id.as_str()];
            let title = r["title"].as_str()?.trim().trim_end_matches('.').to_string();
            let text = abstracts.iter().find(|(pmid, _)| pmid == id).map(|(_, t)| t.clone())?;
            let url = format!("https://pubmed.ncbi.nlm.nih.gov/{id}/");
            let authors = r["authors"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x["name"].as_str()).map(pubmed_author).collect())
                .unwrap_or_default();
            let doi = r["elocationid"].as_str().unwrap_or("").trim_start_matches("doi:").trim().to_string();
            let cite = Ref {
                url: url.clone(),
                title: title.clone(),
                kind: "article".into(),
                authors,
                venue: r["source"].as_str().unwrap_or("").to_string(),
                year: r["pubdate"].as_str().unwrap_or("").chars().take(4).collect(),
                volume: r["volume"].as_str().unwrap_or("").to_string(),
                issue: r["issue"].as_str().unwrap_or("").to_string(),
                pages: r["pages"].as_str().unwrap_or("").to_string(),
                doi,
                at: now,
                removed: false,
            };
            let kinds = r["pubtype"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            let text = format!("{} ({}, {}; {kinds})\n{}", cite.venue, cite.year, first_author(&cite), crate::index::cut(&text, ABSTRACT_CHARS));
            Some(Hit { title, url, text, cite })
        })
        .collect()
}

/// "Baranwal N" → "N. Baranwal" (IEEE puts initials first).
fn pubmed_author(name: &str) -> String {
    match name.rsplit_once(' ') {
        Some((last, initials)) if initials.chars().all(|c| c.is_ascii_uppercase()) => {
            let i: String = initials.chars().map(|c| format!("{c}. ")).collect();
            format!("{}{last}", i)
        }
        _ => name.to_string(),
    }
}

fn first_author(r: &Ref) -> String {
    match r.authors.len() {
        0 => String::new(),
        1 => r.authors[0].clone(),
        _ => format!("{} et al.", r.authors[0]),
    }
}

/// (PMID, abstract) pairs from an efetch XML answer. Labelled parts ("BACKGROUND") keep their label.
fn pubmed_abstracts(xml: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for article in xml.split("<PubmedArticle>").skip(1) {
        let Some(pmid) = between(article, "<PMID", "</PMID>").and_then(|p| p.split('>').nth(1)).map(str::trim) else { continue };
        let mut text = String::new();
        let mut rest = article;
        while let Some(start) = rest.find("<AbstractText") {
            let tag_end = rest[start..].find('>').map(|i| start + i + 1).unwrap_or(rest.len());
            let tag = &rest[start..tag_end];
            let Some(close) = rest[tag_end..].find("</AbstractText>") else { break };
            let body = strip_tags(&rest[tag_end..tag_end + close]);
            if let Some(label) = between(tag, "Label=\"", "\"") {
                text.push_str(&format!("{label}: "));
            }
            text.push_str(body.trim());
            text.push('\n');
            rest = &rest[tag_end + close..];
        }
        if !text.trim().is_empty() {
            out.push((pmid.to_string(), unescape(text.trim())));
        }
    }
    out
}

/// Peer-reviewed journal articles OpenAlex finds for an English query: not retracted, with an
/// abstract, and cited by others at least 5 times (which leaves out obscure or predatory journals).
pub async fn openalex(query: &str, n: usize) -> Vec<Hit> {
    let Ok(client) = crate::web::client(15) else { return Vec::new() };
    let found: Option<Value> = async {
        client
            .get("https://api.openalex.org/works")
            .query(&[
                ("search", query),
                ("filter", "has_abstract:true,type:article,is_retracted:false,cited_by_count:>4"),
                ("per-page", &n.to_string()),
                ("select", "display_name,publication_year,doi,id,authorships,primary_location,biblio,abstract_inverted_index,cited_by_count"),
            ])
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()
    }
    .await;
    let now = crate::util::now_ms();
    found
        .as_ref()
        .and_then(|f| f["results"].as_array())
        .map(|a| a.iter().filter_map(|w| openalex_hit(w, now)).collect())
        .unwrap_or_default()
}

fn openalex_hit(w: &Value, now: u64) -> Option<Hit> {
    let title = strip_tags(w["display_name"].as_str()?).trim().to_string();
    let text = abstract_from_index(&w["abstract_inverted_index"])?;
    let doi = w["doi"].as_str().unwrap_or("").trim_start_matches("https://doi.org/").to_string();
    let url = if doi.is_empty() { w["id"].as_str()?.to_string() } else { format!("https://doi.org/{doi}") };
    let authors = w["authorships"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x["author"]["display_name"].as_str()).map(initials_first).collect())
        .unwrap_or_default();
    let b = &w["biblio"];
    let pages = match (b["first_page"].as_str(), b["last_page"].as_str()) {
        (Some(f), Some(l)) if f != l => format!("{f}–{l}"),
        (Some(f), _) => f.to_string(),
        _ => String::new(),
    };
    let cite = Ref {
        url: url.clone(),
        title: title.clone(),
        kind: "article".into(),
        authors,
        venue: w["primary_location"]["source"]["display_name"].as_str().unwrap_or("").to_string(),
        year: w["publication_year"].as_u64().map(|y| y.to_string()).unwrap_or_default(),
        volume: b["volume"].as_str().unwrap_or("").to_string(),
        issue: b["issue"].as_str().unwrap_or("").to_string(),
        pages,
        doi,
        at: now,
        removed: false,
    };
    let cited = w["cited_by_count"].as_u64().unwrap_or(0);
    let text = format!("{} ({}, {}; cited {cited} times)\n{}", cite.venue, cite.year, first_author(&cite), crate::index::cut(&text, ABSTRACT_CHARS));
    Some(Hit { title, url, text, cite })
}

/// "Emily J. Watson" → "E. J. Watson".
fn initials_first(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().collect();
    match parts.split_last() {
        Some((last, first)) if !first.is_empty() => {
            let i: String = first.iter().filter_map(|p| p.chars().next()).map(|c| format!("{c}. ")).collect();
            format!("{i}{last}")
        }
        _ => name.to_string(),
    }
}

/// OpenAlex gives abstracts as word → positions; this puts the words back in order.
fn abstract_from_index(v: &Value) -> Option<String> {
    let map = v.as_object()?;
    let mut words: Vec<(u64, &str)> = Vec::new();
    for (word, pos) in map {
        for p in pos.as_array()? {
            words.push((p.as_u64()?, word.as_str()));
        }
    }
    words.sort_by_key(|(p, _)| *p);
    let text = words.iter().map(|(_, w)| *w).collect::<Vec<_>>().join(" ");
    (!text.trim().is_empty()).then_some(text)
}

fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let i = s.find(a)? + a.len();
    let j = s[i..].find(b)? + i;
    Some(&s[i..j])
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#x27;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_sources_by_question() {
        assert_eq!(fits("Draw a flowchart of how Bitcoin works"), Fit::default());
        assert_eq!(fits("What does research say about remote work and productivity?"), Fit { medical: false, research: true });
        assert_eq!(fits("Map the treatment options for type 2 diabetes"), Fit { medical: true, research: true });
        assert!(fits("ما تأثير الكافيين على النوم؟").medical);
    }

    #[test]
    fn authors_and_abstracts() {
        assert_eq!(pubmed_author("Baranwal N"), "N. Baranwal");
        assert_eq!(pubmed_author("Yu PK"), "P. K. Yu");
        assert_eq!(initials_first("Emily J. Watson"), "E. J. Watson");
        let xml = r#"<PubmedArticle><PMID Version="1">42</PMID><Abstract><AbstractText Label="AIM">To &lt;clarify&gt; <i>it</i>.</AbstractText><AbstractText>More.</AbstractText></Abstract></PubmedArticle>"#;
        assert_eq!(pubmed_abstracts(xml), vec![("42".to_string(), "AIM: To <clarify> it.\nMore.".to_string())]);
        let idx = serde_json::json!({"Sleep": [0], "matters": [1, 3], "really": [2]});
        assert_eq!(abstract_from_index(&idx).unwrap(), "Sleep matters really matters");
    }
}
