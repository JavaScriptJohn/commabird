# Build CommaBird from source

## Check a change on GitHub

Open a pull request against `main` and follow its **Checks** tab. The [Desktop workflow](../.github/workflows/desktop.yml) also runs on pushes to `main` and `v*-source` tags. Maintainers can rerun it from [Actions → Desktop → Run workflow](https://github.com/JavaScriptJohn/commabird/actions/workflows/desktop.yml). Select the intended branch and match the run’s commit to the change.

The workflow uses disposable GitHub-hosted machines. Windows exercises a native editor, three Chrome field types and an Electron composer. macOS checks private pasteboards and replays synthetic speech with two voices. Linux sends a real paste to an isolated X display. Each machine builds its own test package and checks profile isolation. Chromium and WebKit also exercise the self-contained offline demo.

Jobs require no personal computers, API keys, microphone, desktop profiles or developer certificates. Test bundles disappear with their runners. Nothing is uploaded to the installer feed. The public website check reads the download and update routes without running the downloaded files.

The Mac job launches the packaged app with temporary settings and checks its activation policy and main window. It covers an older profile with no Dock preference, a menu bar launch, and a background launch followed by a Launch Services reopen. This uses the same `--hidden` argument as a login launch, without registering a login item. Chromium and WebKit check that only the Mac interface offers the switch.

For a hands-on check, toggle **Settings → System → Hide the Dock icon** several times. Close and reopen the window from the menu bar and Finder. Switch away immediately after hiding the icon and confirm focus stays where you put it. In the practice field, try ⌘A, ⌘C, ⌘V and ⌘Z with the icon hidden, then turn the switch off to restore the Dock and ⌘Tab entry.

Windows and Linux also download the pinned offline cleanup engine to a disposable directory. They check its size and SHA-256 digest, unpack it with the app’s installer and confirm the server and library are present. The test never starts the downloaded server or sends it any data.

The macOS replay sends 64 synthesized speech clips and 105 noise or unvoiced clips through both audio paths. No generated noise should reach recognition. A separate set of 12 sentences checks offline English recognition with cleanup off. All words, both negations and all ending marks must survive. The recorded baseline also requires correct punctuation placement on at least 11 sentences and an exact match including case on at least 10. The job prints the synthetic examples for review.

## Reproduce a check independently

Start at the root of your checkout or extracted source archive. Spaces in paths are fine for the browser and Mac commands. Use a Linux path without spaces for the MinGW helper. No Git checkout, GitHub runner, publishing tokens, Firebase project or Apple Developer account is required.

These are independent entry points. Rust alone can run the portable tests. Node alone can build the demo. Building the desktop app needs both toolchains. First-time installs or builds can contact public registries. Offline repeats require populated caches.

## 1. Browser interface

Use Node.js 22.12 or later with npm. Keep the included `.npmrc` and lockfile.

```sh
npm ci --ignore-scripts --no-audit --no-fund
npm run typecheck
npm run build --workspace @commabird/desktop
npm run demo --workspace @commabird/desktop
```

Open `apps/desktop/dist/CommaBird.html`. A later web or native build replaces `dist`. Run the demo command last if keeping the HTML. No dev server is needed for this file. For live UI edits use `npm run dev --workspace @commabird/desktop` and open the loopback address on port 1468. Close it before starting Tauri dev.

## 2. Speech and text logic

Use stable Rust with Cargo. Desktop metadata declares Rust 1.94 as the minimum. The engine suite exercises text rules, audio cutting, simulated calls, silence, mixed scripts and other behavior. It uses no microphone or live API service.

```sh
cargo test --release --locked --manifest-path apps/desktop/engine-tests/Cargo.toml
```

The release profile speeds up the audio simulations. A passing run does not demonstrate a successful paste on a particular desktop.

## 3. Native desktop

After installing the npm dependencies, provide a C/C++ compiler, CMake and the platform prerequisites below. Check [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your toolchain.

- **macOS** uses Xcode with the macOS SDK, Swift and CMake. The Mac build was tested on Apple silicon. Apple on-device speech and writing features depend on the system and language.
- **Ubuntu 24.04 x86-64** uses X11 for the hotkey and clipboard checks. Have `build-essential pkg-config cmake file libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libasound2-dev libdbus-1-dev libpulse-dev libssl-dev` installed. Native credentials use the system secret service. The isolated clipboard check also uses `xvfb xauth`. Wayland remains unverified.
- **Windows** needs WebView2 and the Windows development toolchain. Use a disposable desktop for focus and clipboard tests. The MinGW helper on Ubuntu builds Windows test executables. Run native Windows tests in a separate interactive session.

```sh
npm run build --workspace @commabird/desktop
cargo test --locked --lib --manifest-path apps/desktop/src-tauri/Cargo.toml
```

To open the desktop app for development, run `npm run tauri --workspace @commabird/desktop -- dev`. This starts the dev server and app. Microphone tests can open a real device. System permissions and global shortcuts apply to the active user. The menu bar or tray icon stays active after the window closes. Use **Quit** there to exit.

To bundle a standalone local Mac app without a developer identity, use a fresh shell without signing or notarization credentials.

```sh
CARGO_PROFILE_DEV_STRIP=none npm run tauri --workspace @commabird/desktop -- build --debug --bundles app --ci -- --locked
APP="apps/desktop/src-tauri/target/debug/bundle/macos/CommaBird Source.app"
codesign --verify --deep --strict "$APP"
codesign -dv "$APP" 2>&1
BIN="$APP/Contents/MacOS/commabird-source"
```

Expect `Identifier=app.commabird.source` and `Signature=adhoc`. The strip override avoids a proc-macro loader failure observed with a local reduced-debug Rust configuration. The local app carries an ad hoc signature with no publisher or notarization. Do not install over another app. If you use `CARGO_TARGET_DIR`, adjust these paths.

To build a Linux binary with its own web assets, run the web build first, then use the following commands.

```sh
cargo build --locked --manifest-path apps/desktop/src-tauri/Cargo.toml --bins --features tauri/custom-protocol
BIN=apps/desktop/src-tauri/target/debug/commabird-source
```

## 4. Verify without personal data

Python 3.10 or newer and the standard library are enough for the smoke scripts. Use the local `BIN` from the previous section. The first command creates two fictional profiles in a temporary folder and uses the executable’s read-only MCP interface. It checks default denial, explicit consent, revocation and separation.

```sh
CHECKS=apps/desktop/src-tauri/build-support
python3 "$CHECKS/profile-smoke.py" --binary "$BIN"
```

The next command explicitly downloads Whisper base.en and Silero to a dedicated test directory if missing. It verifies their hashes and runs the noise checks. Leave off `--fetch` to require local files. The repository does not include either model.

```sh
MODELS="$(mktemp -d)"
python3 "$CHECKS/speech-replay.py" --commabird "$BIN" --models "$MODELS" --fetch
```

On a Mac with Daniel and Samantha voices installed, reuse the same directory to generate test speech locally.

```sh
python3 "$CHECKS/speech-replay.py" --commabird "$BIN" --models "$MODELS" --mac-voices
python3 "$CHECKS/field-replay.py" --binary "$BIN" --models "$MODELS"
```

The first run uses the same synthetic cases through two paths. The second prints one JSON record per voice and sentence. Look at exact text, preserved words, final punctuation and negation separately. It measures speech recognition with optional AI cleanup off. These clips are synthetic. Neither command records your microphone. Delete the dedicated models directory when finished if desired.

On Linux, run the following clipboard test only in a disposable X display. The test changes that display’s clipboard and synthesizes keystrokes. It is intentionally skipped by the normal suite.

```sh
xvfb-run -a cargo test --locked --manifest-path apps/desktop/src-tauri/Cargo.toml --lib -- --ignored --exact x11_test::paste_and_restore
```

To cross-compile the Windows tests on Ubuntu x86-64, install the `x86_64-pc-windows-gnu` Rust target, MinGW GCC and G++ with POSIX threads, CMake, jq and the native build tools. Use Cargo’s default target directory.

```sh
mkdir -p windows-checks
bash apps/desktop/src-tauri/build-support/build-windows.sh --tests windows-checks
```

Run the resulting executables only in an isolated Windows desktop. They can interact with the active window or clipboard. Cross-compilation alone does not exercise Windows behavior. Official signing, updater feeds and publishing are separate from this build.

## Optional offline interface check

With Playwright and its Chromium and WebKit browsers installed, run the following after building the demo. This check opens the generated HTML locally. It simulates the three desktop interfaces, presses the practice shortcut, compares two history versions and checks the chip, call card, Share screen and simulated clipboard. It fails on browser errors or a network request.

```sh
node apps/desktop/tools/check-demo.cjs
```

Playwright is optional and excluded from the build dependencies. Install it separately if needed. You can point the test at a local Chrome executable using the `COMMABIRD_CHROMIUM` environment variable.
