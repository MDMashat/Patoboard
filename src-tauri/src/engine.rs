//! The AI engine: llama.cpp's `llama-server`, run as a separate process on a local port.
//!
//! Patoboard starts it with the chosen model the first time you ask something, keeps it
//! running while the app is open, and stops it when the app quits or the model changes.
//! The engine comes from (first found wins): Patoboard's own folder (downloaded from
//! llama.cpp's GitHub releases), an Atomic Chat install, or Homebrew.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::download;

#[derive(Clone, Debug, Serialize)]
pub struct EngineInfo {
    pub path: PathBuf,
    /// "patoboard", "atomic-chat" or "homebrew".
    pub source: String,
}

/// Finds a `llama-server` to use.
pub fn find(app_dir: &Path, home: &Path) -> Option<EngineInfo> {
    let mut candidates: Vec<(PathBuf, &str)> = Vec::new();
    // Bundled inside Patoboard.app, next to the program.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push((dir.join(SERVER), "patoboard"));
        }
    }
    let mut own = Vec::new();
    find_named(&app_dir.join("engine"), 4, &mut own);
    own.sort();
    // Newest release folder last in name order (b13304 > b13298).
    candidates.extend(own.into_iter().rev().map(|p| (p, "patoboard")));
    candidates.push((
        PathBuf::from("/Applications/Atomic Chat.app/Contents/Resources/resources/llamacpp-backend/build/bin/llama-server"),
        "atomic-chat",
    ));
    let mut atomic = Vec::new();
    find_named(&home.join("Library/Application Support/Atomic Chat/data/llamacpp/backends"), 5, &mut atomic);
    candidates.extend(atomic.into_iter().map(|p| (p, "atomic-chat")));
    candidates.push((PathBuf::from("/opt/homebrew/bin/llama-server"), "homebrew"));
    candidates.push((PathBuf::from("/usr/local/bin/llama-server"), "homebrew"));
    candidates
        .into_iter()
        .find(|(p, _)| p.is_file())
        .map(|(path, source)| EngineInfo { path, source: source.into() })
}

/// The engine program's file name on this system.
const SERVER: &str = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };

fn find_named(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() && depth > 0 {
            find_named(&p, depth - 1, out);
        } else if e.file_name() == SERVER {
            out.push(p);
        }
    }
}

/// The name part of llama.cpp's release download for this system and processor
/// ("llama-b1234-bin-macos-arm64.zip"); the CPU builds on Linux and Windows run everywhere.
fn release_name() -> &'static str {
    let arm = cfg!(target_arch = "aarch64");
    if cfg!(target_os = "macos") {
        if arm { "macos-arm64" } else { "macos-x64" }
    } else if cfg!(windows) {
        if arm { "win-cpu-arm64" } else { "win-cpu-x64" }
    } else if arm {
        "ubuntu-arm64"
    } else {
        "ubuntu-x64"
    }
}

/// Downloads the newest llama.cpp release for this computer into `<app_dir>/engine/<release>/`.
pub async fn download_engine(
    client: &reqwest::Client,
    app_dir: &Path,
    cancel: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<EngineInfo, String> {
    let arch = release_name();
    let releases: serde_json::Value = client
        .get("https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=10")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Could not reach GitHub: {e}"))?
        .json()
        .await
        .map_err(|e| format!("GitHub sent something unexpected: {e}"))?;
    let (tag, name, url, size) = releases
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|r| {
            let asset = r["assets"].as_array()?.iter().find(|a| {
                let n = a["name"].as_str().unwrap_or("");
                n.contains(&format!("bin-{arch}")) && (n.ends_with(".tar.gz") || n.ends_with(".zip"))
            })?;
            Some((
                r["tag_name"].as_str()?.to_string(),
                asset["name"].as_str()?.to_string(),
                asset["browser_download_url"].as_str()?.to_string(),
                asset["size"].as_u64(),
            ))
        })
        .ok_or("The AI engine for this computer could not be found online. Try again later.")?;
    if !url.starts_with("https://github.com/ggml-org/llama.cpp/releases/download/") {
        return Err("Unexpected download address for the engine.".into());
    }

    let dir = app_dir.join("engine");
    let archive = dir.join(&name);
    download::download(client, &url, &archive, size, None, cancel, progress).await?;
    let out = dir.join(&tag);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    if name.ends_with(".zip") {
        unzip(&archive, &out).map_err(|e| format!("Could not unpack the engine: {e}"))?;
    } else {
        let status = Command::new("tar").arg("-xzf").arg(&archive).arg("-C").arg(&out).status().map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("Could not unpack the engine.".into());
        }
    }
    let _ = std::fs::remove_file(&archive);
    let mut found = Vec::new();
    find_named(&out, 4, &mut found);
    let path = found.into_iter().next().ok_or("The engine download is incomplete. Try again.")?;
    Ok(EngineInfo { path, source: "patoboard".into() })
}

