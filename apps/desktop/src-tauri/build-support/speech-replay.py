#!/usr/bin/env python3
"""Repeat a dictation check with no microphone, history, API keys or typing.

Run from apps/desktop/src-tauri after cargo build, for example

    python3 build-support/speech-replay.py --models /tmp/commabird-models --fetch
    python3 build-support/speech-replay.py --models /tmp/commabird-models --mac-voices
    python3 build-support/speech-replay.py --models /tmp/commabird-models --public /tmp/ms-snsd --fetch

Only --fetch allows downloads. Reuse the same folders to run offline.
The optional public corpus is from https://github.com/microsoft/MS-SNSD
See its README for the individual source datasets and licenses.
"""

import argparse
import array
import hashlib
import json
import math
import os
import random
import re
import subprocess
import sys
import tempfile
import urllib.request
import wave
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
RATE = 16_000
MODELS = {
    "ggml-base.en.bin": (
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1",
        "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
    ),
    "silero-vad-v6.2-F32.gguf": (
        "https://huggingface.co/handy-computer/silero-vad-v6.2-gguf/resolve/97bbd75179f535e4708bccdf61e9278b8b60dfc7",
        "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
    ),
}


def checked(path, url, digest, fetch):
    if path.is_file():
        if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f"{path} does not match the expected SHA-256. Use a fresh test folder.")
        return
    if not fetch:
        raise ValueError(f"Missing {path}. Use --fetch once to download fixtures.")
    path.parent.mkdir(parents=True, exist_ok=True)
    print(f"Downloading {path.name}", file=sys.stderr)
    with urllib.request.urlopen(url, timeout=120) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Checksum mismatch for {path.name}")
    with path.open("xb") as out:
        out.write(data)


def read(path):
    with wave.open(str(path), "rb") as wav:
        if wav.getparams()[:3] != (1, 2, RATE):
            raise ValueError(f"Expected mono PCM16 at 16 kHz in {path}")
        samples = array.array("h", wav.readframes(wav.getnframes()))
        if sys.byteorder != "little":
            samples.byteswap()
        return samples


def write(path, samples):
    pcm = array.array("h", (max(-32768, min(32767, round(v))) for v in samples))
    if sys.byteorder != "little":
        pcm.byteswap()
    with wave.open(str(path), "wb") as wav:
        wav.setparams((1, 2, RATE, 0, "NONE", "none"))
        wav.writeframes(pcm.tobytes())
    return path


def rms(samples):
    return math.sqrt(sum(x * x for x in samples) / len(samples))


def public_clips(directory, tmp, fetch):
    manifest = json.loads((HERE / "replay/ms-snsd.json").read_text())
    base = "https://raw.githubusercontent.com/microsoft/MS-SNSD/" + manifest["revision"]
    for name, digest in manifest["sha256"].items():
        checked(directory / name, f"{base}/{name}", digest, fetch)

    # Background speech in a living room isn't a negative example. Only
    # keyboard and air conditioner recordings are scored as noise. Report
    # the office and kitchen recordings separately (coughs, voices, etc.).
    for name in manifest["sha256"]:
        if name.startswith("clean_test/"):
            continue
        pcm = read(directory / name)
        stem = Path(name).stem
        group = stem.split("_")[0]
        step = RATE * 3
        for i in range(0, len(pcm) - step + 1, step):
            path = write(tmp / f"{stem}-{i // step:03d}.wav", pcm[i:i + step])
            yield group, path, None

    # The first set covers a 40 dB range. A separate set uses real room
    # sounds mixed 12 dB below the voice, with the entire clip turned down.
    held_out = set(range(43, 1100, 73))
    fan = read(directory / "noise_test/AirConditioner_4.wav")
    keys = read(directory / "noise_train/Typing_2.wav")
    for name in manifest["sha256"]:
        if not name.startswith("clean_test/"):
            continue
        stem = Path(name).stem
        samples = read(directory / name)
        if int(stem[5:]) in held_out:
            yield "Quiet holdout", write(tmp / f"{stem}-quiet.wav", (x * 0.01 for x in samples)), True
            for label, noise in [("fan", fan), ("keyboard", keys)]:
                part = noise[:len(samples)]
                volume = rms(samples) * 0.25 / rms(part)
                mix = ((x + y * volume) * 0.05 for x, y in zip(samples, part))
                yield f"Speech with {label}", write(tmp / f"{stem}-{label}.wav", mix), True
        else:
            for gain in (1, 0.05, 0.01):
                path = write(tmp / f"{stem}-{gain}.wav", (gain * x for x in samples))
                yield f"Speech x{gain}", path, True


