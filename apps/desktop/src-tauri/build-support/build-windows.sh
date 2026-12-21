#!/usr/bin/env bash
# Cross-compiles the Windows installer from Linux. Needs mingw-w64 (gcc and
# g++, posix threads), cmake, nsis, and jq. With --tests DIR, cross-compile the test
# executables instead, for an isolated interactive Windows desktop.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tauri="$(cd "$here/.." && pwd)"
target=x86_64-pc-windows-gnu
profile=release
if [[ ${1:-} == --tests ]]; then profile=debug; fi
# Older MinGW headers miss a struct ggml uses.
export CFLAGS_x86_64_pc_windows_gnu="-include $here/mingw-compat.h"
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc-posix CXX_x86_64_pc_windows_gnu=x86_64-w64-mingw32-g++-posix
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc-posix
# Cross-compiling would tune ggml to this build machine's CPU. AVX2/FMA/F16C
# run on every Intel CPU since 2013 (Haswell) and AMD since 2015, and make
# offline speech several times faster than plain SSE.
export TRANSCRIBE_CMAKE_ARGS="-DGGML_NATIVE=OFF -DGGML_AVX=ON -DGGML_AVX2=ON -DGGML_FMA=ON -DGGML_F16C=ON -DGGML_BMI2=ON"

# ggml names its MinGW libraries ggml.a, but rustc looks for libggml.a. Build
# once (cmake runs), add lib-prefixed copies, then build for real. The first
# pass is expected to fail at that point; its log is kept in target/.
fix_ggml_names() {
  local copied=0 f
  # Cargo 1.100+ puts build outputs in build/<crate>/<hash>/ rather than build/<crate>-<hash>/: match both.
  while IFS= read -r f; do
    cp -f "$f" "$(dirname "$f")/lib$(basename "$f")"
    copied=$((copied + 1))
  done < <(find "$tauri/target/$target/$profile/build" -path '*/transcribe-cpp-sys*/out/*' -name 'ggml*.a')
  echo "build-windows.sh: made lib-prefixed copies of $copied ggml libraries"
  if [ "$copied" = 0 ]; then
    echo "build-windows.sh: the first pass built no ggml*.a. Libraries it did build:" >&2
    find "$tauri/target/$target/$profile/build" -path '*/transcribe-cpp-sys*/out/*' \( -name '*.a' -o -name 'transcribe-link.json' \) >&2 || true
    find "$tauri/target/$target/$profile/build" -path '*/transcribe-cpp-sys*/out/*' -name 'transcribe-link.json' -exec cat {} \; >&2 || true
    echo "build-windows.sh: the first pass's log ends:" >&2
    tail -n 60 "$first_log" >&2
    exit 1
  fi
}
mkdir -p "$tauri/target"
first_log="$tauri/target/build-windows-first-pass.log"
if [[ $profile == debug ]]; then
  out="$(cd "${2:?missing test output directory}" && pwd)"
  cd "$tauri"
  cargo test --locked --lib --no-run --target "$target" >"$first_log" 2>&1 || true
  fix_ggml_names
  # Cargo's artifact messages give the path even if the target layout changes.
  test_binary() {
    cargo test --locked --target "$target" --no-run --message-format=json-render-diagnostics "$@" |
      jq -ers '[.[] | select(.reason == "compiler-artifact" and .profile.test and .executable != null) |
        .executable] | if length == 1 then .[0] else error("expected one test executable") end'
  }
  cp "$(test_binary --lib)" "$out/commabird-tests.exe"
  cp "target/$target/debug/WebView2Loader.dll" "$out/"
  mkdir -p "$out/build-support"
  cp build-support/electron-test.cjs "$out/build-support/"
  cd ../engine-tests
  export CARGO_TARGET_DIR="$tauri/target/engine-tests"
  cp "$(test_binary --test windows_focus)" "$out/windows-focus.exe"
  exit 0
fi
(cd "$tauri" && cargo build --locked --release --target "$target" >"$first_log" 2>&1) || true
fix_ggml_names

# Build an unsigned installer for testing.
cd "$tauri/.."
npm run tauri -- build --target "$target" --bundles nsis "$@"
