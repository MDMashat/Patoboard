//! Family trees from Wikidata: who is whose child is stored there as data (property P40),
//! with names in Arabic and English and birth and death years. A tree drawn from it is
//! exact, unlike one a small model writes from page text. Used only when looking facts up
//! on the web is turned on.

use std::collections::HashMap;

use serde_json::Value;

const API: &str = "https://www.wikidata.org/w/api.php";

/// One Wikidata request: paced (Wikimedia asks for no bursts), and a "slow down" answer
/// (HTTP 429) is waited out once, as it says.
async fn get(client: &reqwest::Client, query: &[(&str, &str)]) -> Result<Value, String> {
    for attempt in 0..2 {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let resp = client.get(API).query(query).send().await.map_err(|e| format!("Could not reach Wikidata: {e}"))?;
        if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let wait = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(5);
            if attempt == 0 && wait <= 10 {
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                continue;
            }
            return Err("Wikidata asked to slow down; try again in a minute.".into());
        }
        if !resp.status().is_success() {
            return Err(format!("Wikidata answered {}", resp.status()));
        }
        return resp.json().await.map_err(|e| e.to_string());
    }
    Err("Wikidata asked to slow down; try again in a minute.".into())
}
const HUMAN: &str = "Q5";
const MALE: &str = "Q6581097";

/// A person in the tree.
#[derive(Clone, Debug)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub born: Option<i32>,
    pub died: Option<i32>,
    pub male: Option<bool>,
}

impl Person {
    /// "Saud (1902–1969)".
    pub fn label(&self) -> String {
        match (self.born, self.died) {
            (Some(b), Some(d)) => format!("{} ({b}–{d})", self.name),
            (Some(b), None) => format!("{} ({b}–)", self.name),
            (None, Some(d)) => format!("{} (–{d})", self.name),
            _ => self.name.clone(),
        }
    }
}

/// A family tree: the people (root first) and parent → child links.
#[derive(Debug, Default)]
pub struct Tree {
    pub people: Vec<Person>,
    pub links: Vec<(String, String)>,
    /// The root's Wikidata page.
    pub url: String,
    /// Children left out to keep the tree readable.
    pub left_out: usize,
    /// How many generations below the root are drawn.
    pub generations: usize,
    /// Only sons are followed (a dynasty: the family is defined through its male line).
    pub sons_only: bool,
}

struct Entity {
    label: String,
    claims: Value,
}

/// The tree of `name` (a person, or a family: then its founder), in `lang` ("ar" or "en").
/// Generations are added while the tree stays under `max` people; `sons_only` keeps the
/// male line.
pub async fn family_tree(name: &str, lang: &str, max: usize, sons_only: bool) -> Result<Tree, String> {
    let client = crate::web::client(15)?;
    let found = get(&client, &[("action", "wbsearchentities"), ("search", name), ("language", lang), ("uselang", lang), ("type", "item"), ("limit", "5"), ("format", "json")]).await?;
    let ids: Vec<String> = found["search"].as_array().into_iter().flatten().filter_map(|r| r["id"].as_str().map(String::from)).collect();
    if ids.is_empty() {
        return Err(format!("Wikidata has nothing for “{name}”."));
    }
    let candidates = entities(&client, &ids, lang).await?;
    // The first person found; a family or dynasty stands for its founder.
    let mut root = None;
    let mut dynasty = false;
    for id in &ids {
        let Some(e) = candidates.get(id) else { continue };
        if claim_ids(&e.claims, "P31").iter().any(|c| c == HUMAN) {
            root = Some(id.clone());
            break;
        }
        if let Some(founder) = claim_ids(&e.claims, "P112").into_iter().next() {
            root = Some(founder);
            dynasty = true;
            break;
        }
    }
    let root = root.ok_or_else(|| format!("Wikidata has no person or family for “{name}”."))?;
    let sons_only = sons_only || dynasty;

    let mut tree = Tree { url: format!("https://www.wikidata.org/wiki/{root}"), sons_only, ..Default::default() };
    let mut known: HashMap<String, Entity> = entities(&client, std::slice::from_ref(&root), lang).await?;
    tree.people.push(person(&root, &known[&root]));
    let mut level = vec![root];
    for _generation in 0..10 {
        // The next generation, oldest first within each family.
        let mut next: Vec<(String, String)> = Vec::new();
        for parent in &level {
            for child in claim_ids(&known[parent].claims, "P40") {
                if !next.iter().any(|(_, c)| *c == child) && !tree.people.iter().any(|p| p.id == child) {
                    next.push((parent.clone(), child));
                }
            }
        }
        if next.is_empty() {
            break;
        }
        let missing: Vec<String> = next.iter().map(|(_, c)| c.clone()).filter(|c| !known.contains_key(c)).collect();
        for chunk in missing.chunks(50) {
            known.extend(entities(&client, chunk, lang).await?);
        }
        let mut kids: Vec<(String, Person)> = next
            .iter()
            .filter_map(|(p, c)| known.get(c).map(|e| (p.clone(), person(c, e))))
            .filter(|(_, k)| !sons_only || k.male != Some(false))
            .collect();
        kids.sort_by_key(|(_, k)| k.born.unwrap_or(i32::MAX));
        // A whole generation, or none: half a generation would look like the whole family.
        if tree.people.len() + kids.len() > max {
            if tree.people.len() == 1 {
                tree.left_out = kids.len() - (max - 1);
                kids.truncate(max - 1);
            } else {
                tree.left_out = kids.len();
                break;
            }
        }
        tree.generations += 1;
        level = kids.iter().map(|(_, k)| k.id.clone()).collect();
        for (p, k) in kids {
            tree.links.push((p, k.id.clone()));
            tree.people.push(k);
        }
    }
    Ok(tree)
}

