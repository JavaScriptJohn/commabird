//! Long-form transcription of audio and video files, and the list every
//! transcript is kept in (recorded calls come from meeting.rs). Audio is
//! decoded and resampled to 16 kHz here, cut into pieces of a few minutes at
//! pauses, and sent through the same speech-to-text provider as dictation.

use crate::{audio, pipeline};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};

/// Pieces are cut at a pause after this long, and forced at the max. 8
/// minutes of 16 kHz WAV is about 15 MB, under every provider's upload limit.
const PIECE_MIN_S: f32 = 7.0 * 60.0;
const PIECE_MAX_S: f32 = 8.0 * 60.0;
const RATE: u32 = crate::dsp::TARGET_RATE;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Transcript {
    pub id: String,
    pub title: String,
    pub created_at: i64,
    pub duration_ms: u64,
    /// "file" or "meeting"
    pub source: String,
    pub text: String,
    pub summary: Option<String>,
    /// A recorded call's lines: who spoke when (see calllines.rs). Empty for
    /// files and for meetings recorded before 0.13.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<crate::calllines::Line>,
    /// What to call the other side ("Them" when not set).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub them_name: Option<String>,
    /// The folder holding the call's audio, while it's kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<String>,
    /// The calendar meeting the call was part of (see calendar.rs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<crate::calevent::CallEvent>,
}

pub struct Store {
    path: PathBuf,
    items: Mutex<Vec<Transcript>>,
}

impl Store {
    pub fn load(path: PathBuf) -> Store {
        let items = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Store { path, items: Mutex::new(items) }
    }

    pub fn list(&self) -> Vec<Transcript> {
        self.items.lock().clone()
    }

    fn save(&self, items: &[Transcript]) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec(items).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(tmp, &self.path);
        }
    }

    pub fn add(&self, t: Transcript) {
        let mut items = self.items.lock();
        items.insert(0, t);
        self.save(&items);
    }

    pub fn update(&self, id: &str, f: impl FnOnce(&mut Transcript)) -> Option<Transcript> {
        let mut items = self.items.lock();
        let t = items.iter_mut().find(|t| t.id == id)?;
        f(t);
        let out = t.clone();
        self.save(&items);
        Some(out)
    }

    pub fn delete(&self, id: &str) {
        let mut items = self.items.lock();
        items.retain(|t| t.id != id);
        self.save(&items);
    }

    pub fn get(&self, id: &str) -> Option<Transcript> {
        self.items.lock().iter().find(|t| t.id == id).cloned()
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    job: String,
    stage: &'static str,
    done: usize,
    total: usize,
}

