//! Turns a board's board XML into a short text the AI can read.
//!
//! Raw XML is long and noisy; a small model reads this much better:
//!
//! ```text
//! Shapes (3): 1 rounded rectangle, 1 sticky note, 1 file
//!   s1 "Sign up" (rounded rectangle, 150×60) at 80,120
//!   s2 "Ask legal" (sticky note, yellow, 160×120) at 300,120
//!   f1 file: notes/pricing.md
//! Connections (1):
//!   s1 "Sign up" → s2 "Ask legal", labelled "on success", dashed
//! Selected: s2
//! ```

use std::collections::HashMap;

/// More shapes than this are cut, so a huge board can't fill the model's memory.
const MAX_SHAPES: usize = 300;

struct Shape {
    id: String,
    label: String,
    kind: String,
    file: Option<String>,
    parent: String,
    at: Option<(i64, i64)>,
    size: Option<(i64, i64)>,
    color: Option<&'static str>,
}

struct Edge {
    source: String,
    target: String,
    label: String,
    look: Vec<&'static str>,
}

/// Reads a board. `selected` are the ids of the shapes the user has selected.
pub fn summarize(xml: &str, selected: &[String]) -> String {
    let doc = match roxmltree::Document::parse(xml) {
        Ok(d) => d,
        Err(_) => return "(The board could not be read.)".into(),
    };
    let mut shapes: Vec<Shape> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    // Labels of edges are often separate small cells whose parent is the edge.
    let mut edge_labels: HashMap<String, String> = HashMap::new();
    let mut edge_ids: Vec<String> = Vec::new();

    for cell in doc.descendants().filter(|n| n.has_tag_name("mxCell")) {
        // A cell wrapped in <UserObject>/<object> takes its id and label from the wrapper.
        let wrapper = cell
            .parent_element()
            .filter(|p| p.has_tag_name("UserObject") || p.has_tag_name("object"));
        let id = wrapper.and_then(|w| w.attribute("id")).or(cell.attribute("id")).unwrap_or("");
        let raw = wrapper
            .and_then(|w| w.attribute("label"))
            .or(cell.attribute("value"))
            .unwrap_or("");
        let label = plain_text(raw);
        let style = cell.attribute("style").unwrap_or("");
        let parent = cell.attribute("parent").unwrap_or("").to_string();

        if cell.attribute("edge") == Some("1") {
            edge_ids.push(id.to_string());
            edges.push(Edge {
                source: cell.attribute("source").unwrap_or("?").into(),
                target: cell.attribute("target").unwrap_or("?").into(),
                label,
                look: edge_look(style),
            });
            continue;
        }
        if cell.attribute("vertex") != Some("1") {
            continue;
        }
        if style.contains("edgeLabel") {
            if !label.is_empty() {
                edge_labels.insert(parent, label);
            }
            continue;
        }
        let file = wrapper.and_then(|w| w.attribute("patoboard-file")).map(String::from);
        let geo = cell.children().find(|g| g.has_tag_name("mxGeometry"));
        let at = geo.map(|g| (num(g.attribute("x")).unwrap_or(0), num(g.attribute("y")).unwrap_or(0))).or(Some((0, 0)));
        let size = geo.and_then(|g| Some((num(g.attribute("width"))?, num(g.attribute("height"))?)));
        let kind = kind_of(style, size);
        let color = style_value(style, "fillColor").and_then(color_name).or_else(|| {
            // Text and drawings have no fill: their colour is the stroke's or the font's.
            if matches!(kind.as_str(), "text" | "freehand drawing" | "line") {
                style_value(style, "strokeColor").or(style_value(style, "fontColor")).and_then(color_name)
            } else {
                None
            }
        });
        shapes.push(Shape { id: id.into(), label, kind, file, parent, at, size, color });
    }
    for (edge, id) in edges.iter_mut().zip(&edge_ids) {
        if edge.label.is_empty() {
            if let Some(l) = edge_labels.get(id) {
                edge.label = l.clone();
            }
        }
    }

    if shapes.is_empty() && edges.is_empty() {
        return "The board is empty.".into();
    }
    let names: HashMap<&str, &Shape> = shapes.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut out = format!("Shapes ({}): {}\n", shapes.len(), tally(&shapes));
    for s in shapes.iter().take(MAX_SHAPES) {
        out.push_str("  ");
        out.push_str(&s.id);
        match &s.file {
            Some(f) => out.push_str(&format!(" file: {f}")),
            None => {
                if !s.label.is_empty() {
                    out.push_str(&format!(" \"{}\"", s.label));
                }
                let mut about = vec![s.kind.clone()];
                if let Some(c) = s.color {
                    about.push(c.to_string());
                }
                if let Some((w, h)) = s.size {
                    about.push(format!("{w}×{h}"));
                }
                out.push_str(&format!(" ({})", about.join(", ")));
            }
        }
        if let Some(group) = names.get(s.parent.as_str()) {
            let name = if group.label.is_empty() { &group.id } else { &group.label };
            out.push_str(&format!(" inside \"{name}\""));
        } else if let Some((x, y)) = s.at {
            out.push_str(&format!(" at {x},{y}"));
        }
        out.push('\n');
    }
    if shapes.len() > MAX_SHAPES {
        out.push_str(&format!("  … and {} more shapes\n", shapes.len() - MAX_SHAPES));
    }
    if !edges.is_empty() {
        out.push_str(&format!("Connections ({}):\n", edges.len()));
        // Each end with its name, so the model doesn't have to look ids up.
        let end = |id: &str| match names.get(id) {
            Some(s) if !s.label.is_empty() => format!("{id} \"{}\"", s.label),
            Some(s) => format!("{id} ({})", if s.file.is_some() { "file" } else { s.kind.as_str() }),
            None => id.to_string(),
        };
        for e in edges.iter().take(MAX_SHAPES) {
            out.push_str(&format!("  {} → {}", end(&e.source), end(&e.target)));
            if !e.label.is_empty() {
                out.push_str(&format!(", labelled \"{}\"", e.label));
            }
            out.push_str(if e.look.is_empty() { ", solid line" } else { ", " });
            out.push_str(&e.look.join(", "));
            out.push('\n');
        }
    }
    let selected: Vec<&str> = selected
        .iter()
        .map(String::as_str)
        .filter(|id| names.contains_key(id) || edge_ids.iter().any(|e| e == id))
        .collect();
    if !selected.is_empty() {
        out.push_str(&format!("Selected: {}\n", selected.join(", ")));
    }
    out
}