async fn entities(client: &reqwest::Client, ids: &[String], lang: &str) -> Result<HashMap<String, Entity>, String> {
    let languages = if lang == "en" { "en".to_string() } else { format!("{lang}|en") };
    let ids = ids.join("|");
    let v = get(client, &[("action", "wbgetentities"), ("ids", &ids), ("props", "labels|claims"), ("languages", &languages), ("format", "json")]).await?;
    let mut out = HashMap::new();
    for (id, e) in v["entities"].as_object().into_iter().flatten() {
        let label = e["labels"][lang]["value"].as_str().or_else(|| e["labels"]["en"]["value"].as_str()).unwrap_or(id).to_string();
        out.insert(id.clone(), Entity { label, claims: e["claims"].clone() });
    }
    Ok(out)
}

fn person(id: &str, e: &Entity) -> Person {
    let sex = claim_ids(&e.claims, "P21");
    Person {
        id: id.to_string(),
        name: e.label.clone(),
        born: year(&e.claims, "P569"),
        died: year(&e.claims, "P570"),
        male: sex.first().map(|s| s == MALE),
    }
}

/// The item ids of a property's statements.
fn claim_ids(claims: &Value, prop: &str) -> Vec<String> {
    claims[prop]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["mainsnak"]["datavalue"]["value"]["id"].as_str().map(String::from))
        .collect()
}

/// The year of a date statement ("+1875-00-00T00:00:00Z" → 1875).
fn year(claims: &Value, prop: &str) -> Option<i32> {
    let t = claims[prop].as_array()?.first()?["mainsnak"]["datavalue"]["value"]["time"].as_str()?;
    let sign = if t.starts_with('-') { -1 } else { 1 };
    t.trim_start_matches(['+', '-']).split('-').next()?.parse::<i32>().ok().map(|y| sign * y)
}

/// Whether a request asks for a family tree or genealogy.
pub fn wants_family_tree(text: &str) -> bool {
    let t = text.to_lowercase();
    ["family tree", "genealogy", "lineage", "descendants", "ancestry", "شجرة عائلة", "شجرة العائلة", "شجره عائله", "شجرة نسب", "النسب", "نسب ", "سلالة", "ذرية", "أحفاد", "شجرة آل", "شجرة ال"]
        .iter()
        .any(|k| t.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_claims() {
        let claims = json!({
            "P40": [{"mainsnak": {"datavalue": {"value": {"id": "Q1"}}}}, {"mainsnak": {"datavalue": {"value": {"id": "Q2"}}}}],
            "P569": [{"mainsnak": {"datavalue": {"value": {"time": "+1875-01-15T00:00:00Z"}}}}],
            "P570": [{"mainsnak": {"datavalue": {"value": {"time": "-0044-03-15T00:00:00Z"}}}}]
        });
        assert_eq!(claim_ids(&claims, "P40"), ["Q1", "Q2"]);
        assert_eq!(year(&claims, "P569"), Some(1875));
        assert_eq!(year(&claims, "P570"), Some(-44));
        assert_eq!(year(&claims, "P999"), None);
        let p = Person { id: "Q".into(), name: "Saud".into(), born: Some(1902), died: Some(1969), male: Some(true) };
        assert_eq!(p.label(), "Saud (1902–1969)");
    }

    #[test]
    fn notices_family_trees() {
        assert!(wants_family_tree("genealogy of house of saud"));
        assert!(wants_family_tree("ارسم شجرة عائلة آل سعود"));
        assert!(!wants_family_tree("draw a decision tree for refunds"));
    }

    /// The real Wikidata: `cargo test real_wikidata -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_wikidata() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for (q, lang) in [("House of Saud", "en"), ("عبد العزيز آل سعود", "ar")] {
            let t = rt.block_on(family_tree(q, lang, 60, false)).unwrap();
            eprintln!("{q}: {} people, {} left out, {}", t.people.len(), t.left_out, t.url);
            for p in t.people.iter().take(12) {
                eprintln!("  {}", p.label());
            }
            assert!(t.people.len() > 3);
        }
    }
}

