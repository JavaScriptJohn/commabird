//! Offline speech to text on this computer: Whisper and Parakeet models run
//! by transcribe.cpp in CommaBird's engine process (see engine.rs). Models are
//! downloaded once into the app's data folder; the engine keeps the loaded
//! one in memory between dictations, so only the first one pays the load.
//! Also keeps the Silero voice detector, which every provider uses to tell
//! talking from silence (see lib.rs), and the text models for offline
//! cleanup (run by llama.cpp, see llm.rs).

use parking_lot::Mutex;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter};

pub struct Model {
    pub id: &'static str,
    file: &'static str,
    /// Where to download it from: a Hugging Face repo at a fixed revision.
    url: &'static str,
    /// File size in bytes at the pinned revision.
    pub size: u64,
    /// English-only models must be told the language is English.
    english_only: bool,
    /// A text model for cleanup (llm.rs) rather than a speech model.
    pub text: bool,
    /// Digest of the file at the pinned revision.
    sha256: &'static str,
}

const WHISPER: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1";

pub const MODELS: &[Model] = &[
    Model {
        id: "parakeet-en",
        file: "parakeet-unified-en-0.6b-Q8_0.gguf",
        url: "https://huggingface.co/handy-computer/parakeet-unified-en-0.6b-gguf/resolve/7e948f21b7bdbac698d3318db9d350f1096f3b6c",
        size: 731_357_568,
        english_only: true,
        text: false,
        sha256: "4b50b6dd862bf6e346929aaf4f5eaacec003bfa3f56462d6c874b41ef2f38795",
    },
    Model {
        id: "parakeet-v3",
        file: "parakeet-tdt-0.6b-v3-Q8_0.gguf",
        url: "https://huggingface.co/handy-computer/parakeet-tdt-0.6b-v3-gguf/resolve/85ac09ea12fc4b1112fa76810059364bc6adc9de",
        size: 739_508_576,
        english_only: false,
        text: false,
        sha256: "5859f77944efcd8eafa23a6350731960b2b55b2203df51f319665c807d802cc7",
    },
    Model { id: "base.en", file: "ggml-base.en.bin", url: WHISPER, size: 147_964_211, english_only: true, text: false, sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002" },
    Model { id: "small.en", file: "ggml-small.en-q5_1.bin", url: WHISPER, size: 190_098_681, english_only: true, text: false, sha256: "bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30" },
    Model {
        id: "large-v3-turbo",
        file: "ggml-large-v3-turbo-q5_0.bin",
        url: WHISPER,
        size: 574_041_195,
        english_only: false,
        text: false,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    },
    // Text models for offline cleanup (llm.rs). Pinned revisions, checked by hash.
    Model {
        id: "qwen3.5-2b",
        file: "Qwen3.5-2B-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/f6d5376be1edb4d416d56da11e5397a961aca8ae",
        size: 1_280_835_840,
        english_only: false,
        text: true,
        sha256: "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
    },
    Model {
        id: "gemma-4-e4b",
        file: "gemma-4-E4B-it-Q4_0.gguf",
        url: "https://huggingface.co/ggml-org/gemma-4-E4B-it-GGUF/resolve/8903cb408c7df39cde2ed15fac397e6d7be92951",
        size: 4_590_807_392,
        english_only: false,
        text: true,
        sha256: "a555b900214b477d8880e7832e0b8925e139b0159640036b09fe472b6f2097f2",
    },
];

/// Silero's voice activity detector (about 1 MB).
const VAD: Model = Model {
    id: "silero-vad",
    file: "silero-vad-v6.2-F32.gguf",
    url: "https://huggingface.co/handy-computer/silero-vad-v6.2-gguf/resolve/97bbd75179f535e4708bccdf61e9278b8b60dfc7",
    size: 1_241_056,
    english_only: false,
    text: false,
    sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
};

impl Model {
    pub fn file_name(&self) -> &'static str {
        self.file
    }

    pub fn download_url(&self) -> String {
        format!("{}/{}", self.url, self.file)
    }

    pub fn sha256(&self) -> &'static str {
        self.sha256
    }
}

