//! Downloads big files (models, the AI engine) with resume and a checksum check.
//!
//! The file grows as `<name>.part`; stopping keeps it, and the next start asks the
//! server for the rest only. When it is complete its SHA-256 is checked, then it is
//! renamed to its real name, so a half or damaged download is never used.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

pub const PAUSED: &str = "Paused";

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("Patoboard/0.1")
        .connect_timeout(Duration::from_secs(20))
        .build()
        .expect("http client")
}

/// Hashes what is already in the `.part` file, on a worker thread (it can be gigabytes).
async fn hash_existing(part: &Path) -> Result<(Sha256, u64), String> {
    let part = part.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut hasher = Sha256::new();
        let mut len = 0u64;
        if let Ok(mut f) = std::fs::File::open(&part) {
            let mut buf = vec![0u8; 8 << 20];
            loop {
                let n = f.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                len += n as u64;
            }
        }
        Ok((hasher, len))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Downloads `url` to `dest`. `size` and `sha256` are checked when known.
/// `progress(done, total)` is called a few times a second.
pub async fn download(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    size: Option<u64>,
    sha256: Option<&str>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<(), String> {
    let part = {
        let mut p = dest.as_os_str().to_owned();
        p.push(".part");
        std::path::PathBuf::from(p)
    };
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let (mut hasher, mut done) = hash_existing(&part).await?;
    if size.is_some_and(|s| done > s) {
        // Longer than the real file: something is wrong with it, start again.
        std::fs::remove_file(&part).map_err(|e| e.to_string())?;
        (hasher, done) = (Sha256::new(), 0);
    }

    let complete = size.is_some_and(|s| done == s && s > 0);
    if !complete {
        let mut req = client.get(url);
        if done > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={done}-"));
        }
        let mut resp = req.send().await.map_err(|e| format!("Could not connect: {e}"))?;
        let status = resp.status();
        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && done > 0 {
            // The server says there is nothing more: the part file is already whole.
        } else if !status.is_success() {
            return Err(match status.as_u16() {
                401 | 403 => "This file needs a Hugging Face account or license (a gated model).".into(),
                404 => "The file was not found on the server.".into(),
                _ => format!("The server answered {status}"),
            });
        } else {
            if status != reqwest::StatusCode::PARTIAL_CONTENT && done > 0 {
                // The server ignored the resume request and sends the whole file again.
                (hasher, done) = (Sha256::new(), 0);
            }
            let total = size.unwrap_or(done + resp.content_length().unwrap_or(0));
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(done > 0)
                .truncate(done == 0)
                .open(&part)
                .map_err(|e| e.to_string())?;
            progress(done, total);
            let mut last = Instant::now();
            loop {
                if cancel.load(Ordering::Relaxed) {
                    file.flush().map_err(|e| e.to_string())?;
                    return Err(PAUSED.into());
                }
                let chunk = match tokio::time::timeout(Duration::from_secs(60), resp.chunk()).await {
                    Err(_) => return Err("The download stalled. Press Resume to continue.".into()),
                    Ok(Err(e)) => return Err(format!("The connection dropped ({e}). Press Resume to continue.")),
                    Ok(Ok(None)) => break,
                    Ok(Ok(Some(c))) => c,
                };
                file.write_all(&chunk).map_err(|e| format!("Could not save: {e}"))?;
                hasher.update(&chunk);
                done += chunk.len() as u64;
                if last.elapsed() > Duration::from_millis(250) {
                    progress(done, total);
                    last = Instant::now();
                }
            }
            file.flush().map_err(|e| e.to_string())?;
            progress(done, total.max(done));
        }
    }

    if let Some(s) = size {
        if done != s {
            return Err(format!("The download is incomplete ({done} of {s} bytes). Press Resume to continue."));
        }
    }
    if let Some(expected) = sha256 {
        let got = format!("{:x}", hasher.finalize());
        if !got.eq_ignore_ascii_case(expected) {
            let _ = std::fs::remove_file(&part);
            return Err("The downloaded file is damaged (checksum mismatch) and was deleted. Try again.".into());
        }
    }
    std::fs::rename(&part, dest).map_err(|e| e.to_string())
}

/// Asks Hugging Face for a file's size and SHA-256 without downloading it.
pub async fn hf_file_info(client: &reqwest::Client, url: &str) -> Result<(u64, Option<String>), String> {
    // Hugging Face puts the file's size and hash on its redirect, so the redirect is not followed.
    let no_redirect = reqwest::Client::builder()
        .user_agent("Patoboard/0.1")
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let resp = no_redirect.head(url).send().await.map_err(|e| format!("Could not reach Hugging Face: {e}"))?;
    let status = resp.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err("This model is gated: accept its license on Hugging Face first.".into());
    }
    if status.as_u16() == 404 {
        return Err("No such file on Hugging Face.".into());
    }
    let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(String::from);
    let size = header("x-linked-size").and_then(|s| s.parse().ok());
    let sha = header("x-linked-etag").map(|s| s.trim_matches('"').to_string()).filter(|s| s.len() == 64);
    match size {
        Some(size) => Ok((size, sha)),
        None => {
            // Not a big (LFS) file: fall back to the plain length.
            let resp = client.head(url).send().await.map_err(|e| e.to_string())?;
            Ok((resp.content_length().unwrap_or(0), sha))
        }
    }
}
