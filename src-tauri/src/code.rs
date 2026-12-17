//! Code files the AI writes on the board, and running them.
//!
//! The AI can save a Python or JavaScript file in the project (`write_code`) and put it on the
//! board, and ask to run one (`run_code`). Nothing runs until you click Run in the chat. A run:
//! - starts in the project's folder, with a time limit (30 seconds) and its output cut to fit;
//! - on macOS, inside a sandbox: no network, and it can only write inside the project folder
//!   (and the system's temporary folders);
//! - on other systems, without that sandbox (you still approve each run).
//!
//! The AI never overwrites a file you made: only files it wrote itself (listed in
//! `.pboard/ai-files.json`).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;

/// The languages a code file can be in, by extension.
pub const EXTENSIONS: &[&str] = &["py", "js", "mjs"];
const MAX_CODE: usize = 60_000;
const MAX_OUTPUT: usize = 6_000;

/// Checks a path for a code file: relative, inside the project, with a known extension.
pub fn check_path(rel: &str) -> Result<String, String> {
    let rel = rel.trim().trim_start_matches("./").replace('\\', "/");
    if rel.is_empty() || rel.starts_with('/') || rel.split('/').any(|p| p == ".." || p.is_empty() || p.starts_with('.')) {
        return Err("Use a path inside the project, like scripts/average.py.".into());
    }
    let ext = rel.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    if !EXTENSIONS.contains(&ext.as_str()) {
        return Err("Code files can be Python (.py) or JavaScript (.js).".into());
    }
    Ok(rel)
}

/// Code a model escaped twice ("line one\\nline two" with no real line breaks) gets its line
/// breaks back; anything else is kept as it is.
pub fn unescaped(code: &str) -> String {
    if code.contains('\n') || !code.contains("\\n") {
        return code.to_string();
    }
    code.replace("\\r\\n", "\n").replace("\\n", "\n").replace("\\t", "\t").replace("\\\"", "\"")
}

pub fn check_code(code: &str) -> Result<(), String> {
    if code.trim().is_empty() {
        return Err("The code is empty.".into());
    }
    if code.len() > MAX_CODE {
        return Err("The code is too long (60,000 characters at most).".into());
    }
    Ok(())
}

fn ai_files(root: &Path) -> PathBuf {
    root.join(crate::project::DOT).join("ai-files.json")
}

