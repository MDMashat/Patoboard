//! Export: boards as PNG, PDF, SVG or board (`.patoboard`) files, a session as Markdown, and the whole
//! project as a zip. Paths come from the Save dialog the user answered.

use std::io;
use std::path::Path;

use crate::project::Session;
use crate::util;

/// Writes exported bytes (given as base64) to a file the user chose.
pub fn save_base64(path: &Path, data: &str) -> io::Result<()> {
    let bytes = decode_base64(data).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad export data"))?;
    util::write_atomic(path, &bytes)
}

/// Turns a PNG into a one-page PDF. The image is the board drawn at 2×, so the page is half
/// its size in points (it prints at the board's own size, sharp on screen and paper).
pub fn png_to_pdf(png_path: &Path, pdf: &Path) -> io::Result<()> {
    let mut decoder = png::Decoder::new(std::fs::File::open(png_path)?);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(io::Error::other)?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(io::Error::other)?;
    let (w, h) = (info.width as usize, info.height as usize);
    let px = &buf[..info.buffer_size()];
    // Colour and transparency as separate images (PDF keeps the alpha in a "soft mask").
    let (mut rgb, mut alpha) = (Vec::with_capacity(w * h * 3), Vec::with_capacity(w * h));
    match info.color_type {
        png::ColorType::Rgba => px.chunks_exact(4).for_each(|p| { rgb.extend_from_slice(&p[..3]); alpha.push(p[3]); }),
        png::ColorType::Rgb => px.chunks_exact(3).for_each(|p| { rgb.extend_from_slice(p); alpha.push(255); }),
        png::ColorType::GrayscaleAlpha => px.chunks_exact(2).for_each(|p| { rgb.extend_from_slice(&[p[0]; 3]); alpha.push(p[1]); }),
        _ => px.iter().for_each(|&g| { rgb.extend_from_slice(&[g; 3]); alpha.push(255); }),
    }
    let squeeze = |data: &[u8]| -> io::Result<Vec<u8>> {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(data)?;
        z.finish()
    };
    let (rgb, alpha) = (squeeze(&rgb)?, squeeze(&alpha)?);
    let (pw, ph) = ((w as f64 / 2.0).max(1.0), (h as f64 / 2.0).max(1.0));
    let content = format!("q {pw:.2} 0 0 {ph:.2} 0 0 cm /Im0 Do Q");

    let mut out: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |out: &mut Vec<u8>, head: String, stream: Option<&[u8]>| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{head}\n", offsets.len()).as_bytes());
        if let Some(data) = stream {
            out.extend_from_slice(b"stream\n");
            out.extend_from_slice(data);
            out.extend_from_slice(b"\nendstream\n");
        }
        out.extend_from_slice(b"endobj\n");
    };
    object(&mut out, "<< /Type /Catalog /Pages 2 0 R >>".into(), None);
    object(&mut out, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(), None);
    object(&mut out, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>"), None);
    object(&mut out, format!("<< /Length {} >>", content.len()), Some(content.as_bytes()));
    object(&mut out, format!("<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 \
        /Filter /FlateDecode /SMask 6 0 R /Length {} >>", rgb.len()), Some(&rgb));
    object(&mut out, format!("<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 8 \
        /Filter /FlateDecode /Length {} >>", alpha.len()), Some(&alpha));
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1).as_bytes());
    util::write_atomic(pdf, &out)
}

/// A session as Markdown: the conversation, the AI's board edits and the files it used.
pub fn session_markdown(s: &Session, project: &str) -> String {
    let mut md = format!("# {}\n\n_{} · {} · exported from Patoboard_\n\n", s.title.trim(), project, util::date_string(s.created));
    if let Some(sum) = &s.summary {
        md.push_str(&format!("> {}\n\n", sum.trim()));
    }
    for m in &s.messages {
        if m.role == "topic" {
            md.push_str(&format!("---\n\n## {}\n\n", if m.text.trim().is_empty() { "New topic" } else { m.text.trim() }));
            continue;
        }
        let who = if m.role == "user" { "You".to_string() } else { m.model.clone().unwrap_or_else(|| "AI".into()) };
        md.push_str(&format!("### {who}\n\n{}\n", m.text.trim()));
        if m.stopped {
            md.push_str("\n_(stopped)_\n");
        }
        if !m.edits.is_empty() {
            md.push_str("\nBoard edits:\n");
            for e in &m.edits {
                md.push_str(&format!("- {e}\n"));
            }
        }
        if !m.sources.is_empty() {
            md.push_str(&format!("\nUsed: {}\n", m.sources.join(", ")));
        }
        md.push('\n');
    }
    md
}