fn num(v: Option<&str>) -> Option<i64> {
    v?.parse::<f64>().ok().map(|f| f.round() as i64)
}

/// A readable name for an editor style. `size` tells a circle from an ellipse.
pub(crate) fn kind_of(style: &str, size: Option<(i64, i64)>) -> String {
    let first = style.split(';').next().unwrap_or("");
    let shape = style_value(style, "shape").or(if first.contains('=') || first.is_empty() { None } else { Some(first) });
    let rounded = style.split(';').any(|p| p == "rounded=1");
    let square = size.is_some_and(|(w, h)| w > 0 && (w - h).abs() * 10 <= w);
    // Freehand pen strokes and other hand-made shapes are stored as encoded stencils.
    if shape.is_some_and(|s| s.starts_with("stencil(")) {
        return "freehand drawing".into();
    }
    let name = match shape.unwrap_or("") {
        "" if style.contains("image=") => "image",
        "" if rounded => "rounded rectangle",
        "" if square => "square",
        "" => "rectangle",
        "text" => "text",
        "ellipse" | "doubleEllipse" if square => "circle",
        "ellipse" | "doubleEllipse" => "ellipse",
        "rhombus" => "decision diamond",
        "swimlane" | "table" => "container",
        "group" => "group",
        "note" | "sticky" => "sticky note",
        "image" | "label" if style.contains("image=") => "image",
        "triangle" => "triangle",
        "hexagon" => "hexagon",
        "cylinder" | "cylinder2" | "cylinder3" | "datastore" => "cylinder (database)",
        "cloud" => "cloud",
        "parallelogram" => "parallelogram (input/output)",
        "trapezoid" => "trapezoid",
        "process" | "process2" => "subprocess",
        "document" | "tape" => "document",
        "mxgraph.flowchart.multi-document" => "multi_document",
        "manualInput" => "manual_input",
        "delay" => "delay",
        "dataStorage" | "internalStorage" => "data_store",
        "step" => "step (chevron)",
        "mxgraph.basic.star" => "star",
        "singleArrow" | "doubleArrow" | "flexArrow" => "block arrow",
        "callout" => "speech bubble",
        "actor" | "umlActor" => "person",
        "line" => "line",
        "card" => "card",
        "folder" => "folder",
        "cube" | "isoCube2" => "cube",
        "partialRectangle" => "box",
        other => return named_icon(other),
    };
    name.into()
}

/// "mxgraph.aws4.lambda" → "lambda icon (aws4)"; "mxgraph.basic.star" → "star".
fn named_icon(shape: &str) -> String {
    let parts: Vec<&str> = shape.trim_start_matches("mxgraph.").split('.').collect();
    let last = parts.last().copied().unwrap_or(shape).replace(['_', '-'], " ");
    match parts.first().copied() {
        Some("basic" | "flowchart" | "general" | "arrows2") | None => last,
        Some(set) if parts.len() > 1 => format!("{last} icon ({set})"),
        _ => last,
    }
}

