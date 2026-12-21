#!/bin/bash
# Plays a spoken two-person call through the live call cutter with the real
# voice detector (and an offline model, when one is downloaded), on a Mac:
#   build-support/call-test-mac.sh [absolute path to built binary] [absolute models folder]
# The call is made with `say` in two voices. It runs twice: on headphones
# (the mic hears only you) and on speakers (the mic also hears them).
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
bin="${1:-$here/target/release/commabird-source}"
models="${2:-$HOME/Library/Application Support/app.commabird.source/models}"
vad="$models/silero-vad-v6.2-F32.gguf"
[ -f "$vad" ] || { echo "no voice detector at $vad (start CommaBird Source setup or pass a test models folder)"; exit 1; }
model=""
for m in parakeet-unified-en parakeet-tdt ggml-small.en ggml-base.en ggml-large-v3-turbo; do
  found=$(ls "$models" 2>/dev/null | grep -i "^$m" | head -1 || true)
  if [ -n "$found" ]; then model="$models/$found"; break; fi
done
work=$(mktemp -d "${TMPDIR:-/tmp}/commabird-source-call-test.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
cd "$work"

voice() { say -v '?' | grep -q "^$1 " && echo "$1" || echo ""; }
me_voice=$(voice Daniel); them_voice=$(voice Samantha)
n=0
while IFS='|' read -r who text; do
  [ -z "$who" ] && continue
  v=$([ "$who" = me ] && echo "$me_voice" || echo "$them_voice")
  say ${v:+-v "$v"} -o "u$n.wav" --data-format=LEI16@16000 "$text"
  echo "$who u$n.wav" >> parts.txt
  n=$((n + 1))
done <<'EOF'
them|Hi Alex, thanks for joining the call today.
me|Happy to be here. What's on the agenda?
them|First the workshop date, and second the location for the new classes.
me|Sounds good.
them|Okay, great.
me|Let's start with the workshop date. I think Friday works best for the team and for our visitors.
them|Right.
me|Then the location can wait until next week.
them|Fine by me. So for next week, I'll bring the numbers from the last workshop. We can look at the signups, the number of people who came back after a week, and what people said in the survey about the afternoon classes. I want to know whether a longer session makes sense for small groups or only for teams with more than ten people. We can also check how many people took the bus, because that might help us pick a location that works for everyone.
me|Perfect, talk then.
EOF

/usr/bin/python3 - <<'PY'
import wave, struct, random
parts = [l.split() for l in open("parts.txt")]
def read(p):
    w = wave.open(p); d = w.readframes(w.getnframes()); w.close()
    return [s / 32768 for s in struct.unpack("<%dh" % (len(d) // 2), d)]
R = 16000
t = int(0.5 * R)
placed = []
for who, p in parts:
    a = read(p)
    placed.append((who, t, a))
    t += len(a) + int(0.7 * R)
total = t + 3 * R
def track(who, echo):
    out = [random.uniform(-1, 1) * 0.001 for _ in range(total)]
    for w, at, a in placed:
        if w == who:
            for i, v in enumerate(a): out[at + i] += v
        elif echo:
            d = int(0.04 * R)
            for i, v in enumerate(a): out[at + d + i] += v * 0.3
    return out
def write(p, x):
    w = wave.open(p, "wb"); w.setnchannels(1); w.setsampwidth(2); w.setframerate(R)
    w.writeframes(struct.pack("<%dh" % len(x), *[max(-32768, min(32767, int(v * 32767))) for v in x])); w.close()
write("them.wav", track("them", False))
write("me.wav", track("me", False))
write("me-speakers.wav", track("me", True))
for who, at, a in placed:
    print(f"said: {who:4} {at / R:6.2f} - {(at + len(a)) / R:6.2f}")
PY

echo "offline model: ${model:-none (turn times only)}"
echo; echo "== headphones =="
"$bin" --commabird-call-test "$vad" me.wav them.wav ${model:+"$model"}
echo; echo "== speakers (the mic hears them too) =="
"$bin" --commabird-call-test "$vad" me-speakers.wav them.wav ${model:+"$model"}
echo "Synthetic call check finished."
