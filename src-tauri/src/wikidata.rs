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