static DIR: OnceLock<PathBuf> = OnceLock::new();
static DOWNLOADING: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn init(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let _ = DIR.set(dir);
}

/// The voice detector's file, once it is on this computer.
pub fn vad_path() -> Option<String> {
    path_of(&VAD).filter(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

/// Downloads the voice detector in the background if it isn't here yet.
pub fn fetch_vad(app: AppHandle) {
    if vad_path().is_some() {
        return;
    }
    let Some(dest) = path_of(&VAD) else { return };
    {
        let mut busy = DOWNLOADING.lock();
        if busy.iter().any(|id| id == VAD.id) {
            return;
        }
        busy.push(VAD.id.to_owned());
    }
    tauri::async_runtime::spawn(async move {
        if let Err(e) = fetch(&app, &VAD, &dest).await {
            crate::diag::log(&format!("voice detector download failed: {e}"));
        }
        DOWNLOADING.lock().retain(|id| id != VAD.id);
    });
}

fn model(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.id == id)
}

fn path_of(m: &Model) -> Option<PathBuf> {
    DIR.get().map(|d| d.join(m.file))
}

/// The folder models (and the offline cleanup engine) are kept in.
pub fn dir() -> Option<&'static PathBuf> {
    DIR.get()
}

pub fn is_downloaded(id: &str) -> bool {
    model(id).and_then(path_of).is_some_and(|p| p.is_file())
}

/// Whether `id` is one of the text models for offline cleanup.
pub fn is_text_model(id: &str) -> bool {
    model(id).is_some_and(|m| m.text)
}

