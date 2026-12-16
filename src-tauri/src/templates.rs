//! Board templates: built-in ones (made here, so they are always valid board XML) and your
//! own: any `.patoboard` board file (exported from Patoboard) in `~/Library/Application Support/Patoboard/templates/`.

use std::path::Path;

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Template {
    pub id: String,
    pub name: String,
    pub description: String,
    /// "built-in" or "yours".
    pub source: &'static str,
}

const BUILT_IN: &[(&str, &str, &str)] = &[
    ("blank", "Blank", "An empty board."),
    ("mind-map", "Mind map", "A central idea with six branches."),
    ("swot", "SWOT", "Strengths, weaknesses, opportunities and threats."),
    ("lean-canvas", "Lean canvas", "The nine boxes of a one-page business plan."),
    ("kanban", "Kanban", "To do, Doing and Done columns with cards."),
    ("user-flow", "User flow", "Start, steps, a decision and the end."),
];

/// All templates: built-in first, then yours (by file name).
pub fn list(app_dir: &Path) -> Vec<Template> {
    let mut out: Vec<Template> = BUILT_IN
        .iter()
        .map(|(id, name, d)| Template { id: (*id).into(), name: (*name).into(), description: (*d).into(), source: "built-in" })
        .collect();
    let mut own: Vec<Template> = std::fs::read_dir(app_dir.join("templates"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            // Board files exported from Patoboard (.patoboard); older ones keep working.
            if !matches!(p.extension().and_then(|x| x.to_str()), Some("patoboard" | "drawio")) {
                return None;
            }
            let stem = p.file_stem()?.to_str()?.to_string();
            Some(Template { id: format!("file:{stem}"), name: stem, description: "Your template".into(), source: "yours" })
        })
        .collect();
    own.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out.extend(own);
    out
}

/// The XML of a template.
pub fn xml(app_dir: &Path, id: &str) -> std::io::Result<String> {
    if let Some(name) = id.strip_prefix("file:") {
        if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad template"));
        }
        let dir = app_dir.join("templates");
        let file = ["patoboard", "drawio"].iter().map(|x| dir.join(format!("{name}.{x}"))).find(|p| p.is_file()).unwrap_or(dir.join(format!("{name}.patoboard")));
        let text = std::fs::read_to_string(file)?;
        if !text.trim_start().starts_with('<') {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a board file"));
        }
        return Ok(text);
    }
    let mut b = Builder::default();
    match id {
        "blank" => {}
        "mind-map" => {
            let c = b.shape("Central idea", 380, 250, 200, 90, "ellipse;whiteSpace=wrap;html=1;fillColor=#FFF4D6;strokeColor=#E0860B;fontStyle=1;fontSize=15;");
            let spots = [(80, 80), (380, 40), (680, 80), (80, 400), (380, 450), (680, 400)];
            for (i, (x, y)) in spots.iter().enumerate() {
                let n = b.shape(&format!("Branch {}", i + 1), *x, *y, 160, 50, "rounded=1;whiteSpace=wrap;html=1;arcSize=40;");
                b.edge(&c, &n, "curved=1;endArrow=none;html=1;strokeWidth=2;strokeColor=#E0860B;");
            }
        }
        "swot" => {
            let q = [
                ("Strengths", "What we do well", 40, 40, "#DDF5E6", "#2F9E6B"),
                ("Weaknesses", "Where we fall short", 460, 40, "#FFD9D6", "#D0393E"),
                ("Opportunities", "What we could use", 40, 360, "#DDEBFF", "#3B7BD9"),
                ("Threats", "What could hurt us", 460, 360, "#FFE3C2", "#E0860B"),
            ];
            for (title, hint, x, y, fill, stroke) in q {
                b.shape(
                    &format!("<b>{title}</b><br><span style=\"color:#8E8A83\">{hint}</span><br><br>• <br>• "),
                    x, y, 400, 300,
                    &format!("rounded=1;arcSize=4;whiteSpace=wrap;html=1;align=left;verticalAlign=top;spacing=14;fontSize=14;fillColor={fill};strokeColor={stroke};"),
                );
            }
        }
        "lean-canvas" => {
            let style = "rounded=1;arcSize=3;whiteSpace=wrap;html=1;align=left;verticalAlign=top;spacing=12;fillColor=#FFFFFF;strokeColor=#C9C5BD;";
            let w = 200;
            let boxes = [
                ("Problem", "Top 3 problems", 0, 0, w, 400),
                ("Solution", "Top 3 features", w, 0, w, 200),
                ("Key metrics", "What you measure", w, 200, w, 200),
                ("Unique value proposition", "One clear message", 2 * w, 0, w, 400),
                ("Unfair advantage", "Can't be copied", 3 * w, 0, w, 200),
                ("Channels", "Path to customers", 3 * w, 200, w, 200),
                ("Customer segments", "Target customers", 4 * w, 0, w, 400),
                ("Cost structure", "Fixed and variable costs", 0, 400, 5 * w / 2, 160),
                ("Revenue streams", "How you make money", 5 * w / 2, 400, 5 * w / 2, 160),
            ];
            for (t, hint, x, y, bw, bh) in boxes {
                b.shape(&format!("<b>{t}</b><br><span style=\"color:#8E8A83\">{hint}</span>"), x + 40, y + 40, bw, bh, style);
            }
        }
        "kanban" => {
            let cols = [("To do", "#F0EDE7"), ("Doing", "#FFF4D6"), ("Done", "#DDF5E6")];
            for (i, (t, fill)) in cols.iter().enumerate() {
                let x = 40 + i as i32 * 300;
                b.shape(&format!("<b>{t}</b>"), x, 40, 270, 520,
                    &format!("rounded=1;arcSize=3;whiteSpace=wrap;html=1;verticalAlign=top;spacingTop=8;fillColor={fill};strokeColor=none;fontSize=14;"));
                let cards = if i == 0 { 2 } else { 1 };
                for c in 0..cards {
                    b.shape(&format!("Card {}", c + 1), x + 15, 90 + c * 90, 240, 70,
                        "rounded=1;arcSize=8;whiteSpace=wrap;html=1;align=left;verticalAlign=top;spacing=10;fillColor=#FFFFFF;strokeColor=#D9D5CE;");
                }
            }
        }
        "user-flow" => {
            let s = b.shape("Start", 60, 160, 110, 50, "ellipse;whiteSpace=wrap;html=1;fillColor=#DDF5E6;strokeColor=#2F9E6B;");
            let a = b.shape("Step 1", 230, 155, 150, 60, "rounded=1;whiteSpace=wrap;html=1;");
            let d = b.shape("Decision?", 440, 140, 140, 90, "rhombus;whiteSpace=wrap;html=1;fillColor=#FFF4D6;strokeColor=#E0860B;");
            let y = b.shape("Step 2", 650, 155, 150, 60, "rounded=1;whiteSpace=wrap;html=1;");
            let n = b.shape("Other path", 435, 300, 150, 60, "rounded=1;whiteSpace=wrap;html=1;");
            let e = b.shape("End", 860, 160, 110, 50, "ellipse;whiteSpace=wrap;html=1;fillColor=#FFD9D6;strokeColor=#D0393E;");
            let st = "edgeStyle=orthogonalEdgeStyle;rounded=1;html=1;";
            b.edge(&s, &a, st);
            b.edge(&a, &d, st);
            b.edge_labelled(&d, &y, "Yes", st);
            b.edge_labelled(&d, &n, "No", st);
            b.edge(&y, &e, st);
        }
        _ => return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "unknown template")),
    }
    Ok(b.finish())
}