/// Zips the project folder (with `.pboard/`). The history is left out unless asked for, and
/// the search index always is (it is rebuilt by itself). Symbolic links are skipped.
pub fn project_zip(root: &Path, out: &Path, with_history: bool) -> io::Result<()> {
    let name = root.file_name().ok_or_else(|| io::Error::other("no folder name"))?.to_string_lossy().to_string();
    if out.starts_with(root) {
        return Err(io::Error::other("Save the zip outside the project folder."));
    }
    let skip = |rel: &Path| -> bool {
        let s = rel.to_string_lossy().replace('\\', "/");
        let file = rel.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        s.starts_with(".pboard/index") || (!with_history && s.starts_with(".pboard/history.git"))
            || file == ".DS_Store" || file.ends_with(".tmp") || file.ends_with(".part")
    };
    let tmp = out.with_extension("zip.part");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&tmp)?);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let path = e.path();
            let Ok(rel) = path.strip_prefix(root) else { continue };
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() || skip(rel) {
                continue;
            }
            let inside = format!("{name}/{}", rel.to_string_lossy().replace('\\', "/"));
            if meta.is_dir() {
                zip.add_directory(format!("{inside}/"), options).map_err(io::Error::other)?;
                stack.push(path);
            } else {
                zip.start_file(inside, options).map_err(io::Error::other)?;
                io::copy(&mut std::fs::File::open(&path)?, &mut zip)?;
            }
        }
    }
    zip.finish().map_err(io::Error::other)?;
    std::fs::rename(&tmp, out)
}

/// Standard base64 (for data URIs).
pub fn encode_base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn decode_base64(s: &str) -> Option<Vec<u8>> {
    // A data URI ("data:image/png;base64,…") is accepted as it is.
    let s = s.rsplit(',').next()?.trim();
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let clean: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Project;

    #[test]
    fn encodes_base64_like_the_standard() {
        assert_eq!(encode_base64(b"Man"), "TWFu");
        assert_eq!(encode_base64(b"Ma"), "TWE=");
        assert_eq!(encode_base64(b"M"), "TQ==");
    }

    #[test]
    fn decodes_base64_and_data_uris() {
        assert_eq!(decode_base64("TWFu").unwrap(), b"Man");
        assert_eq!(decode_base64("TWE=").unwrap(), b"Ma");
        assert_eq!(decode_base64("data:text/plain;base64,TQ==").unwrap(), b"M");
        assert!(decode_base64("@@@").is_none());
    }

    #[test]
    fn exports_sessions_and_zips() {
        let root = std::env::temp_dir().join(format!("patoboard-export-{}", util::short_id())).join("projectA");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("notes.md"), "hi").unwrap();
        let p = Project::open(&root).unwrap();
        let s = p.create_session("New session").unwrap();
        p.add_message(&s.id, "user", "Add a resend step", None).unwrap();
        let mut s = p.add_answer(&s.id, "Done.", "Qwen3 8B", false, &["Add “Resend link”".into()], &["spec.pdf".into()], None).unwrap();
        s.summary = Some("Added a resend step.".into());
        let md = session_markdown(&s, "projectA");
        assert!(md.starts_with("# Add a resend step\n"), "{md}");
        assert!(md.contains("### You\n\nAdd a resend step"));
        assert!(md.contains("### Qwen3 8B\n\nDone."));
        assert!(md.contains("- Add “Resend link”"));
        assert!(md.contains("Used: spec.pdf"));
        assert!(md.contains("> Added a resend step."));

        let zip = root.parent().unwrap().join("out.zip");
        crate::history::History::open(&root).unwrap().commit("you", "x").unwrap();
        project_zip(&root, &zip, false).unwrap();
        let names = |z: &Path| { let a = zip::ZipArchive::new(std::fs::File::open(z).unwrap()).unwrap(); a.file_names().map(String::from).collect::<Vec<_>>().join("\n") };
        let list = names(&zip);
        assert!(list.contains("projectA/notes.md") && list.contains("projectA/.pboard/project.json"), "{list}");
        assert!(!list.contains("history.git"), "{list}");
        project_zip(&root, &zip, true).unwrap();
        let list = names(&zip);
        assert!(list.contains("history.git"));
        assert!(project_zip(&root, &root.join("in.zip"), false).is_err());
    }

    /// `PATOBOARD_PNG=… PATOBOARD_PDF=… cargo test real_pdf -- --ignored`: converts a real image.
    #[test]
    #[ignore]
    fn real_pdf() {
        png_to_pdf(Path::new(&std::env::var("PATOBOARD_PNG").unwrap()), Path::new(&std::env::var("PATOBOARD_PDF").unwrap())).unwrap();
    }

    #[test]
    fn makes_a_pdf_from_a_png() {
        let dir = std::env::temp_dir().join(format!("patoboard-pdf-{}", util::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png_path = dir.join("board.png");
        {
            let mut e = png::Encoder::new(std::fs::File::create(&png_path).unwrap(), 4, 2);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(&[200u8; 4 * 2 * 4]).unwrap();
        }
        let pdf = dir.join("board.pdf");
        png_to_pdf(&png_path, &pdf).unwrap();
        let bytes = std::fs::read(&pdf).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("%PDF-1.4") && text.trim_end().ends_with("%%EOF"));
        assert!(text.contains("/MediaBox [0 0 2.00 1.00]") && text.contains("/SMask 6 0 R"), "{text}");
        // The cross-reference table points at each object.
        let xref: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(bytes[xref..].starts_with(b"xref"));
    }
}