struct Running {
    child: Child,
    port: u16,
    model: PathBuf,
    ctx: u32,
    mmproj: Option<PathBuf>,
}

/// The engine process, if one is running.
#[derive(Default)]
pub struct Engine {
    running: Option<Running>,
}

impl Engine {
    /// Makes sure the engine runs `model` and is ready; returns its port.
    /// The first call loads the model, which can take a while for a big one.
    pub async fn ensure(&mut self, server: &Path, model: &Path, ctx: u32, log: &Path) -> Result<u16, String> {
        self.ensure_with(server, model, None, ctx, log).await
    }

    /// `mmproj`: a vision model's image encoder, so the model can see images.
    pub async fn ensure_with(&mut self, server: &Path, model: &Path, mmproj: Option<&Path>, ctx: u32, log: &Path) -> Result<u16, String> {
        if let Some(r) = &mut self.running {
            let alive = matches!(r.child.try_wait(), Ok(None));
            if alive && r.model == model && r.ctx == ctx && r.mmproj.as_deref() == mmproj {
                return Ok(r.port);
            }
        }
        self.stop();
        // An engine an earlier Patoboard left running (it was force-quit or crashed) still
        // holds the model in memory: stop it first, or two copies compete for the Mac's memory.
        let pid_file = log.with_extension("pid");
        stop_left_over(&pid_file);

        let port = free_port()?;
        if let Some(dir) = log.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let log_file = std::fs::File::create(log).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(server);
        cmd.arg("--model").arg(model);
        if let Some(m) = mmproj {
            cmd.arg("--mmproj").arg(m);
        }
        // On Windows a console program would open a window of its own: keep it hidden.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let child = cmd
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--ctx-size", &ctx.to_string()])
            // All layers on the Mac's GPU (Metal), and the model's own chat template.
            .args(["--n-gpu-layers", "999", "--jinja"])
            .current_dir(server.parent().unwrap_or(Path::new("/")))
            .stdin(Stdio::null())
            .stdout(log_file.try_clone().map_err(|e| e.to_string())?)
            .stderr(log_file)
            .spawn()
            .map_err(|e| format!("Could not start the AI engine: {e}"))?;
        let _ = std::fs::write(&pid_file, child.id().to_string());
        self.running = Some(Running { child, port, model: model.to_path_buf(), ctx, mmproj: mmproj.map(Path::to_path_buf) });

        let client = reqwest::Client::new();
        let started = Instant::now();
        loop {
            if let Some(r) = &mut self.running {
                if let Ok(Some(status)) = r.child.try_wait() {
                    self.running = None;
                    return Err(format!("The AI engine stopped ({status}). {}", last_lines(log)));
                }
            }
            if let Ok(resp) = client.get(format!("http://127.0.0.1:{port}/health")).send().await {
                if resp.status().is_success() {
                    return Ok(port);
                }
            }
            if started.elapsed() > Duration::from_secs(300) {
                self.stop();
                return Err("The model took too long to load.".into());
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut r) = self.running.take() {
            let _ = r.child.kill();
            let _ = r.child.wait();
        }
    }

    pub fn is_running(&mut self) -> bool {
        self.running.as_mut().is_some_and(|r| matches!(r.child.try_wait(), Ok(None)))
    }
}

/// Unpacks a zip archive into `out` (keeping the programs runnable on macOS and Linux).
fn unzip(archive: &Path, out: &Path) -> std::io::Result<()> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?).map_err(std::io::Error::other)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(std::io::Error::other)?;
        // Paths that would leave `out` ("../…") are skipped.
        let Some(rel) = entry.enclosed_name() else { continue };
        let path = out.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::io::copy(&mut entry, &mut std::fs::File::create(&path)?)?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    Ok(())
}

/// Stops the engine whose process id `pid_file` holds, if it is still a running llama-server.
pub fn stop_left_over(pid_file: &Path) {
    let Some(pid) = std::fs::read_to_string(pid_file).ok().and_then(|s| s.trim().parse::<u32>().ok()) else { return };
    let _ = std::fs::remove_file(pid_file);
    // Only our own kind of process: the id may have been reused by something else since.
    #[cfg(windows)]
    {
        let out = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output();
        let list = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if list.to_lowercase().contains("llama-server") {
            let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).status();
        }
    }
    #[cfg(not(windows))]
    {
        let out = Command::new("ps").args(["-p", &pid.to_string(), "-o", "command="]).output();
        let command = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if command.contains("llama-server") && command.contains("--jinja") {
            let _ = Command::new("kill").arg(pid.to_string()).status();
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    Ok(l.local_addr().map_err(|e| e.to_string())?.port())
}

/// The end of the engine's log, to explain why it failed.
fn last_lines(log: &Path) -> String {
    let mut text = String::new();
    if let Ok(mut f) = std::fs::File::open(log) {
        let _ = f.read_to_string(&mut text);
    }
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = &lines[lines.len().saturating_sub(3)..];
    tail.join(" · ")
}
