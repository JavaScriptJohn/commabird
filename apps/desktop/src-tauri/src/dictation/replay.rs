//! Offline replay for build-support/speech-replay.py. No settings, keys,
//! microphone, clipboard or UI. Report one JSON object per input.

use super::listening::{ask_for, listen};
use crate::{config, dsp, echo, engine, hearing, local, pipeline};
use serde_json::json;
use std::path::PathBuf;

pub(crate) fn replay(args: &[String]) -> ! {
    let [dir, mode, files @ ..] = args else { usage() };
    if files.is_empty() || !matches!(mode.as_str(), "raw" | "mic") {
        usage();
    }
    local::init(PathBuf::from(dir));
    if local::vad_path().is_none() || !local::is_downloaded("base.en") {
        eprintln!("Replay needs Silero and Whisper base.en in the models folder.");
        engine::done(2);
    }
    let cfg = config::NativeConfig {
        stt: config::Endpoint { provider: "local".into(), api: "local".into(), model: "base.en".into(), ..Default::default() },
        cleanup: config::Cleanup::default(),
        cleanup_allowed: false,
        language: "en".into(),
        ..Default::default()
    };
    for file in files {
        match one(file, mode == "mic", &cfg) {
            Ok(row) => println!("{row}"),
            Err(message) => {
                eprintln!("{file}: {message}");
                engine::done(1);
            }
        }
    }
    engine::done(0)
}

fn usage() -> ! {
    eprintln!("usage: --commabird-replay <models folder> <raw|mic> <mono 16 kHz PCM16 WAV>...");
    engine::done(2)
}

fn one(file: &str, clean: bool, cfg: &config::NativeConfig) -> Result<serde_json::Value, String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    if !dsp::is_mono16_wav(&bytes) {
        return Err("Expected a nonempty mono PCM16 WAV at 16 kHz".into());
    }
    let mut samples = dsp::wav_samples(&bytes);
    let rate = dsp::TARGET_RATE;
    if clean {
        let mut cleaner = echo::MicCleaner::new(rate);
        let mut cleaned = Vec::with_capacity(samples.len());
        for block in samples.chunks(480) {
            cleaned.extend(cleaner.push(block, &[]));
        }
        cleaned.extend(cleaner.finish());
        samples = cleaned;
    }
    let floor = dsp::noise_floor(&samples, rate);
    let heard = listen(&samples, rate, floor, dsp::to_wav(&samples, rate));
    let ears = heard.ears;
    let detector_ms = ears.detector_ms.ok_or("The voice detector didn't run")?;
    let sent = heard.verdict.sent() && ears.loud_ms >= dsp::MIN_TALK_MS;
    let mut text = String::new();
    if sent {
        let tongue = hearing::Tongue::new(None);
        let ask = ask_for(ears, heard.verdict, None, None, &tongue);
        match tauri::async_runtime::block_on(pipeline::run(heard.wav, cfg, &ask)) {
            Ok(out) => text = out.text,
            Err(e) if e.message == pipeline::NO_SPEECH => {}
            Err(e) => return Err(e.message),
        }
    }
    Ok(json!({
        "file": file, "mic": clean, "speech_ms": detector_ms, "loud_ms": ears.loud_ms,
        "periodic_ms": dsp::talk_ms(&samples, rate, floor, u32::MAX),
        "verdict": format!("{:?}", heard.verdict), "sent": sent, "text": text
    }))
}