fn progress(app: &AppHandle, job: &str, stage: &'static str, done: usize, total: usize) {
    let _ = app.emit("files:progress", Progress { job: job.to_string(), stage, done, total });
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Transcribes 16 kHz mono samples piece by piece, reporting progress.
async fn transcribe_samples(app: &AppHandle, job: &str, samples: Vec<f32>, cfg: &crate::config::NativeConfig) -> Result<String, String> {
    let pieces = cut(&samples);
    let total = pieces.len();
    let floor = crate::dsp::noise_floor(&samples, RATE);
    let mut texts = Vec::new();
    for (i, (a, b)) in pieces.into_iter().enumerate() {
        progress(app, job, "transcribing", i, total);
        let piece = &samples[a..b];
        if !crate::dsp::has_speech(piece, RATE, floor) {
            continue;
        }
        let wav = audio::to_wav(piece, RATE);
        let mut tries = 0;
        loop {
            match pipeline::transcribe(wav.clone(), cfg).await {
                Ok(t) => {
                    texts.push(t);
                    break;
                }
                // Rate limited: wait and try again a few times.
                Err(e) if e.code == 429 && tries < 4 => {
                    tries += 1;
                    progress(app, job, "waiting", i, total);
                    tokio::time::sleep(std::time::Duration::from_secs(20 * tries)).await;
                }
                Err(e) => return Err(e.message),
            }
        }
    }
    progress(app, job, "done", total, total);
    Ok(join_paragraphs(&texts))
}

/// Start and end of each piece.
fn cut(samples: &[f32]) -> Vec<(usize, usize)> {
    let floor = crate::dsp::noise_floor(samples, RATE);
    let mut out = Vec::new();
    let mut start = 0;
    let max = (PIECE_MAX_S * RATE as f32) as usize;
    while samples.len() - start > max {
        // find_pause searches the last few seconds of its input. Give it
        // only the current piece so the split stays within the time limit.
        let piece = &samples[start..start + max];
        let at = audio::find_pause(piece, RATE, PIECE_MIN_S, PIECE_MAX_S, floor).unwrap_or(max);
        out.push((start, start + at));
        start += at;
    }
    if samples.len() > start {
        out.push((start, samples.len()));
    }
    out
}

/// Each piece becomes its own paragraph, which keeps long transcripts readable.
fn join_paragraphs(texts: &[String]) -> String {
    texts.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n")
}

// ---- files -------------------------------------------------------------------

pub async fn transcribe_file(app: AppHandle, store: Arc<Store>, path: String, cfg: crate::config::NativeConfig) -> Result<Transcript, String> {
    let job = path.clone();
    progress(&app, &job, "reading", 0, 1);
    let p = PathBuf::from(&path);
    let samples = tauri::async_runtime::spawn_blocking(move || decode(&p)).await.map_err(|e| e.to_string())??;
    if samples.len() < RATE as usize / 2 {
        return Err("That file has no audio CommaBird can read.".into());
    }
    let duration_ms = samples.len() as u64 * 1000 / RATE as u64;
    let text = transcribe_samples(&app, &job, samples, &cfg).await?;
    let title = Path::new(&path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Recording".into());
    let t = Transcript {
        id: uuid::Uuid::new_v4().to_string(),
        title,
        created_at: now_ms(),
        duration_ms,
        source: "file".into(),
        text,
        ..Default::default()
    };
    store.add(t.clone());
    Ok(t)
}

/// Decodes any common audio or video file to 16 kHz mono.
pub fn decode(path: &Path) -> Result<Vec<f32>, String> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
    use symphonia::core::errors::Error as SymError;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let unsupported = "CommaBird can't read that file. Try MP3, M4A, WAV, MP4, MOV, FLAC or OGG.";
    let file = std::fs::File::open(path).map_err(|e| format!("Couldn't open the file: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|_| unsupported.to_string())?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some())
        .ok_or(unsupported)?;
    let track_id = track.id;
    let rate = track.codec_params.sample_rate.unwrap_or(RATE);
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| unsupported.to_string())?;

    // Decode, downmix and resample a few seconds at a time, so an hour of
    // audio never sits in memory at full quality.
    let mut out: Vec<f32> = Vec::new();
    let mut pending: Vec<f32> = Vec::new();
    let flush = |pending: &mut Vec<f32>, out: &mut Vec<f32>| {
        out.extend(audio::resample(pending, rate, RATE));
        pending.clear();
    };
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(_)) | Err(SymError::ResetRequired) => break,
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymError::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        for frame in buf.samples().chunks(channels) {
            pending.push(frame.iter().sum::<f32>() / channels as f32);
        }
        // Resample in whole multiples of the ratio to keep the timing exact.
        if pending.len() >= rate as usize * 5 {
            flush(&mut pending, &mut out);
        }
    }
    flush(&mut pending, &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_audio_is_one_piece() {
        let s = vec![0.0f32; RATE as usize * 60];
        assert_eq!(cut(&s), vec![(0, s.len())]);
    }

    #[test]
    fn long_audio_is_cut_under_the_max() {
        let s = vec![0.1f32; RATE as usize * 60 * 20];
        let pieces = cut(&s);
        assert!(pieces.len() >= 3);
        assert_eq!(pieces[0].0, 0);
        assert!(pieces.windows(2).all(|pair| pair[0].1 == pair[1].0));
        assert!(pieces.iter().all(|&(a, b)| a < b && b - a <= (PIECE_MAX_S * RATE as f32) as usize));
        assert_eq!(pieces.last().unwrap().1, s.len());
    }
}
