//! Audio plumbing for recording calls: a resampler that keeps its place
//! between buffers, a WAV file written as the call goes (so a crash keeps
//! what was recorded), and reading such a file back.
//!
//! Platform-free (std only): engine-tests runs it.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Downsamples (or upsamples) mono audio buffer by buffer. Each output
/// sample averages the input it covers, the same as `dsp::resample`, but the
/// position carries over, so many small buffers give the same result as one
/// big one and two tracks recorded side by side stay the same length.
pub struct Resampler {
    ratio: f64,
    /// Input samples already consumed (dropped from `carry`).
    used: u64,
    /// Output samples made so far.
    made: u64,
    carry: Vec<f32>,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        Resampler { ratio: from.max(1) as f64 / to.max(1) as f64, used: 0, made: 0, carry: Vec::new() }
    }

    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        if (self.ratio - 1.0).abs() < 1e-9 {
            return input.to_vec();
        }
        self.carry.extend_from_slice(input);
        let have = self.used + self.carry.len() as u64;
        let mut out = Vec::with_capacity((input.len() as f64 / self.ratio) as usize + 1);
        loop {
            let start = (self.made as f64 * self.ratio) as u64;
            let end = ((self.made + 1) as f64 * self.ratio) as u64;
            if end > have || start >= have {
                break;
            }
            let (a, b) = ((start - self.used) as usize, ((end - self.used) as usize).max((start - self.used) as usize + 1));
            let s = &self.carry[a..b.min(self.carry.len())];
            out.push(s.iter().sum::<f32>() / s.len().max(1) as f32);
            self.made += 1;
        }
        let next = ((self.made as f64 * self.ratio) as u64).min(have);
        let drop = (next - self.used) as usize;
        self.carry.drain(..drop);
        self.used = next;
        out
    }
}

/// Root mean square of a buffer, 0..1 for full-scale audio.
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub fn rms(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt()
}

/// A mono 16-bit WAV written as audio arrives. The header's sizes are
/// brought up to date every few seconds, so a file cut off by a crash still
/// opens; [`read_wav`] also reads past a header that fell behind.
pub struct WavWriter {
    file: BufWriter<File>,
    rate: u32,
    samples: u64,
    since_header: u64,
}

impl WavWriter {
    pub fn create(path: &Path, rate: u32) -> std::io::Result<WavWriter> {
        let mut file = BufWriter::new(File::create(path)?);
        file.write_all(&header(rate, 0))?;
        Ok(WavWriter { file, rate, samples: 0, since_header: 0 })
    }

    pub fn write(&mut self, samples: &[f32]) -> std::io::Result<()> {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for s in samples {
            bytes.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
        }
        self.file.write_all(&bytes)?;
        self.samples += samples.len() as u64;
        self.since_header += samples.len() as u64;
        if self.since_header >= self.rate as u64 * 5 {
            self.update_header()?;
        }
        Ok(())
    }