// ---------------------------------------------------------------------------
// Facts for any question: the subject's item, with every statement it has.
// ---------------------------------------------------------------------------

/// Statements per property, and properties per item, the AI gets (the most used first).
const VALUES_PER_PROP: usize = 6;
const MAX_PROPS: usize = 60;
const FACT_CHARS: usize = 3000;

/// The Wikidata item for a query, with its facts as lines ("date of birth: 15 January 1876"),
/// labels in `lang` (else English). None if nothing fits the query.
pub async fn facts(query: &str, lang: &str) -> Option<crate::websearch::Hit> {
    let client = crate::web::client(15).ok()?;
    let found = get(&client, &[("action", "wbsearchentities"), ("search", query), ("language", lang), ("uselang", lang), ("type", "item"), ("limit", "5"), ("format", "json")]).await.ok()?;
    let first = found["search"].as_array()?.iter().find(|r| {
        // Not a disambiguation page or a list.
        let d = r["description"].as_str().unwrap_or("").to_lowercase();
        !d.contains("disambiguation") && !d.contains("wikimedia list")
    })?;
    let id = first["id"].as_str()?.to_string();
    let languages = if lang == "en" { "en".to_string() } else { format!("{lang}|en") };
    let item = get(&client, &[("action", "wbgetentities"), ("ids", &id), ("props", "labels|descriptions|claims"), ("languages", &languages), ("format", "json")]).await.ok()?;
    let e = &item["entities"][&id];
    let pick = |v: &Value| v[lang]["value"].as_str().or_else(|| v["en"]["value"].as_str()).map(String::from);
    let label = pick(&e["labels"]).unwrap_or_else(|| id.clone());
    let description = pick(&e["descriptions"]).unwrap_or_default();

    // Statements, most-used properties first; ids and external identifiers left out.
    let claims = e["claims"].as_object()?;
    let mut props: Vec<(&String, &Vec<Value>)> = claims.iter().filter_map(|(p, v)| v.as_array().map(|a| (p, a))).collect();
    props.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
    let mut rows: Vec<(String, Vec<Value>)> = Vec::new();
    for (p, list) in props {
        let values: Vec<Value> = list
            .iter()
            .filter(|c| c["rank"] != "deprecated")
            .filter(|c| !matches!(c["mainsnak"]["datatype"].as_str(), Some("external-id" | "commonsMedia" | "wikibase-property" | "math" | "geo-shape" | "tabular-data")))
            .filter_map(|c| c["mainsnak"]["datavalue"].as_object().map(|_| c["mainsnak"]["datavalue"].clone()))
            .take(VALUES_PER_PROP)
            .collect();
        if !values.is_empty() {
            rows.push((p.clone(), values));
        }
        if rows.len() == MAX_PROPS {
            break;
        }
    }
    // Names for the properties and the items they point to (50 per request, as the API allows).
    let mut ids: Vec<String> = rows.iter().map(|(p, _)| p.clone()).collect();
    for (_, values) in &rows {
        for v in values {
            if let Some(i) = v["value"]["id"].as_str() {
                ids.push(i.to_string());
            }
            if let Some(unit) = v["value"]["unit"].as_str().and_then(|u| u.rsplit('/').next()).filter(|u| u.starts_with('Q')) {
                ids.push(unit.to_string());
            }
        }
    }
    ids.sort();
    ids.dedup();
    let mut names: HashMap<String, String> = HashMap::new();
    for chunk in ids.chunks(50) {
        let joined = chunk.join("|");
        if let Ok(v) = get(&client, &[("action", "wbgetentities"), ("ids", &joined), ("props", "labels"), ("languages", &languages), ("format", "json")]).await {
            for (i, ent) in v["entities"].as_object().into_iter().flatten() {
                if let Some(n) = pick(&ent["labels"]) {
                    names.insert(i.clone(), n);
                }
            }
        }
    }
    let mut text = format!("{label}{}\n", if description.is_empty() { String::new() } else { format!(" — {description}") });
    for (p, values) in &rows {
        let shown: Vec<String> = values.iter().filter_map(|v| value_text(v, &names)).collect();
        if shown.is_empty() {
            continue;
        }
        let line = format!("{}: {}\n", names.get(p).cloned().unwrap_or_else(|| p.clone()), shown.join("; "));
        if text.chars().count() + line.chars().count() > FACT_CHARS {
            break;
        }
        text.push_str(&line);
    }
    let url = format!("https://www.wikidata.org/wiki/{id}");
    let cite = crate::project::Ref {
        url: url.clone(),
        title: label.clone(),
        kind: "wikidata".into(),
        venue: "Wikidata".into(),
        at: crate::util::now_ms(),
        ..Default::default()
    };
    Some(crate::websearch::Hit { title: format!("{label} (Wikidata)"), url, text, cite })
}

