//! Hidden commands for measuring call transcripts on recorded calls, with
//! the offline engine (no keys needed), so a change to the call path can be
//! checked against real recordings before it ships.
//!
//! `CommaBird --commabird-call-ref <vad.gguf> <model> <track.wav>`: one track
//! transcribed in long pieces (the voice detector's stretches joined up to
//! 25 s), each printed with its time: a reference to compare against.
//!
//! `CommaBird --commabird-call-eval <vad.gguf> <model> <me.wav> <them.wav | -> [options]`:
//! the call as the app records it: the cutter's turns, each transcribed and
//! checked the way the app does, then the mic's echo lines dropped.
//! Options: `--aec` (the mic is raw: run the echo canceller on it first),
//! `--clean` (the app's mic cleaning: canceller and noise suppression),
//! `--hints a,b,c` (the word list), `--old` (the path as it was before the
//! call checks), `--json <file>` (the lines, for scoring).

use crate::calllines::{self, Line, Side};
use crate::calllive::{Live, Piece};
use crate::{callturn, dsp};
use std::path::Path;

const RATE: usize = 16_000;

fn read(p: &str) -> Vec<f32> {
    crate::callaudio::read_wav(Path::new(p)).unwrap_or_else(|e| {
        eprintln!("{p}: {e}");
        std::process::exit(2)
    })
}

fn detector(vad: &str) -> impl Fn(&[f32]) -> Option<Vec<(usize, usize)>> + '_ {
    move |pcm: &[f32]| match crate::engine::speech(vad, pcm) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("voice detector: {e}");
            None
        }
    }
}

pub fn reference(args: &[String]) -> ! {
    let [vad, model, wav, ..] = args else {
        eprintln!("usage: --commabird-call-ref <vad.gguf> <model> <track.wav>");
        std::process::exit(2)
    };
    let pcm = read(wav);
    let det = detector(vad);
    let spans = crate::meeting::talking_by(&pcm, &det);
    // Join stretches into pieces of at most 25 s, cut only in quiet.
    let mut pieces: Vec<(usize, usize)> = Vec::new();
    for (a, b) in spans {
        let a = a.saturating_sub(RATE / 4);
        let b = (b + RATE / 4).min(pcm.len());
        match pieces.last_mut() {
            Some(p) if b - p.0 <= 25 * RATE && a <= p.1 + 2 * RATE => p.1 = b,
            _ => pieces.push((a, b)),
        }
    }
    for (a, b) in pieces {
        let text = crate::engine::transcribe(model, &pcm[a..b], Some("en".into()), Vec::new()).unwrap_or_else(|e| format!("[{e}]"));
        println!("[{:7.2} - {:7.2}] {}", a as f32 / RATE as f32, b as f32 / RATE as f32, text.trim());
    }
    crate::engine::stop();
    std::process::exit(0)
}

