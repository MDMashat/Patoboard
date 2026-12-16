//! Reading and writing a board's board XML.

use std::io;
use std::path::Path;

/// The board a new project starts with: a tiny sign-up flow to try the AI cursor on.
pub const STARTER_BOARD: &str = r#"<mxfile host="Patoboard">
  <diagram id="main" name="Main">
    <mxGraphModel dx="1000" dy="700" grid="1" gridSize="10" guides="1" tooltips="1" connect="1" arrows="1" fold="1" page="0" pageScale="1" math="0" shadow="0">
      <root>
        <mxCell id="0"/>
        <mxCell id="1" parent="0"/>
        <mxCell id="s1" value="Sign up" style="rounded=1;whiteSpace=wrap;html=1;" vertex="1" parent="1">
          <mxGeometry x="80" y="120" width="150" height="56" as="geometry"/>
        </mxCell>
        <mxCell id="s2" value="Verify email" style="rounded=1;whiteSpace=wrap;html=1;" vertex="1" parent="1">
          <mxGeometry x="310" y="120" width="150" height="56" as="geometry"/>
        </mxCell>
        <mxCell id="s3" value="Create first project" style="rounded=1;whiteSpace=wrap;html=1;fillColor=#FFF6E5;" vertex="1" parent="1">
          <mxGeometry x="540" y="120" width="170" height="56" as="geometry"/>
        </mxCell>
        <mxCell id="e1" style="edgeStyle=orthogonalEdgeStyle;html=1;" edge="1" parent="1" source="s1" target="s2">
          <mxGeometry relative="1" as="geometry"/>
        </mxCell>
        <mxCell id="e2" style="edgeStyle=orthogonalEdgeStyle;html=1;" edge="1" parent="1" source="s2" target="s3">
          <mxGeometry relative="1" as="geometry"/>
        </mxCell>
      </root>
    </mxGraphModel>
  </diagram>
</mxfile>
"#;

/// A new, empty board.
pub const EMPTY_BOARD: &str = r#"<mxfile host="Patoboard">
  <diagram id="main" name="Main">
    <mxGraphModel grid="1" gridSize="10" guides="1" tooltips="1" connect="1" arrows="1" fold="1" page="0" pageScale="1" math="0" shadow="0">
      <root>
        <mxCell id="0"/>
        <mxCell id="1" parent="0"/>
      </root>
    </mxGraphModel>
  </diagram>
</mxfile>
"#;

/// Loads a board, writing the starter board first if the file does not exist yet.
pub fn load_or_create(path: &Path) -> io::Result<String> {
    if !path.exists() {
        save(path, STARTER_BOARD)?;
    }
    std::fs::read_to_string(path)
}

/// Saves a board atomically, so a crash in the middle never leaves a half-written board.
pub fn save(path: &Path, xml: &str) -> io::Result<()> {
    if !xml.trim_start().starts_with('<') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a board file"));
    }
    crate::util::write_atomic(path, xml.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_starter_board_then_round_trips_saves() {
        let dir = std::env::temp_dir().join(format!("patoboard-board-{}", std::process::id()));
        let path = dir.join("main.patoboard/diagram.drawio");

        let first = load_or_create(&path).unwrap();
        assert!(first.contains("Create first project"));

        save(&path, "<mxfile><diagram id=\"x\"/></mxfile>").unwrap();
        assert_eq!(load_or_create(&path).unwrap(), "<mxfile><diagram id=\"x\"/></mxfile>");
        assert!(!path.with_extension("drawio.tmp").exists());
        assert!(EMPTY_BOARD.contains("<root>"));

        assert!(save(&path, "garbage").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
