//! Voice input: speech to text with Whisper (whisper.cpp, built into Patoboard), on the Mac's
//! GPU, fully offline. Arabic and English are recognized by themselves.
//!
//! Speech models are downloaded from Hugging Face like the AI models, into
//! `~/Library/Application Support/Patoboard/models/whisper/`.

use std::path::{Path, PathBuf};

use serde::Serialize;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

#[derive(Clone, Serialize)]
pub struct SpeechModel {
    pub id: &'static str,
    pub name: &'static str,
    pub file: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    pub note: &'static str,
}

impl SpeechModel {
    pub fn url(&self) -> String {
        format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{}", self.file)
    }
}

/// Best first: the first one installed is used.
pub const SPEECH: &[SpeechModel] = &[
    SpeechModel {
        id: "whisper-turbo",
        name: "Whisper large-v3 turbo",
        file: "ggml-large-v3-turbo-q5_0.bin",
        size: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        note: "The most accurate, Arabic included. Fast on Apple chips.",
    },
    SpeechModel {
        id: "whisper-small",
        name: "Whisper small",
        file: "ggml-small.bin",
        size: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        note: "Good for English, fair for Arabic.",
    },
    SpeechModel {
        id: "whisper-base",
        name: "Whisper base",
        file: "ggml-base.bin",
        size: 147_951_465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        note: "Small and quick; less accurate.",
    },
];

pub fn dir(app_dir: &Path) -> PathBuf {
    app_dir.join("models").join("whisper")
}

/// The speech model to use: the best one that is downloaded.
pub fn installed(app_dir: &Path) -> Option<(&'static SpeechModel, PathBuf)> {
    SPEECH.iter().find_map(|m| {
        let p = dir(app_dir).join(m.file);
        p.is_file().then_some((m, p))
    })
}

/// A loaded Whisper model (loading takes a moment, so it is kept).
pub struct Loaded {
    pub path: PathBuf,
    ctx: WhisperContext,
}

pub fn load(path: &Path) -> Result<Loaded, String> {
    let mut params = WhisperContextParameters::default();
    params.use_gpu(true);
    let ctx = WhisperContext::new_with_params(&path.to_string_lossy(), params).map_err(|e| format!("Could not load the speech model: {e}"))?;
    Ok(Loaded { path: path.to_path_buf(), ctx })
}

/// 16 kHz mono 16-bit samples → text. `language`: "ar", "en", or None to detect it.
pub fn transcribe(model: &Loaded, pcm16: &[i16], language: Option<&str>) -> Result<String, String> {
    if pcm16.len() < 16_000 / 4 {
        return Ok(String::new()); // under a quarter second: nothing said
    }
    let samples: Vec<f32> = pcm16.iter().map(|&s| s as f32 / 32768.0).collect();
    // Near silence: Whisper tends to "hear" a word ("Hello", "Thank you") in it, so it is
    // not transcribed at all.
    if loudness(&samples) < 0.004 {
        return Ok(String::new());
    }
    let mut state = model.ctx.create_state().map_err(|e| e.to_string())?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(Some(language.unwrap_or("auto")));
    params.set_n_threads(std::thread::available_parallelism().map(|n| n.get().min(8) as i32).unwrap_or(4));
    params.set_no_timestamps(true);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_special(false);
    params.set_print_timestamps(false);
    params.set_suppress_blank(true);
    state.full(params, &samples).map_err(|e| format!("Could not transcribe: {e}"))?;
    let mut text = String::new();
    for i in 0..state.full_n_segments() {
        if let Some(seg) = state.get_segment(i) {
            if let Ok(t) = seg.to_str_lossy() {
                text.push_str(&t);
            }
        }
    }
    Ok(clean(&text))
}

/// How loud the recording is: the loudest half-second's RMS (speech is loud somewhere).
fn loudness(samples: &[f32]) -> f32 {
    samples
        .chunks(8000)
        .map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt())
        .fold(0.0, f32::max)
}

/// Whisper marks silence and noise as "[BLANK_AUDIO]", "(music)"…; those are dropped.
fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_loudness() {
        assert!(loudness(&vec![0.0; 16000]) < 0.004);
        assert!(loudness(&vec![0.001; 16000]) < 0.004);
        let speech: Vec<f32> = (0..16000).map(|i| (i as f32 / 10.0).sin() * 0.2).collect();
        assert!(loudness(&speech) > 0.1);
    }

    #[test]
    fn drops_noise_marks() {
        assert_eq!(clean(" [BLANK_AUDIO] "), "");
        assert_eq!(clean(" Hello (music) world  "), "Hello world");
        assert_eq!(clean("مرحبا [صمت] بالعالم"), "مرحبا بالعالم");
    }

    /// Transcribes a WAV with a real model: `PATOBOARD_WHISPER=… PATOBOARD_WAV=… cargo test real_whisper -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_whisper() {
        let model = load(Path::new(&std::env::var("PATOBOARD_WHISPER").unwrap())).unwrap();
        let wav = std::fs::read(std::env::var("PATOBOARD_WAV").unwrap()).unwrap();
        // 16-bit mono 16 kHz WAV: the samples are in the "data" chunk.
        let at = wav.windows(4).position(|w| w == b"data").expect("a data chunk") + 8;
        let pcm: Vec<i16> = wav[at..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let t = std::time::Instant::now();
        let text = transcribe(&model, &pcm, None).unwrap();
        eprintln!("{:?}: {text}", t.elapsed());
        assert!(!text.is_empty());
    }
}