/// A text model's file, once it is on this computer.
pub fn text_model_path(id: &str) -> Option<String> {
    model(id).filter(|m| m.text).and_then(path_of).filter(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    id: &'static str,
    size: u64,
    downloaded: bool,
    downloading: bool,
}

pub fn list() -> Vec<ModelInfo> {
    let busy = DOWNLOADING.lock().clone();
    MODELS
        .iter()
        .filter(|m| !m.text || crate::llm::supported())
        .map(|m| {
            // A text model needs the engine that runs it too.
            let downloaded = is_downloaded(m.id) && (!m.text || crate::llm::engine_ready());
            let size = m.size + if m.text && !crate::llm::engine_ready() { crate::llm::engine_size() } else { 0 };
            ModelInfo { id: m.id, size, downloaded, downloading: busy.iter().any(|b| b == m.id) }
        })
        .collect()
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    id: String,
    done: u64,
    total: u64,
    finished: bool,
    error: Option<String>,
}

/// Downloads a model, reporting `local:progress` events. A text model brings
/// the engine that runs it along, in the same progress bar.
pub async fn download(app: AppHandle, id: String) -> Result<(), String> {
    let m = model(&id).ok_or("Unknown model")?;
    let dest = path_of(m).ok_or("No model folder")?;
    {
        let mut busy = DOWNLOADING.lock();
        if busy.contains(&id) {
            return Ok(());
        }
        busy.push(id.clone());
    }
    let r = async {
        let need_engine = m.text && !crate::llm::engine_ready();
        let engine = if need_engine { crate::llm::engine_size() } else { 0 };
        let total = engine + if dest.is_file() { 0 } else { m.size };
        let report = |done: u64| {
            let _ = app.emit("local:progress", Progress { id: id.clone(), done, total, finished: false, error: None });
        };
        if need_engine {
            crate::llm::install_engine(&report).await?;
        }
        if !dest.is_file() {
            let url = format!("{}/{}", m.url, m.file);
            get_file(&url, &dest, m.size, m.sha256, &|done| report(engine + done)).await?;
        }
        Ok::<(), String>(())
    }
    .await;
    DOWNLOADING.lock().retain(|b| b != &id);
    if r.is_ok() && m.text {
        // The first run on a graphics card compiles its shaders (seconds,
        // once): do it now rather than in the first dictation.
        crate::llm::warm(id.clone());
    }
    let (finished, error) = match &r {
        Ok(()) => (true, None),
        Err(e) => (false, Some(e.clone())),
    };
    let _ = app.emit("local:progress", Progress { id, done: 0, total: 0, finished, error });
    r
}

async fn fetch(app: &AppHandle, m: &Model, dest: &Path) -> Result<(), String> {
    let id = m.id.to_string();
    let report = |done: u64| {
        let _ = app.emit("local:progress", Progress { id: id.clone(), done, total: m.size, finished: false, error: None });
    };
    get_file(&format!("{}/{}", m.url, m.file), dest, m.size, m.sha256, &report).await
}

/// Downloads `url` to `dest`, calling `progress` with the bytes so far.
/// Writes to a `.part` file first so a cancelled download never looks
/// finished. Only publish the file after the digest matches.
pub async fn get_file(url: &str, dest: &Path, size: u64, sha256: &str, progress: &(dyn Fn(u64) + Sync)) -> Result<(), String> {
    use sha2::Digest;
    use tokio::io::AsyncWriteExt;
    let part = dest.with_extension("part");
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let mut resp = client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("Couldn't download the model: {e}"))?;
    if resp.content_length().is_some_and(|bytes| bytes != size) {
        return Err("Unexpected model size. Try again.".into());
    }
    let mut file = tokio::fs::File::create(&part).await.map_err(|e| e.to_string())?;
    let mut hash = sha2::Sha256::new();
    let mut done = 0u64;
    let mut last = std::time::Instant::now();
    loop {
        let chunk = match resp.chunk().await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(format!("The download stopped: {e}"));
            }
        };
        if chunk.len() as u64 > size.saturating_sub(done) {
            drop(file);
            let _ = tokio::fs::remove_file(&part).await;
            return Err("The model exceeded the expected size.".into());
        }
        if let Err(e) = file.write_all(&chunk).await {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!("Couldn't save the model: {e}"));
        }
        hash.update(&chunk);
        done += chunk.len() as u64;
        if last.elapsed().as_millis() > 150 {
            last = std::time::Instant::now();
            progress(done);
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);
    if done != size {
        let _ = tokio::fs::remove_file(&part).await;
        return Err("The download was incomplete. Try again.".into());
    }
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !got.eq_ignore_ascii_case(sha256) {
        let _ = tokio::fs::remove_file(&part).await;
        crate::diag::log("model download failed verification");
        return Err("The download was damaged. Try again.".into());
    }
    tokio::fs::rename(&part, dest).await.map_err(|e| e.to_string())
}

pub fn delete(id: &str) -> Result<(), String> {
    let m = model(id).ok_or("Unknown model")?;
    if let Some(p) = path_of(m) {
        // The engine may have the file open (memory-mapped): stop it first.
        if crate::engine::holds(&p.to_string_lossy()) {
            crate::engine::stop();
        }
        if p.exists() {
            std::fs::remove_file(p).map_err(|e| e.to_string())?;
        }
        if m.text {
            crate::llm::remove_engine_if_unused();
        }
    }
    Ok(())
}

/// The file of a model, downloaded or not.
pub fn file_of(id: &str) -> Option<String> {
    model(id).and_then(path_of).map(|p| p.to_string_lossy().into_owned())
}

fn file_for(id: &str) -> Result<String, String> {
    let m = model(id).ok_or("Pick an offline model in Voice & AI.")?;
    let p = path_of(m).filter(|p| p.is_file()).ok_or("Download the offline model in Voice & AI first.")?;
    Ok(p.to_string_lossy().into_owned())
}

/// Loads the model in the background so the first dictation is quick.
pub fn preload(id: String) {
    let Ok(path) = file_for(&id) else { return };
    if crate::engine::holds(&path) {
        return;
    }
    std::thread::spawn(move || {
        let t = std::time::Instant::now();
        match crate::engine::load(&path) {
            Ok(device) => crate::diag::log(&format!("offline model {id} ready in {} ms on {device}", t.elapsed().as_millis())),
            Err(e) => crate::diag::log(&format!("offline model {id} didn't load: {e}")),
        }
    });
}