/// A style's value for `key` ("fillColor" in "rounded=1;fillColor=#FFF4C2;").
fn style_value<'a>(style: &'a str, key: &str) -> Option<&'a str> {
    style.split(';').find_map(|p| p.strip_prefix(key)?.strip_prefix('='))
}

/// The colour's plain name, using the same names as the AI's colour tools; none for white,
/// "none" and the editor's defaults (most shapes are white).
fn color_name(value: &str) -> Option<&'static str> {
    let hex = value.trim().strip_prefix('#')?;
    let hex = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect::<String>() } else { hex.to_string() };
    if hex.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(&hex, 16).ok()?;
    let (r, g, b) = (((v >> 16) & 255) as f64 / 255.0, ((v >> 8) & 255) as f64 / 255.0, (v & 255) as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    if s < 0.15 || d < 0.04 {
        return match l {
            l if l > 0.93 => None,
            l if l > 0.25 => Some("gray"),
            _ => Some("black"),
        };
    }
    let h = if max == r { 60.0 * (((g - b) / d) % 6.0) } else if max == g { 60.0 * ((b - r) / d + 2.0) } else { 60.0 * ((r - g) / d + 4.0) };
    let h = (h + 360.0) % 360.0;
    Some(match h {
        h if !(12.0..345.0).contains(&h) => "red",
        h if h < 38.0 => "orange",
        h if h < 68.0 => "yellow",
        h if h < 165.0 => "green",
        h if h < 255.0 => "blue",
        h if h < 290.0 => "purple",
        _ => "pink",
    })
}

/// How an arrow looks, when it isn't a plain one-way arrow.
fn edge_look(style: &str) -> Vec<&'static str> {
    let mut look = Vec::new();
    if style_value(style, "dashed") == Some("1") {
        look.push("dashed");
    }
    let start = style_value(style, "startArrow").is_some_and(|a| a != "none");
    let end = style_value(style, "endArrow") != Some("none");
    match (start, end) {
        (true, true) => look.push("arrows both ways"),
        (false, false) => look.push("no arrowhead"),
        (true, false) => look.push("arrow points back"),
        _ => {}
    }
    look
}