/// A statement's value as text: an item's name, a date at its precision, an amount with its
/// unit, a place's coordinates, or the text itself.
fn value_text(v: &Value, names: &HashMap<String, String>) -> Option<String> {
    let val = &v["value"];
    match v["type"].as_str()? {
        "wikibase-entityid" => {
            let id = val["id"].as_str()?;
            Some(names.get(id).cloned().unwrap_or_else(|| id.to_string()))
        }
        "time" => date_text(val["time"].as_str()?, val["precision"].as_u64().unwrap_or(11)),
        "quantity" => {
            let amount = val["amount"].as_str()?.trim_start_matches('+');
            let unit = val["unit"].as_str().and_then(|u| u.rsplit('/').next()).filter(|u| u.starts_with('Q')).and_then(|u| names.get(u));
            Some(match unit { Some(u) => format!("{amount} {u}"), None => amount.to_string() })
        }
        "globecoordinate" => Some(format!("{:.4}, {:.4}", val["latitude"].as_f64()?, val["longitude"].as_f64()?)),
        "monolingualtext" => val["text"].as_str().map(String::from),
        "string" => val.as_str().map(String::from),
        _ => None,
    }
}

/// "+1876-01-15T00:00:00Z" at precision 11 → "15 January 1876"; 9 → "1876"; 10 → "January 1876";
/// years before the common era get "BCE".
fn date_text(t: &str, precision: u64) -> Option<String> {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let bce = t.starts_with('-');
    let mut parts = t.trim_start_matches(['+', '-']).split(['-', 'T']);
    let year: i64 = parts.next()?.parse().ok()?;
    let month: usize = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    let era = if bce { " BCE" } else { "" };
    Some(match precision {
        11.. if month > 0 && day > 0 => format!("{day} {} {year}{era}", MONTHS[month - 1]),
        10.. if month > 0 => format!("{} {year}{era}", MONTHS[month - 1]),
        9 => format!("{year}{era}"),
        8 => format!("{}s{era}", year / 10 * 10),
        7 => format!("{}th century{era}", (year - 1) / 100 + 1),
        _ => format!("{year}{era}"),
    })
}

#[cfg(test)]
mod fact_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_read_as_text() {
        let names: HashMap<String, String> = [("Q5".to_string(), "human".to_string()), ("Q11573".to_string(), "metre".to_string())].into();
        assert_eq!(value_text(&json!({"type": "wikibase-entityid", "value": {"id": "Q5"}}), &names).unwrap(), "human");
        assert_eq!(value_text(&json!({"type": "time", "value": {"time": "+1876-01-15T00:00:00Z", "precision": 11}}), &names).unwrap(), "15 January 1876");
        assert_eq!(value_text(&json!({"type": "time", "value": {"time": "+1932-00-00T00:00:00Z", "precision": 9}}), &names).unwrap(), "1932");
        assert_eq!(value_text(&json!({"type": "time", "value": {"time": "-0500-00-00T00:00:00Z", "precision": 9}}), &names).unwrap(), "500 BCE");
        assert_eq!(value_text(&json!({"type": "quantity", "value": {"amount": "+8848.86", "unit": "http://www.wikidata.org/entity/Q11573"}}), &names).unwrap(), "8848.86 metre");
        assert_eq!(value_text(&json!({"type": "globecoordinate", "value": {"latitude": 24.7136, "longitude": 46.6753}}), &names).unwrap(), "24.7136, 46.6753");
    }
}
