//! Web links on the board: a pasted URL is fetched once, and the page's text is saved in the
//! project as `web/<name>.md`, so the AI, search and @-mentions can read it, offline too.
//! Fetching happens only when you paste a link.

use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::util;

const MAX_BYTES: usize = 3 * 1024 * 1024;
const MAX_TEXT: usize = 60_000;

#[derive(Clone, Debug, Serialize)]
pub struct Clip {
    pub url: String,
    pub title: String,
    pub site: String,
    pub description: String,
    /// The saved page, relative to the project.
    pub rel: String,
}

/// A fetched web page: where it ended up, its title, site, description and readable text.
pub struct Page {
    pub url: String,
    pub title: String,
    pub site: String,
    pub description: String,
    pub text: String,
}

/// The HTTP client for pages and searches. It says it is Patoboard (Wikipedia asks for that);
/// it carries nothing about the user.
pub fn client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("Patoboard/0.1 (personal whiteboard app for macOS; single user) reqwest/0.12")
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| e.to_string())
}

/// Fetches a page and saves its text in the project.
pub async fn clip(root: &Path, url: &str) -> Result<Clip, String> {
    let Page { url: final_url, title, site, description, text } = fetch(url).await?;
    let host = final_url.split('/').nth(2).unwrap_or("").trim_start_matches("www.").to_string();
    let name = {
        let s = util::slug(&title);
        let s = if s.is_empty() { util::slug(&host) } else { s };
        let s: String = s.chars().take(60).collect();
        if s.is_empty() { format!("link-{}", util::short_id()) } else { s }
    };
    let dir = root.join("web");
    let mut rel = format!("web/{name}.md");
    let mut n = 2;
    while root.join(&rel).exists() {
        rel = format!("web/{name} {n}.md");
        n += 1;
    }
    let mut md = format!("# {}\n\nSource: {final_url}\nSaved: {}\n", title.trim(), util::date_string(util::now_ms()));
    if !description.is_empty() {
        md.push_str(&format!("\n> {}\n", description.trim()));
    }
    if !text.is_empty() {
        md.push('\n');
        md.push_str(&crate::index::cut(&text, MAX_TEXT));
        md.push('\n');
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    util::write_atomic(&root.join(&rel), md.as_bytes()).map_err(|e| e.to_string())?;
    Ok(Clip { url: final_url, title: title.trim().into(), site, description: description.trim().into(), rel })
}

/// Fetches a page and reads its title and text (nothing is saved).
pub async fn fetch(url: &str) -> Result<Page, String> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.chars().any(char::is_whitespace) {
        return Err("That is not a web link.".into());
    }
    let client = client(15)?;
    let mut resp = client.get(url).send().await.map_err(|e| format!("Could not open the link: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("The site answered {}", resp.status()));
    }
    let final_url = resp.url().to_string();
    let html_page = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|t| t.contains("html") || t.contains("xml"));
    let mut body: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BYTES {
            break;
        }
    }
    let page = String::from_utf8_lossy(&body).to_string();
    let host = final_url.split('/').nth(2).unwrap_or("").trim_start_matches("www.").to_string();

    let (title, site, description, text) = if html_page {
        let title = meta(&page, "og:title").or_else(|| tag_text(&page, "title")).unwrap_or_else(|| host.clone());
        let site = meta(&page, "og:site_name").unwrap_or_else(|| host.clone());
        let description = meta(&page, "og:description").or_else(|| meta(&page, "description")).unwrap_or_default();
        (title, site, description, page_text(&page))
    } else {
        (host.clone(), host.clone(), String::new(), String::new())
    };

    Ok(Page { url: final_url, title: title.trim().into(), site, description: description.trim().into(), text })
}

/// `<meta property="og:title" content="…">` (or name=…), in either attribute order.
fn meta(page: &str, key: &str) -> Option<String> {
    let lower = page.to_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<meta") {
        let start = from + i;
        let end = lower[start..].find('>').map(|e| start + e)?;
        let tag = &page[start..end];
        let tl = &lower[start..end];
        if tl.contains(&format!("property=\"{key}\"")) || tl.contains(&format!("name=\"{key}\"")) || tl.contains(&format!("property='{key}'")) || tl.contains(&format!("name='{key}'")) {
            if let Some(c) = attr_value(tag, "content") {
                let v = entities(&c);
                if !v.trim().is_empty() {
                    return Some(v.trim().to_string());
                }
            }
        }
        from = end;
    }
    None
}

fn attr_value(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_lowercase();
    let i = lower.find(&format!("{name}="))? + name.len() + 1;
    let q = tag[i..].chars().next()?;
    if q == '"' || q == '\'' {
        let rest = &tag[i + 1..];
        Some(rest[..rest.find(q)?].to_string())
    } else {
        Some(tag[i..].split_whitespace().next()?.trim_end_matches('/').to_string())
    }
}