def mac_voices(tmp):
    phrases = ["Yes", "No", "Hi", "Sure", "Stop", "Send it", "Thanks", "Okay",
               "I will be there at three", "Could we move this meeting to Thursday",
               "Thank you", "Bye", "Thank you for the update"]
    for voice in ("Daniel", "Samantha"):
        print("Generating synthetic speech with " + voice, file=sys.stderr)
        for i, phrase in enumerate(phrases):
            path = tmp / f"{voice}-{i}.wav"
            text = phrase + ("?" if i == 9 else ".")
            if i < 2:
                plain = tmp / f"{voice}-{i}-plain.wav"
                subprocess.run(["say", "-v", voice, "-o", str(plain), "--data-format=LEI16@16000", phrase], check=True)
                yield "Other synthetic speech", plain, True
            subprocess.run(["say", "-v", voice, "-o", str(path), "--data-format=LEI16@16000", text], check=True)
            reply = phrase in ("Thank you", "Bye")
            group = "Short replies" if reply else "Other synthetic speech"
            expected = phrase if reply else True
            yield group, path, expected
            if phrase not in ("Thank you", "Bye", "Yes", "No"):
                continue
            pcm = read(path)
            rng = random.Random(200 + i)
            pause = [0] * (RATE // 2)
            for label, samples in [
                ("quiet", (0.03 * x for x in pcm)),
                ("pause", pause + list(pcm) + pause),
                ("fan", (x + 40 * math.sin(2 * math.pi * 110 * j / RATE) for j, x in enumerate(pcm))),
                ("hiss", (x + rng.gauss(0, 30) for x in pcm)),
            ]:
                yield group, write(tmp / f"{voice}-{i}-{label}.wav", samples), expected


        pause = [0] * RATE
        first = list(read(tmp / f"{voice}-9.wav"))
        last = list(read(tmp / f"{voice}-8.wav"))
        joined = pause + first + pause + last + pause
        yield "Other synthetic speech", write(tmp / f"{voice}-long.wav", joined), True


def synthetic_noise(tmp):
    # Deterministic negatives for platforms without a speech synthesizer.
    n = RATE * 3
    silence = [0] * n
    for name, pcm in [("empty", silence), ("tiny", [1, -1] * (n // 2)),
                      ("single-click", [0] * RATE + [9000] + [0] * (n - RATE - 1)),
                      ("dc", [30] * n)]:
        yield "Synthetic noise", write(tmp / f"{name}.wav", pcm), False
    for seed in range(10):
        rng = random.Random(seed)
        for kind in ("hiss", "hum", "click", "tap", "chime", "breath", "fan", "rumble", "pulse", "sweep"):
            omega = 2 * math.pi / RATE
            if kind in ("click", "tap", "chime"):
                samples = silence.copy()
                for _ in range(1 if kind == "chime" else seed + 2):
                    start = rng.randrange(n - 4000)
                    hz = rng.randrange(850, 2500) if kind == "chime" else rng.randrange(75, 240)
                    decay = 1200 if kind == "chime" else 80
                    for i in range(4000):
                        wavelet = rng.gauss(0, 1) if kind == "click" else math.sin(omega * hz * i)
                        samples[start + i] += 5000 * math.exp(-i / decay) * wavelet
            elif kind == "hum":
                samples = [200 * math.sin(omega * (50 + seed) * i) for i in range(n)]
            elif kind == "hiss":
                samples = [rng.gauss(0, 10 + seed * 10) for _ in range(n)]
            elif kind == "breath":
                samples = [rng.gauss(0, 2 + 600 * math.sin(i * math.pi / n) ** 12) for i in range(n)]
            elif kind == "pulse":
                period = 2600 + seed * 400
                samples = [rng.gauss(0, 800 if i % period < 750 else 8) for i in range(n)]
            elif kind == "sweep":
                samples = [700 * math.sin(omega * i * (600 + (1300 + seed * 200) * i / n)) for i in range(n)]
            else:
                decay = 0.93 if kind == "fan" else 0.996
                samples, state = [], 0
                for _ in range(n):
                    state = state * decay + rng.gauss(0, 4 + seed * 2)
                    samples.append(state)
            yield "Synthetic noise", write(tmp / f"{kind}-{seed}.wav", samples), False


def check(args, mode, cases, tmp):
    counts = defaultdict(lambda: [0, 0, 0])
    failures = []
    # Small batches also fit the Windows command line limit.
    for index in range(0, len(cases), 80):
        batch = cases[index:index + 80]
        print(f"Checking {mode} {index + 1}–{index + len(batch)} of {len(cases)}", file=sys.stderr)
        cmd = [args.commabird.resolve(), "--commabird-replay", args.models.resolve(), mode]
        # Keep diagnostic logs separate from the installed app's log.
        env = dict(os.environ, TMPDIR=str(tmp), TEMP=str(tmp), TMP=str(tmp))
        result = subprocess.run(cmd + [path for _, path, _ in batch], env=env, check=True,
                                capture_output=True, encoding="utf-8", errors="replace")
        rows = [json.loads(line) for line in result.stdout.splitlines()]
        if len(rows) != len(batch):
            raise ValueError(f"Expected {len(batch)} results, got {len(rows)}")
        for (group, path, expected), row in zip(batch, rows):
            if row["file"] != str(path) or row["mic"] != (mode == "mic"):
                raise ValueError("Unexpected replay order")
            text = row["text"].strip()
            values = counts[group]
            values[0] += 1
            values[1] += int(row["sent"])
            values[2] += int(bool(text))
            if isinstance(expected, str):
                ok = re.sub(r"[.!?]+$", "", text).casefold() == expected.casefold()
            elif expected is not None:
                ok = bool(text) == expected
            else:
                # Public environments can contain real background speech.
                # Score the fallback separately from the model's own VAD hits.
                ok = group not in ("Typing", "AirConditioner") or row["speech_ms"] > 0 or not row["sent"]
            # Ambiguous real-world recordings are scored separately. A
            # generated noise reaching the recognizer is already a miss,
            # even if it happens to decode to an empty string this time.
            if group in ("Unvoiced burst", "Synthetic noise") and row["sent"]:
                ok = False
            if not ok:
                failures.append(path.name)
                # Only generated cases can be described in a public log.
                if args.public is None:
                    print(json.dumps({
                        "clip": path.name, "ms": len(read(path)) * 1000 // RATE,
                        "pcm": hashlib.sha256(path.read_bytes()).hexdigest()[:12],
                        **{k: row[k] for k in ("mic", "speech_ms", "loud_ms", "periodic_ms",
                                             "verdict", "sent", "text")},
                    }), file=sys.stderr)
    print(f"{mode:22s} {'clips':>6} {'sent':>6} {'text':>6}")
    for name, (total, sent, kept) in counts.items():
        print(f"{name:22s} {total:6d} {sent:6d} {kept:6d}")
    if failures:
        print("Failed checks for " + ", ".join(failures), file=sys.stderr)
    return len(failures)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--models", type=Path, required=True, help="dedicated model folder")
    parser.add_argument("--commabird", type=Path, default=HERE.parent / "target/debug" / ("commabird-source.exe" if sys.platform == "win32" else "commabird-source"))
    parser.add_argument("--mode", choices=["raw", "mic", "both"], default="both")
    parser.add_argument("--mac-voices", action="store_true", help="generate new clips using the installed Daniel and Samantha voices")
    parser.add_argument("--public", type=Path, help="folder for pinned MS-SNSD fixtures")
    parser.add_argument("--fetch", action="store_true", help="download missing models and requested public fixtures")
    args = parser.parse_args()
    if not args.commabird.is_file():
        parser.error("Build CommaBird with cargo build or pass --commabird PATH")
    for filename, (base, digest) in MODELS.items():
        checked(args.models / filename, f"{base}/{filename}", digest, args.fetch)
    with tempfile.TemporaryDirectory(prefix="commabird-replay-") as folder:
        tmp = Path(folder)
        rng = random.Random(73)
        burst = write(tmp / "burst.wav", (rng.uniform(-1150, 1150) if RATE <= n < RATE * 2
                                        else rng.uniform(-1, 1) for n in range(3 * RATE)))
        cases = [("Unvoiced burst", burst, False)] + list(synthetic_noise(tmp))
        if args.mac_voices:
            cases.extend(mac_voices(tmp))
        if args.public:
            cases.extend(public_clips(args.public, tmp, args.fetch))
        modes = ["mic", "raw"] if args.mode == "both" else [args.mode]
        return int(sum(check(args, mode, cases, tmp) for mode in modes) > 0)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(getattr(exc, "stderr", None) or str(exc), file=sys.stderr)
        sys.exit(2)
