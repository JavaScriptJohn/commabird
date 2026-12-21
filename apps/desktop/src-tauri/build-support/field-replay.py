#!/usr/bin/env python3
"""Repeat the field exercise with generated speech on a Mac.

Use --binary to point at the compiled app and --models for the two
verified files from speech-replay.py. No recording or network required.
This is a Whisper base.en baseline, with optional AI cleanup disabled.
"""
import argparse
import json
from pathlib import Path
import os
import re
import subprocess
import tempfile

CASES = [
    "Please review the latest build.",
    "Before we merge, can you check the Windows build?",
    "Do not publish this draft.",
    "Yes, please.",
    "No, thanks.",
    "If the tests pass, can we release it tomorrow?",
]


def words(text):
    return re.findall(r"\w+", text.casefold())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--models", type=Path, required=True)
    args = parser.parse_args()
    binary, models = args.binary.resolve(strict=True), args.models.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="field-check-") as folder:
        env = dict(os.environ, TMPDIR=folder, TEMP=folder, TMP=folder)
        samples = []
        for voice in ("Daniel", "Samantha"):
            for index, expected in enumerate(CASES):
                path = Path(folder) / f"{voice}-{index}.wav"
                subprocess.run(["say", "-v", voice, "-o", str(path), "--data-format=LEI16@16000", expected],
                               check=True, env=env)
                samples.append((voice, path, expected))
        replay = subprocess.run([binary, "--commabird-replay", models, "mic", *(p for _, p, _ in samples)],
                                capture_output=True, text=True, check=True, env=env)
        lines = replay.stdout.splitlines()
        if len(lines) != len(samples):
            raise ValueError("Unexpected number of recognition results")
        for (voice, path, expected), line in zip(samples, lines):
            result = json.loads(line)
            if result["file"] != str(path) or result["mic"] is not True:
                raise ValueError("Unexpected recognition result")
            text = result["text"].strip()
            print(json.dumps({
                "voice": voice, "expected": expected, "heard": text,
                "words_match": words(text) == words(expected),
                "exact": text == expected,
                "end_mark": text.endswith(expected[-1]),
                "kept_not": "not" in words(text) if "not" in words(expected) else None,
            }, ensure_ascii=False))


if __name__ == "__main__":
    main()