/// "3 rounded rectangles, 1 sticky note, 2 files": what kinds of things the board holds.
fn tally(shapes: &[Shape]) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for s in shapes {
        let k = if s.file.is_some() { "file".to_string() } else { s.kind.clone() };
        match counts.iter_mut().find(|(n, _)| *n == k) {
            Some(c) => c.1 += 1,
            None => counts.push((k, 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    counts
        .iter()
        .map(|(k, n)| if *n == 1 { format!("1 {k}") } else { format!("{n} {}", plural(k)) })
        .collect::<Vec<_>>()
        .join(", ")
}

fn plural(kind: &str) -> String {
    // "cylinder (database)" → "cylinders (database)"
    let (word, rest) = match kind.find(" (") {
        Some(i) => (&kind[..i], &kind[i..]),
        None => (kind, ""),
    };
    let word = match word {
        "person" => "people".to_string(),
        "text" => "texts".to_string(),
        w if w.ends_with("box") || w.ends_with('s') || w.ends_with("sh") => format!("{w}es"),
        w => format!("{w}s"),
    };
    format!("{word}{rest}")
}

/// The editor labels can hold HTML: this keeps the words only.
pub fn plain_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for c in html.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let t = tag.to_ascii_lowercase();
                if t.starts_with("br") || t.starts_with("div") || t.starts_with("/div") || t.starts_with("p") {
                    out.push(' ');
                }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_the_starter_board() {
        let s = summarize(crate::board::STARTER_BOARD, &["s2".into(), "nope".into()]);
        assert!(s.contains("Shapes (3): 3 rounded rectangles"), "{s}");
        assert!(s.contains("s1 \"Sign up\" (rounded rectangle, "), "{s}");
        assert!(s.contains(") at 80,120"), "{s}");
        assert!(s.contains("s1 \"Sign up\" → s2"), "{s}");
        assert!(s.contains("Selected: s2\n"));
        assert!(!s.contains("nope"));
    }

    #[test]
    fn reads_files_html_labels_and_edge_labels() {
        let xml = r#"<mxfile><diagram><mxGraphModel><root>
          <mxCell id="0"/><mxCell id="1" parent="0"/>
          <UserObject label="pricing.md" patoboard-file="notes/pricing.md" id="f1">
            <mxCell style="shape=image;" vertex="1" parent="1"><mxGeometry x="1" y="2" width="3" height="4" as="geometry"/></mxCell>
          </UserObject>
          <mxCell id="a" value="&lt;b&gt;Pay&lt;/b&gt;&lt;br&gt;now &amp;amp; later" style="ellipse;" vertex="1" parent="1"><mxGeometry x="0" y="0" as="geometry"/></mxCell>
          <mxCell id="e" edge="1" source="a" target="f1" parent="1"/>
          <mxCell id="l" value="reads" style="edgeLabel;" vertex="1" parent="e"/>
        </root></mxGraphModel></diagram></mxfile>"#;
        let s = summarize(xml, &[]);
        assert!(s.contains("f1 file: notes/pricing.md"), "{s}");
        assert!(s.contains("a \"Pay now & later\" (ellipse)"), "{s}");
        assert!(s.contains("1 ellipse, 1 file") || s.contains("1 file, 1 ellipse"), "{s}");
        assert!(s.contains("a \"Pay now & later\" → f1 \"pricing.md\", labelled \"reads\", solid line"), "{s}");
        assert_eq!(summarize(crate::board::EMPTY_BOARD, &[]), "The board is empty.");
    }

    #[test]
    fn names_kinds_colours_sizes_and_arrow_styles() {
        let xml = r#"<mxfile><diagram><mxGraphModel><root>
          <mxCell id="0"/><mxCell id="1" parent="0"/>
          <mxCell id="n" value="Ask legal" style="shape=note;size=16;whiteSpace=wrap;html=1;fillColor=#FFE58A;strokeColor=#E6C34A;" vertex="1" parent="1"><mxGeometry x="10" y="20" width="160" height="120" as="geometry"/></mxCell>
          <mxCell id="c" value="" style="ellipse;fillColor=#DDEBFF;" vertex="1" parent="1"><mxGeometry x="0" y="0" width="80" height="80" as="geometry"/></mxCell>
          <mxCell id="d" value="OK?" style="rhombus;whiteSpace=wrap;html=1;" vertex="1" parent="1"><mxGeometry x="0" y="0" width="140" height="90" as="geometry"/></mxCell>
          <mxCell id="db" value="Users" style="shape=cylinder3;whiteSpace=wrap;fillColor=#d5e8d4;" vertex="1" parent="1"><mxGeometry x="0" y="0" width="60" height="80" as="geometry"/></mxCell>
          <mxCell id="p" value="" style="shape=stencil(tZRNb4MwDIbv/AoeX0oT2qVq1aQrKVr7a7FpAkXc29yuG76d+v8v3m5ghZ+/hu8n);strokeColor=#D0393E;fillColor=none;" vertex="1" parent="1"><mxGeometry x="0" y="0" width="100" height="40" as="geometry"/></mxCell>
          <mxCell id="i" value="" style="shape=mxgraph.aws4.lambda;" vertex="1" parent="1"><mxGeometry x="0" y="0" width="48" height="48" as="geometry"/></mxCell>
          <mxCell id="e1" style="endArrow=none;dashed=1;" edge="1" source="n" target="c" parent="1"/>
          <mxCell id="e2" style="startArrow=classic;endArrow=classic;" edge="1" source="c" target="d" parent="1"/>
        </root></mxGraphModel></diagram></mxfile>"#;
        let s = summarize(xml, &[]);
        assert!(s.contains("n \"Ask legal\" (sticky note, yellow, 160×120) at 10,20"), "{s}");
        assert!(s.contains("c (circle, blue, 80×80)"), "{s}");
        assert!(s.contains("d \"OK?\" (decision diamond, 140×90)"), "{s}");
        assert!(s.contains("db \"Users\" (cylinder (database), green, 60×80)"), "{s}");
        assert!(s.contains("p (freehand drawing, red, 100×40)") && !s.contains("stencil"), "{s}");
        assert!(s.contains("i (lambda icon (aws4), 48×48)"), "{s}");
        assert!(s.contains("n \"Ask legal\" → c (circle), dashed, no arrowhead"), "{s}");
        assert!(s.contains("c (circle) → d \"OK?\", arrows both ways"), "{s}");
        assert!(s.contains("Shapes (6): 1 sticky note, 1 circle"), "{s}");
    }

    #[test]
    fn names_colours_like_the_colour_tools() {
        for (hex, name) in [("#FFF4C2", Some("yellow")), ("#FFE3C2", Some("orange")), ("#FFD9D6", Some("red")), ("#FFE0EF", Some("pink")),
            ("#EBE3FF", Some("purple")), ("#DDEBFF", Some("blue")), ("#DDF5E6", Some("green")), ("#EEEDEA", Some("gray")), ("#8E8A83", Some("gray")),
            ("#FFFFFF", None), ("#000", Some("black")), ("none", None)] {
            assert_eq!(color_name(hex), name, "{hex}");
        }
    }
}