pub async fn transcribe(wav: Vec<u8>, model_id: String, language: String, dictionary: Vec<String>) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = file_for(&model_id)?;
        let english_only = model(&model_id).is_some_and(|m| m.english_only);
        let lang = if english_only { "en".to_string() } else { language };
        let audio = crate::dsp::wav_samples(&wav);
        crate::engine::transcribe(&path, &audio, Some(lang), dictionary)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The offline speech model Transcribe (calls and files) uses for
/// `language`, when one is on this computer: Parakeet first (English, or the
/// European languages of its v3 model, as Yogurt does), then a downloaded
/// Whisper model that knows the language. `None` when none is here.
pub fn transcribe_model(language: &str) -> Option<&'static str> {
    let lang = language.to_ascii_lowercase();
    let lang = lang.split(['-', '_']).next().unwrap_or("auto").to_string();
    const V3: &[&str] = &[
        "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt", "pl", "pt", "ro", "sk", "sl", "es",
        "sv", "ru", "uk",
    ];
    let english = lang == "auto" || lang == "en";
    let choices: &[&'static str] = if english {
        &["parakeet-en", "parakeet-v3", "large-v3-turbo", "small.en", "base.en"]
    } else if V3.contains(&lang.as_str()) {
        &["parakeet-v3", "large-v3-turbo"]
    } else {
        &["large-v3-turbo"]
    };
    choices.iter().copied().find(|id| is_downloaded(id))
}

/// The offline AI model Transcribe writes notes and answers with, when one
/// is on this computer (Windows and Linux): the one picked for cleanup if
/// it's offline, else the better of the two that's downloaded.
pub fn notes_model(picked: &str) -> Option<&'static str> {
    let pick = MODELS.iter().find(|m| m.text && m.id == picked).map(|m| m.id);
    pick.into_iter().chain(["gemma-4-e4b", "qwen3.5-2b"]).find(|id| text_model_path(id).is_some())
}

/// Where the voice detector hears talking in 16 kHz samples, or `None` when
/// it isn't available (not downloaded yet, or it failed: then CommaBird goes by
/// its own level and pitch checks alone).
pub fn speech_in(pcm16: &[f32]) -> Option<Vec<(usize, usize)>> {
    let path = vad_path()?;
    match crate::engine::speech(&path, pcm16) {
        Ok(s) => Some(s),
        Err(e) => {
            crate::diag::log(&format!("voice detector: {e}"));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_has_a_distinct_file() {
        for (i, a) in MODELS.iter().enumerate() {
            assert!(MODELS[i + 1..].iter().all(|b| b.file != a.file && b.id != a.id));
            assert!(a.url.starts_with("https://huggingface.co/"));
        }
    }

    #[test]
    fn model_downloads_are_pinned_and_have_integrity_checks() {
        for m in MODELS.iter().chain([&VAD]) {
            let rev = m.url.split_once("/resolve/").unwrap().1;
            assert!(rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(m.sha256.len() == 64 && m.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(m.size > 0);
        }
    }

    #[test]
    fn invalid_download_cannot_replace_a_model() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let dest = dir.join("model.bin");
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        tauri::async_runtime::block_on(async {
            for (body, expected) in [("abc", true), ("abd", false), ("a", false), ("abcd", false)] {
                let server = TcpListener::bind("127.0.0.1:0").unwrap();
                let url = format!("http://{}/model", server.local_addr().unwrap());
                let background = std::thread::spawn(move || {
                    let (mut stream, _) = server.accept().unwrap();
                    let mut request = [0; 1024];
                    assert!(stream.read(&mut request).unwrap() > 0);
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                });
                let result = get_file(&url, &dest, 3, digest, &|_| {}).await;
                background.join().unwrap();
                assert_eq!(result.is_ok(), expected);
                assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
                assert!(!dest.with_extension("part").exists());
            }
        });
        std::fs::remove_dir_all(dir).unwrap();
    }
}
