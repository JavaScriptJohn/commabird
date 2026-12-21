//! Optional audio for playing back or retrying a recent dictation.
//! Even a failed dictation needs opt-in. Only the newest recordings
//! are kept. Tested in apps/desktop/engine-tests.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// How many dictations keep their audio. 16 kHz mono 16-bit is about 1 MB
/// per 30 seconds, so this stays small.
pub const KEEP: usize = 20;

/// A history entry id is a UUID: only those name a file here, so an id from
/// the page can never reach outside the folder.
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Where a dictation's audio is (or would be) kept.
pub fn path(dir: &Path, id: &str) -> Option<PathBuf> {
    safe_id(id).then(|| dir.join(format!("{id}.wav")))
}

/// Saves a dictation's WAV under its history id, then deletes all but the
/// newest `keep`.
pub fn save(dir: &Path, id: &str, wav: &[u8], keep: usize) -> std::io::Result<()> {
    let Some(file) = path(dir, id) else {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad id"));
    };
    std::fs::create_dir_all(dir)?;
    let tmp = file.with_extension("part");
    std::fs::write(&tmp, wav)?;
    std::fs::rename(&tmp, &file)?;
    prune(dir, keep);
    Ok(())
}

/// The kept files, newest first.
fn kept(dir: &Path) -> Vec<(std::time::SystemTime, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "wav"))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    files
}

/// Deletes all but the newest `keep` recordings.
pub fn prune(dir: &Path, keep: usize) {
    for (_, p) in kept(dir).into_iter().skip(keep) {
        let _ = std::fs::remove_file(p);
    }
}

/// The ids that still have their audio.
pub fn available(dir: &Path) -> HashSet<String> {
    kept(dir)
        .into_iter()
        .filter_map(|(_, p)| p.file_stem().and_then(|s| s.to_str()).map(str::to_string))
        .filter(|id| safe_id(id))
        .collect()
}

/// Reads a kept recording, or None when it's gone.
pub fn read(dir: &Path, id: &str) -> Option<Vec<u8>> {
    std::fs::read(path(dir, id)?).ok()
}

/// Deletes one dictation's audio (it was deleted from History).
pub fn remove(dir: &Path, id: &str) {
    if let Some(p) = path(dir, id) {
        let _ = std::fs::remove_file(p);
    }
}

/// Deletes every kept recording (History was cleared, or keeping audio was
/// switched off).
pub fn clear(dir: &Path) {
    for (_, p) in kept(dir) {
        let _ = std::fs::remove_file(p);
    }
}

/// The samples of a 16-bit WAV as little-endian bytes (its `data` chunk,
/// wherever it sits), the form the page plays, the same as a call's audio.
pub fn pcm_bytes(wav: &[u8]) -> Vec<u8> {
    let mut i = 12;
    while i + 8 <= wav.len() {
        let len = u32::from_le_bytes([wav[i + 4], wav[i + 5], wav[i + 6], wav[i + 7]]) as usize;
        if &wav[i..i + 4] == b"data" {
            let end = (i + 8).saturating_add(len).min(wav.len());
            return wav[i + 8..end - (end - i - 8) % 2].to_vec();
        }
        i = i.saturating_add(8 + len + (len & 1));
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("commabird-dictaudio-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn keeps_only_the_newest() {
        let d = dir("keep");
        let ids: Vec<String> = (0..5).map(|i| format!("0000000{i}-aaaa-bbbb-cccc-dddddddddddd")).collect();
        for id in &ids {
            save(&d, id, b"RIFF", 3).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        let have = available(&d);
        assert_eq!(have.len(), 3);
        assert!(have.contains(&ids[4]) && have.contains(&ids[3]) && have.contains(&ids[2]));
        assert!(read(&d, &ids[0]).is_none());
        remove(&d, &ids[4]);
        assert_eq!(available(&d).len(), 2);
        clear(&d);
        assert!(available(&d).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ids_cannot_leave_the_folder() {
        let d = dir("ids");
        assert!(path(&d, "../history").is_none());
        assert!(path(&d, "a/b").is_none());
        assert!(path(&d, "").is_none());
        assert!(save(&d, "..", b"x", 3).is_err());
        assert!(path(&d, "3f2a9c1e-5b7d-4e8a-9c21-7d4e5f6a8b90").is_some());
    }

    #[test]
    fn pcm_bytes_round_trip() {
        let wav = crate::dsp::wav_of(&[0.0, 0.5, -0.5]);
        assert_eq!(pcm_bytes(&wav), wav[44..].to_vec());
        assert!(pcm_bytes(b"RIFF").is_empty());
    }
}
