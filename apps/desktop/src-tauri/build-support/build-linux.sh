#!/usr/bin/env bash
# Builds the Linux packages (.deb and AppImage) on Ubuntu 24.04 or later,
# which is also the oldest system they run on (glibc 2.39). Needs:
#   apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
#     librsvg2-dev libasound2-dev libdbus-1-dev cmake patchelf file
# Build local packages. No signing credentials are needed.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tauri="$(cd "$here/.." && pwd)"
# Same CPU baseline as Windows: AVX2/FMA/F16C (Intel 2013+, AMD 2015+), not
# tuned to the build machine.
export TRANSCRIBE_CMAKE_ARGS="-DGGML_NATIVE=OFF -DGGML_AVX=ON -DGGML_AVX2=ON -DGGML_FMA=ON -DGGML_F16C=ON -DGGML_BMI2=ON"
cd "$tauri/.."
npm run tauri -- build --bundles deb,appimage "$@"