fn tag_text(page: &str, tag: &str) -> Option<String> {
    let lower = page.to_lowercase();
    let i = lower.find(&format!("<{tag}"))?;
    let s = i + lower[i..].find('>')? + 1;
    let e = s + lower[s..].find(&format!("</{tag}"))?;
    let t = entities(page[s..e].trim());
    (!t.is_empty()).then_some(t)
}

/// The readable text of a page: scripts, styles and navigation left out, paragraphs kept.
fn page_text(page: &str) -> String {
    let lower = page.to_lowercase();
    // The main part of the page, if it says which it is.
    let (from, to) = ["<article", "<main"]
        .iter()
        .find_map(|t| {
            let i = lower.find(t)?;
            let close = format!("</{}", &t[1..]);
            let j = lower.rfind(&close)?;
            (j > i).then_some((i, j))
        })
        .unwrap_or((lower.find("<body").unwrap_or(0), lower.len()));
    let html = &page[from..to];
    let low = &lower[from..to];
    let mut out = String::new();
    let mut i = 0;
    let skip = ["script", "style", "nav", "header", "footer", "noscript", "svg", "form", "aside"];
    while i < html.len() {
        if html.as_bytes()[i] == b'<' {
            let end = match low[i..].find('>') {
                Some(e) => i + e,
                None => break,
            };
            let tag = low[i + 1..end].trim_start_matches('/');
            let name: String = tag.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            if !low[i + 1..].starts_with('/') && skip.contains(&name.as_str()) {
                // Jump past the whole element.
                let close = format!("</{name}");
                i = low[end..].find(&close).map(|c| end + c).and_then(|c| low[c..].find('>').map(|g| c + g + 1)).unwrap_or(html.len());
                continue;
            }
            if matches!(name.as_str(), "p" | "div" | "br" | "li" | "tr" | "section" | "blockquote" | "pre") {
                out.push('\n');
            }
            if name.len() == 2 && name.starts_with('h') && !low[i + 1..].starts_with('/') {
                out.push_str("\n\n## ");
            }
            if name == "li" && !low[i + 1..].starts_with('/') {
                out.push_str("- ");
            }
            i = end + 1;
        } else {
            let next = html[i..].find('<').map(|n| i + n).unwrap_or(html.len());
            out.push_str(&entities(&html[i..next]));
            i = next;
        }
    }
    // Tidy: one space between words, at most one blank line.
    let mut tidy = String::new();
    let mut blank = 0;
    for line in out.lines() {
        let l = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() || l == "-" || l == "##" {
            blank += 1;
            continue;
        }
        if !tidy.is_empty() {
            tidy.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        tidy.push_str(&l);
    }
    tidy
}

fn entities(s: &str) -> String {
    let s = s
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&rsquo;", "’")
        .replace("&lsquo;", "‘")
        .replace("&ldquo;", "“")
        .replace("&rdquo;", "”")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
        .replace("&hellip;", "…");
    s.replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><head><title>Fallback</title>
      <meta property="og:title" content="Magic links &amp; email verification">
      <meta content="Auth Weekly" property="og:site_name">
      <meta name="description" content="Why links expire.">
      <style>.x{}</style><script>var a = "<p>no</p>";</script></head>
      <body><nav>Home · About</nav><article><h1>Magic links</h1><p>Links should expire after <b>24 hours</b>.</p>
      <ul><li>Short-lived</li><li>One use</li></ul></article><footer>© 2026</footer></body></html>"#;

    #[test]
    fn reads_titles_and_text() {
        assert_eq!(meta(PAGE, "og:title").as_deref(), Some("Magic links & email verification"));
        assert_eq!(meta(PAGE, "og:site_name").as_deref(), Some("Auth Weekly"));
        assert_eq!(meta(PAGE, "description").as_deref(), Some("Why links expire."));
        assert_eq!(tag_text(PAGE, "title").as_deref(), Some("Fallback"));
        let t = page_text(PAGE);
        assert!(t.contains("## Magic links"), "{t}");
        assert!(t.contains("Links should expire after 24 hours."), "{t}");
        assert!(t.contains("- Short-lived"), "{t}");
        assert!(!t.contains("Home") && !t.contains("no") && !t.contains("2026"), "{t}");
    }

    /// Fetches a real page: `cargo test real_clip -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_clip() {
        let root = std::env::temp_dir().join(format!("patoboard-web-{}", crate::util::short_id()));
        std::fs::create_dir_all(&root).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let c = rt.block_on(clip(&root, "https://example.com/")).unwrap();
        let md = std::fs::read_to_string(root.join(&c.rel)).unwrap();
        eprintln!("{c:?}\n---\n{md}");
        assert_eq!(c.rel, "web/example-domain.md");
        assert!(md.contains("Source: https://example.com/"));
    }
}