/// Saves a code file the AI wrote. Refuses to replace a file the AI didn't write.
pub fn write(root: &Path, rel: &str, code: &str) -> Result<String, String> {
    let rel = check_path(rel)?;
    check_code(code)?;
    let path = root.join(&rel);
    let mut mine: Vec<String> = crate::util::read_json(&ai_files(root)).ok().flatten().unwrap_or_default();
    if path.exists() && !mine.contains(&rel) {
        return Err(format!("{rel} is already in the project and was not written by the AI: choose another name."));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = if code.ends_with('\n') { code.to_string() } else { format!("{code}\n") };
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    if !mine.contains(&rel) {
        mine.push(rel.clone());
        crate::util::write_json(&ai_files(root), &mine).map_err(|e| e.to_string())?;
    }
    Ok(rel)
}

/// How a run went.
#[derive(Debug, Serialize)]
pub struct Run {
    pub ok: bool,
    /// The exit code (None: it was stopped at the time limit).
    pub exit: Option<i32>,
    /// What it printed (output, then errors), cut to fit.
    pub output: String,
    pub ms: u64,
    /// True when it ran in the sandbox (no network, writes only in the project).
    pub sandboxed: bool,
}

/// The program that runs a file of this kind, found where installers put it (an app started
/// from the Dock doesn't get the shell's PATH).
fn interpreter(ext: &str) -> Option<PathBuf> {
    let (names, dirs): (&[&str], &[&str]) = match ext {
        "py" => (&["python3", "python"], &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"]),
        _ => (&["node"], &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"]),
    };
    let mut places: Vec<PathBuf> = Vec::new();
    for d in dirs {
        for n in names {
            places.push(Path::new(d).join(n));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&path) {
            for n in names {
                places.push(d.join(if cfg!(windows) { format!("{n}.exe") } else { n.to_string() }));
            }
        }
    }
    places.into_iter().find(|p| p.is_file())
}

/// The macOS sandbox rules: everything as usual, except no network and writing only in the
/// project and the temporary folders.
#[cfg(target_os = "macos")]
fn sandbox_profile(root: &Path) -> String {
    let esc = |p: &Path| p.display().to_string().replace('\\', "\\\\").replace('"', "\\\"");
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    format!(
        "(version 1)(allow default)(deny network*)(deny file-write*)\
         (allow file-write* (subpath \"{}\") (subpath \"/private/tmp\") (subpath \"/private/var/folders\") \
         (literal \"/dev/null\") (literal \"/dev/stdout\") (literal \"/dev/stderr\") (literal \"/dev/tty\"))",
        esc(&root)
    )
}

/// Runs a code file of the project. Only called after you approved it in the chat. `seconds`
/// is the time limit; `python`, if not empty, is the Python to use (Settings → Code files).
pub async fn run(root: &Path, rel: &str, seconds: u32, python: &str) -> Result<Run, String> {
    let limit = Duration::from_secs(seconds.clamp(5, 600) as u64);
    let rel = check_path(rel)?;
    let path = root.join(&rel);
    if !path.is_file() {
        return Err(format!("{rel} is not in the project."));
    }
    let ext = rel.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    let chosen = Some(PathBuf::from(python.trim())).filter(|_| ext == "py" && !python.trim().is_empty());
    if let Some(p) = &chosen {
        if !p.is_file() {
            return Err(format!("The Python set in Settings ({}) was not found.", p.display()));
        }
    }
    let program = chosen.or_else(|| interpreter(&ext)).ok_or_else(|| {
        if ext == "py" { "Python is not installed on this computer.".to_string() } else { "Node.js is not installed on this computer.".to_string() }
    })?;
    #[cfg(target_os = "macos")]
    let (mut cmd, sandboxed) = {
        let mut c = tokio::process::Command::new("/usr/bin/sandbox-exec");
        c.arg("-p").arg(sandbox_profile(root)).arg(&program).arg(&path);
        (c, true)
    };
    #[cfg(not(target_os = "macos"))]
    let (mut cmd, sandboxed) = {
        let mut c = tokio::process::Command::new(&program);
        c.arg(&path);
        (c, false)
    };
    cmd.current_dir(root)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let started = Instant::now();
    let child = cmd.spawn().map_err(|e| format!("Could not start it: {e}"))?;
    let out = tokio::time::timeout(limit, child.wait_with_output()).await;
    let ms = started.elapsed().as_millis() as u64;
    let Ok(out) = out else {
        return Ok(Run { ok: false, exit: None, output: format!("Stopped: it ran longer than {} seconds.", limit.as_secs()), ms, sandboxed });
    };
    let out = out.map_err(|e| e.to_string())?;
    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&err);
    }
    let text = if text.chars().count() > MAX_OUTPUT {
        let head: String = text.chars().take(MAX_OUTPUT).collect();
        format!("{head}\n… (the rest was cut)")
    } else {
        text
    };
    Ok(Run { ok: out.status.success(), exit: out.status.code(), output: text.trim_end().to_string(), ms, sandboxed })
}

/// Whether a request asks to run code ("run it", "execute", "tell me the result", "شغله").
pub fn asks_to_run(question: &str) -> bool {
    let q = question.to_lowercase();
    ["run", "execute", "result", "output", "what does it print", "شغل", "شغّل", "نفذ", "نفّذ", "النتيجة", "الناتج"].iter().any(|w| q.contains(w))
}

/// Whether a request is about code: writing, running or reusing a script, or a calculation.
pub fn wanted(question: &str) -> bool {
    let q = question.to_lowercase();
    [
        "code", "script", "python", "javascript", "program", "run it", "run the", "execute", "calculate", "compute",
        "simulate", "simulation", "function that", ".py", ".js",
        "كود", "برنامج", "سكربت", "بايثون", "جافاسكربت", "شغل", "شغّل", "نفذ", "نفّذ", "احسب", "حساب",
    ]
    .iter()
    .any(|w| q.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_overwriting() {
        assert_eq!(check_path("./scripts/avg.py").unwrap(), "scripts/avg.py");
        for bad in ["/etc/x.py", "../x.py", "a/../../x.py", ".pboard/x.py", "notes.md", "x.sh", ""] {
            assert!(check_path(bad).is_err(), "{bad}");
        }
        let root = std::env::temp_dir().join(format!("patoboard-code-{}", crate::util::short_id()));
        std::fs::create_dir_all(root.join(crate::project::DOT)).unwrap();
        std::fs::write(root.join("mine.py"), "print('mine')").unwrap();
        assert!(write(&root, "mine.py", "print(1)").is_err(), "a file the user made is never replaced");
        assert_eq!(write(&root, "scripts/a.py", "print(1)").unwrap(), "scripts/a.py");
        assert!(write(&root, "scripts/a.py", "print(2)").is_ok(), "its own file can be rewritten");
        assert_eq!(std::fs::read_to_string(root.join("scripts/a.py")).unwrap(), "print(2)\n");
    }

    #[test]
    fn knows_code_requests() {
        assert!(wanted("Write a Python script that averages the prices"));
        assert!(wanted("احسب متوسط الأسعار"));
        assert!(!wanted("Add a step after Verify email"));
        assert_eq!(unescaped("with open('a') as f:\\n    f.write('x')\\nprint(\\\"done\\\")"), "with open('a') as f:\n    f.write('x')\nprint(\"done\")");
        assert_eq!(unescaped("print('a\\n')\nprint(2)"), "print('a\\n')\nprint(2)", "real line breaks: kept as is");
        assert!(asks_to_run("Write a script for it. Run it and tell me the result."));
        assert!(asks_to_run("اكتب كود وشغله"));
        assert!(!asks_to_run("Write a Python script that averages the prices"));
    }

    #[test]
    fn runs_in_the_sandbox() {
        let root = std::env::temp_dir().join(format!("patoboard-run-{}", crate::util::short_id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("ok.py"), "print(sum(range(10)))\n").unwrap();
        std::fs::write(root.join("net.py"), "import urllib.request\nurllib.request.urlopen('https://example.com', timeout=5)\n").unwrap();
        std::fs::write(root.join("home.py"), "import os\nopen(os.path.expanduser('~/patoboard-sandbox-test.txt'), 'w').write('x')\n").unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            if interpreter("py").is_none() {
                return; // no Python on this machine
            }
            let r = run(&root, "ok.py", 30, "").await.unwrap();
            assert!(r.ok && r.output == "45", "{r:?}");
            if cfg!(target_os = "macos") {
                assert!(r.sandboxed);
                let r = run(&root, "net.py", 30, "").await.unwrap();
                assert!(!r.ok, "no network: {r:?}");
                let r = run(&root, "home.py", 30, "").await.unwrap();
                assert!(!r.ok, "no writing outside the project: {r:?}");
                assert!(!Path::new(&std::env::var("HOME").unwrap()).join("patoboard-sandbox-test.txt").exists());
            }
        });
    }
}