pub fn eval(args: &[String]) -> ! {
    let [vad, model, me, them, rest @ ..] = args else {
        eprintln!("usage: --commabird-call-eval <vad.gguf> <model> <me.wav> <them.wav | -> [--aec] [--clean] [--hints a,b] [--old] [--json out]");
        std::process::exit(2)
    };
    let flag = |f: &str| rest.iter().any(|a| a == f);
    let value = |f: &str| rest.iter().position(|a| a == f).and_then(|i| rest.get(i + 1)).cloned();
    let old = flag("--old");
    let hints: Vec<String> = value("--hints").map(|h| h.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
    let me_raw = read(me);
    let them = if them == "-" { Vec::new() } else { read(them) };
    let has_them = !them.is_empty();
    let me = if flag("--clean") {
        run_chain(&me_raw, &them, crate::echo::EchoCanceller::for_call(has_them))
    } else if flag("--aec") && has_them {
        run_chain(&me_raw, &them, crate::echo::EchoCanceller::new())
    } else {
        me_raw
    };
    if let Some(out) = value("--save-mic") {
        let mut w = crate::callaudio::WavWriter::create(Path::new(&out), RATE as u32).expect("save");
        let _ = w.write(&me);
        let _ = w.finish();
    }
    let det = detector(vad);
    let mut detect = |_: Side, pcm: &[f32]| crate::meeting::talking_by(pcm, &det);
    let mut live = Live::new(has_them);
    let q = RATE / 4;
    let mut pieces: Vec<Piece> = Vec::new();
    let mut at = 0;
    let mut looked = 0;
    while at < me.len().max(them.len()) {
        let end = at + q;
        let cut = |v: &[f32]| v[at.min(v.len())..end.min(v.len())].iter().copied().chain(std::iter::repeat(0.0)).take(q).collect::<Vec<f32>>();
        live.push(&cut(&me), &if has_them { cut(&them) } else { Vec::new() });
        at = end;
        if live.recorded() >= looked + RATE {
            looked = live.recorded();
            pieces.extend(live.step(&mut detect, false));
        }
    }
    pieces.extend(live.step(&mut detect, true));
    let floors = callturn::Floors::of(&me, &them);
    let mut lines: Vec<Line> = Vec::new();
    let mut said = String::new();
    for p in &pieces {
        if p.pcm.len() < RATE / 5 {
            continue;
        }
        let t = p.turn;
        let (text, why) = if old {
            let raw = crate::engine::transcribe(model, &p.pcm, Some("en".into()), hints.clone()).unwrap_or_else(|e| format!("[{e}]"));
            let kept = crate::textflow::strip_echo(&crate::textflow::drop_stray_script(&raw, "auto", None), &hints, None, None);
            (kept, raw)
        } else {
            let plan = callturn::plan(&p.pcm, floors.get(t.side));
            let words = if plan.hints { hints.clone() } else { Vec::new() };
            let raw = crate::engine::transcribe(model, &p.pcm, Some("en".into()), words).unwrap_or_else(|e| format!("[{e}]"));
            let kept = callturn::keep(&raw, &plan, &hints, "auto", Some(&said));
            (kept, format!("{raw}   <{} ms voiced, hints {}>", plan.voiced_ms, plan.hints))
        };
        println!(
            "{:4} {:7.2}-{:7.2}  {:<60} | {}",
            if t.side == Side::Me { "you" } else { "them" },
            t.a as f32 / RATE as f32,
            t.b as f32 / RATE as f32,
            text,
            why
        );
        if !text.trim().is_empty() {
            said.push(' ');
            said.push_str(&text);
        }
        lines.push(Line { side: t.side, start_ms: calllines::ms(t.a), end_ms: calllines::ms(t.b), text: calllines::capitalized(&text) });
    }
    let (lines, dropped) = calllines::drop_echo(calllines::in_order(lines));
    // The quiet check reads the tracks back as the app saved them.
    let dir = std::env::temp_dir().join(format!("commabird-call-eval-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    for (name, pcm) in [("me.wav", &me), ("them.wav", &them)] {
        if let Ok(mut w) = crate::callaudio::WavWriter::create(&dir.join(name), RATE as u32) {
            let _ = w.write(pcm);
            let _ = w.finish();
        }
    }
    let (lines, quiet) = crate::meeting::drop_quiet(lines, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    println!("\n{} lines, {dropped} dropped as echo, {quiet} as too quiet\n", lines.len());
    print!("{}", calllines::markdown("Call eval", &lines, "", None));
    if let Some(out) = value("--json") {
        let _ = std::fs::write(out, serde_json::to_string_pretty(&lines).unwrap_or_default());
    }
    let _ = dsp::rms(&[]);
    crate::engine::stop();
    std::process::exit(0)
}

/// Runs a mic chain over the whole mic track in quarter seconds, as the
/// recorder does, with the computer's sound beside it.
fn run_chain(me: &[f32], them: &[f32], mut chain: crate::echo::EchoCanceller) -> Vec<f32> {
    let q = RATE / 4;
    let mut out = Vec::with_capacity(me.len());
    for (i, c) in me.chunks(q).enumerate() {
        let from = (i * q).min(them.len());
        let to = (from + c.len()).min(them.len());
        out.extend(chain.process(c, &them[from..to]));
    }
    out.extend(chain.finish());
    out
}