/// Escapes text for an XML attribute.
pub fn attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\n', "&#10;")
}

#[derive(Default)]
struct Builder {
    cells: String,
    n: usize,
}

impl Builder {
    fn id(&mut self) -> String {
        self.n += 1;
        format!("t{}", self.n)
    }

    fn shape(&mut self, label: &str, x: i32, y: i32, w: i32, h: i32, style: &str) -> String {
        let id = self.id();
        self.cells.push_str(&format!(
            "        <mxCell id=\"{id}\" value=\"{}\" style=\"{}\" vertex=\"1\" parent=\"1\">\n          <mxGeometry x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" as=\"geometry\"/>\n        </mxCell>\n",
            attr(label), attr(style)
        ));
        id
    }

    fn edge(&mut self, from: &str, to: &str, style: &str) {
        self.edge_labelled(from, to, "", style);
    }

    fn edge_labelled(&mut self, from: &str, to: &str, label: &str, style: &str) {
        let id = self.id();
        self.cells.push_str(&format!(
            "        <mxCell id=\"{id}\" value=\"{}\" style=\"{}\" edge=\"1\" parent=\"1\" source=\"{from}\" target=\"{to}\">\n          <mxGeometry relative=\"1\" as=\"geometry\"/>\n        </mxCell>\n",
            attr(label), attr(style)
        ));
    }

    fn finish(self) -> String {
        format!(
            "<mxfile host=\"Patoboard\">\n  <diagram id=\"main\" name=\"Main\">\n    <mxGraphModel grid=\"1\" gridSize=\"10\" guides=\"1\" tooltips=\"1\" connect=\"1\" arrows=\"1\" fold=\"1\" page=\"0\" pageScale=\"1\" math=\"0\" shadow=\"0\">\n      <root>\n        <mxCell id=\"0\"/>\n        <mxCell id=\"1\" parent=\"0\"/>\n{}      </root>\n    </mxGraphModel>\n  </diagram>\n</mxfile>\n",
            self.cells
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_template_is_valid_xml() {
        let dir = std::env::temp_dir().join(format!("patoboard-tpl-{}", crate::util::short_id()));
        std::fs::create_dir_all(dir.join("templates")).unwrap();
        std::fs::write(dir.join("templates/My retro.drawio"), crate::board::EMPTY_BOARD).unwrap();
        let all = list(&dir);
        assert_eq!(all.len(), BUILT_IN.len() + 1);
        assert_eq!(all.last().unwrap().id, "file:My retro");
        for t in &all {
            let x = xml(&dir, &t.id).unwrap();
            roxmltree::Document::parse(&x).unwrap_or_else(|e| panic!("{}: {e}", t.id));
        }
        let swot = crate::summary::summarize(&xml(&dir, "swot").unwrap(), &[]);
        assert!(swot.contains("Strengths") && swot.contains("Threats"), "{swot}");
        let flow = crate::summary::summarize(&xml(&dir, "user-flow").unwrap(), &[]);
        assert!(flow.contains("\"Yes\""), "{flow}");
        assert!(xml(&dir, "nope").is_err());
        assert!(xml(&dir, "file:../secret").is_err());
    }
}
