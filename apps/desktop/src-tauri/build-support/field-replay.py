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
import sys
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


def marks(text):
    # Count words before each mark. Moving a comma should fail even if the
    # transcript still has the right number and sequence of marks.
    positions = []
    word_count = 0
    for token in re.findall(r"\w+|[^\w\s]", text):
        if re.match(r"\w", token):
            word_count += 1
        else:
            positions.append((word_count, token))
    return positions


def summarize(results, counts, kept):
    """Publish aggregate scores only. Keep transcripts and paths out of the summary."""
    path = os.environ.get("GITHUB_STEP_SUMMARY")
    if not path:
        return
    total = len(results)
    negated = sum(row["kept_not"] is not None for row in results)
    with open(path, "a", encoding="utf-8") as summary:
        print("### English speech check\n", file=summary)
        print("Two generated voices · Whisper base.en · Microphone processing · AI cleanup off\n",
              file=summary)
        print("| Measure | Matched |\n| --- | ---: |", file=summary)
        for name, key in [("Words in order, ignoring case", "words_match"),
                          ("Punctuation in position", "punctuation"),
                          ("Final mark", "end_mark"),
                          ("Exact text including case", "exact")]:
            print(f"| {name} | {counts[key]}/{total} |", file=summary)
        print(f"| Retained ‘not’ where expected | {kept}/{negated} |\n", file=summary)
        print("These are generated examples. Real microphone and field reports are counted separately.",
              file=summary)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--models", type=Path, required=True)
    parser.add_argument("--check", action="store_true", help="check words, punctuation and negation in CI")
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
        results = []
        for (voice, path, expected), line in zip(samples, lines):
            result = json.loads(line)
            if result["file"] != str(path) or result["mic"] is not True:
                raise ValueError("Unexpected recognition result")
            text = result["text"].strip()
            record = {
                "voice": voice, "expected": expected, "heard": text,
                "words_match": words(text) == words(expected),
                "exact": text == expected,
                "end_mark": text.endswith(expected[-1]),
                "punctuation": marks(text) == marks(expected),
                "kept_not": "not" in words(text) if "not" in words(expected) else None,
            }
            print(json.dumps(record, ensure_ascii=False))
            results.append(record)

        if args.check:
            counts = {key: sum(row[key] for row in results)
                      for key in ("words_match", "exact", "end_mark", "punctuation")}
            count = len(samples)
            print(f"Generated sentences ({count} total) {counts}", file=sys.stderr)
            kept = sum(row["kept_not"] is True for row in results)
            summarize(results, counts, kept)
            # Whisper base.en can split an introductory clause into two
            # sentences and vary initial capitalization. Track both. Never
            # accept a dropped word, changed negation or missing end mark.
            if (count != 12 or counts["words_match"] != count or counts["end_mark"] != count
                    or counts["punctuation"] < count - 1 or counts["exact"] < count - 2
                    or kept != 2):
                raise SystemExit("Generated speech fell below the recorded desktop baseline")


if __name__ == "__main__":
    main()