    fn update_header(&mut self) -> std::io::Result<()> {
        self.file.flush()?;
        let f = self.file.get_mut();
        f.seek(SeekFrom::Start(0))?;
        f.write_all(&header(self.rate, self.samples))?;
        f.seek(SeekFrom::End(0))?;
        self.since_header = 0;
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<()> {
        self.update_header()?;
        self.file.flush()
    }
}

fn header(rate: u32, samples: u64) -> [u8; 44] {
    let data = (samples * 2).min(u32::MAX as u64 - 36) as u32;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&1u16.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * 2).to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

/// A mono 16-bit WAV written by [`WavWriter`]: its samples, all the way to
/// the end of the file even when the header's size fell behind (a crash).
pub fn read_wav(path: &Path) -> std::io::Result<Vec<f32>> {
    let mut bytes = Vec::new();
    File::open(path)?.read_to_end(&mut bytes)?;
    let start = bytes.windows(4).position(|w| w == b"data").map(|i| i + 8).unwrap_or(44).min(bytes.len());
    Ok(bytes[start..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect())
}

/// Where a WAV written by [`WavWriter`] keeps its samples: the byte they
/// start at, and how many there are to the end of the file (a crash can
/// leave the header's count behind).
fn wav_layout(f: &mut File) -> std::io::Result<(u64, u64)> {
    let mut head = Vec::with_capacity(64);
    Read::by_ref(f).take(64).read_to_end(&mut head)?;
    let start = head.windows(4).position(|w| w == b"data").map(|i| i as u64 + 8).unwrap_or(44);
    let len = f.metadata()?.len();
    Ok((start, len.saturating_sub(start) / 2))
}

/// How many samples a call track holds.
pub fn wav_samples(path: &Path) -> std::io::Result<u64> {
    Ok(wav_layout(&mut File::open(path)?)?.1)
}

/// `n` samples of a call track from sample `from` on: fewer near its end,
/// none past it. Reads only that part of the file, so playing back an
/// hour-long call never loads the whole of it.
pub fn read_wav_range(path: &Path, from: u64, n: usize) -> std::io::Result<Vec<f32>> {
    let mut f = File::open(path)?;
    let (start, len) = wav_layout(&mut f)?;
    if from >= len {
        return Ok(Vec::new());
    }
    let n = (n as u64).min(len - from) as usize;
    f.seek(SeekFrom::Start(start + from * 2))?;
    let mut bytes = vec![0u8; n * 2];
    f.read_exact(&mut bytes)?;
    Ok(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect())
}

/// How loud a track's talking is: the typical loudness (RMS) of its 50 ms
/// moments that stand well above its quiet ones. Looks at one second in
/// every four, so an hour-long call is measured in a blink. 0 when the
/// track is silent.
pub fn speech_level(path: &Path) -> std::io::Result<f32> {
    let mut f = File::open(path)?;
    let (start, len) = wav_layout(&mut f)?;
    const RATE: u64 = 16_000;
    const FRAME: usize = 800;
    let mut frames: Vec<f32> = Vec::new();
    let mut at = 0u64;
    let mut bytes = vec![0u8; RATE as usize * 2];
    while at < len {
        let n = (RATE.min(len - at)) as usize;
        f.seek(SeekFrom::Start(start + at * 2))?;
        f.read_exact(&mut bytes[..n * 2])?;
        let s: Vec<f32> = bytes[..n * 2].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        frames.extend(s.chunks_exact(FRAME).map(rms));
        at += RATE * 4;
    }
    Ok(talking_level(frames))
}

/// The typical loudness of the frames that are talking: well above the
/// quietest tenth, and above a whisper of hiss.
fn talking_level(mut frames: Vec<f32>) -> f32 {
    if frames.is_empty() {
        return 0.0;
    }
    frames.sort_by(|a, b| a.total_cmp(b));
    let floor = frames[frames.len() / 10];
    let talk: Vec<f32> = frames.into_iter().filter(|&v| v > (floor * 3.0).max(0.003)).collect();
    if talk.len() < 4 {
        return 0.0;
    }
    talk[talk.len() / 2]
}

/// The gain that brings a track's talking to a comfortable listening level.
/// Quiet mics are brought up (at most 5x), loud ones down (at most to half);
/// a silent track is left alone.
pub fn listening_gain(level: f32) -> f32 {
    const TARGET: f32 = 0.07;
    if level <= 0.0 {
        1.0
    } else {
        (TARGET / level).clamp(0.5, 5.0)
    }
}

/// Both sides of a call mixed for listening, each at its gain, as 16-bit
/// little-endian samples. Peaks where both talk at once are rounded off
/// rather than clipped.
pub fn mix_for_listening(me: &[f32], them: &[f32], gains: (f32, f32)) -> Vec<u8> {
    let n = me.len().max(them.len());
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let v = me.get(i).copied().unwrap_or(0.0) * gains.0 + them.get(i).copied().unwrap_or(0.0) * gains.1;
        let a = v.abs();
        let v = if a > 0.8 { v.signum() * (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh()) } else { v };
        out.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_small_buffers_match_one_big_one() {
        let input: Vec<f32> = (0..48_000).map(|i| ((i as f32) * 0.01).sin()).collect();
        let whole = Resampler::new(48_000, 16_000).push(&input);
        let mut r = Resampler::new(48_000, 16_000);
        let mut parts = Vec::new();
        for c in input.chunks(441) {
            parts.extend(r.push(c));
        }
        assert_eq!(whole.len(), 16_000);
        assert_eq!(parts.len(), whole.len());
        for (a, b) in parts.iter().zip(&whole) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn odd_rates_keep_time() {
        // An hour at 44.1 kHz in 10 ms buffers comes out as an hour at 16 kHz.
        let mut r = Resampler::new(44_100, 16_000);
        let buf = vec![0.1f32; 441];
        let mut n = 0usize;
        for _ in 0..360_000 {
            n += r.push(&buf).len();
        }
        assert!((n as i64 - 57_600_000).abs() <= 1, "{n}");
    }

    #[test]
    fn a_file_cut_off_mid_write_still_reads() {
        let dir = std::env::temp_dir().join(format!("commabird-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("me.wav");
        let mut w = WavWriter::create(&path, 16_000).unwrap();
        w.write(&vec![0.25f32; 16_000 * 7]).unwrap();
        // No finish: the header knows about 5 s, the file holds 7.
        drop(w);
        let back = read_wav(&path).unwrap();
        assert_eq!(back.len(), 16_000 * 7);
        assert!((back[0] - 0.25).abs() < 0.001);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_range_reads_the_same_samples_as_the_whole_file() {
        let dir = std::env::temp_dir().join(format!("commabird-wav-range-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("them.wav");
        let input: Vec<f32> = (0..16_000 * 3).map(|i| ((i as f32) * 0.003).sin() * 0.5).collect();
        let mut w = WavWriter::create(&path, 16_000).unwrap();
        w.write(&input).unwrap();
        w.finish().unwrap();
        let whole = read_wav(&path).unwrap();
        assert_eq!(wav_samples(&path).unwrap(), whole.len() as u64);
        let part = read_wav_range(&path, 20_000, 5_000).unwrap();
        assert_eq!(part, whole[20_000..25_000].to_vec());
        // Near and past the end: only what's there.
        assert_eq!(read_wav_range(&path, 47_000, 5_000).unwrap().len(), 1_000);
        assert!(read_wav_range(&path, 60_000, 5_000).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quiet_talking_is_brought_up_and_silence_left_alone() {
        let dir = std::env::temp_dir().join(format!("commabird-wav-level-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A quiet mic: talking at about 0.014 RMS for a few seconds out of 20.
        let mut quiet = vec![0.0005f32; 16_000 * 20];
        for (i, v) in quiet.iter_mut().enumerate().take(16_000 * 16).skip(16_000 * 4) {
            *v = ((i as f32) * 0.05).sin() * 0.02;
        }
        let path = dir.join("me.wav");
        let mut w = WavWriter::create(&path, 16_000).unwrap();
        w.write(&quiet).unwrap();
        w.finish().unwrap();
        let level = speech_level(&path).unwrap();
        assert!((level - 0.014).abs() < 0.002, "{level}");
        assert!(listening_gain(level) > 4.5);
        let silent = dir.join("them.wav");
        let mut w = WavWriter::create(&silent, 16_000).unwrap();
        w.write(&vec![0.0; 16_000 * 10]).unwrap();
        w.finish().unwrap();
        assert_eq!(listening_gain(speech_level(&silent).unwrap()), 1.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_mix_rounds_off_peaks() {
        let bytes = mix_for_listening(&[0.9, 0.1], &[0.9], (1.0, 1.0));
        let s: Vec<i16> = bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(s.len(), 2);
        assert!(s[0] > 26_000, "{}", s[0]);
        assert_eq!(s[1], (0.1f32 * 32767.0) as i16);
    }
}
