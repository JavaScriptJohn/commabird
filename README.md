<p align="center"><img src="apps/desktop/src-tauri/icons/128x128@2x.png" width="88" alt=""></p>

<h1 align="center">CommaBird</h1>

<p align="center"><strong>You talk. The bird types.</strong><br>
Free, open-source voice typing for Windows, macOS and Linux.</p>

<p align="center"><a href="https://commabird.com/#download"><strong>Download</strong></a> · <a href="https://commabird.com/#demo">Watch 30 seconds</a> · <a href="#try-it-without-a-microphone">Try the demo</a> · <a href="docs/BUILDING.md">Build from source</a> · <a href="CONTRIBUTING.md">Contribute</a></p>

<p align="center"><a href="https://github.com/JavaScriptJohn/commabird/actions/workflows/desktop.yml"><img alt="Desktop checks on Windows, macOS and Linux" src="https://github.com/JavaScriptJohn/commabird/actions/workflows/desktop.yml/badge.svg?branch=main"></a></p>

Put the cursor in a message, document or code editor. Hold your shortcut, speak, then release. CommaBird types into the field where you started. You can dictate on your own computer without an account, subscription or API key.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/home-dark.png">
  <img src="docs/home-light.png" alt="CommaBird’s desktop demo showing the recording shortcut, an offline speech model and the result of dictating Let’s meet at four tomorrow.">
</picture>

## Get the desktop app

| Platform | Download | Requirements |
| --- | --- | --- |
| Windows | [Installer](https://commabird.com/download/windows) | Windows 10 or 11, x64 |
| Mac | [Disk image](https://commabird.com/download/mac) | Apple silicon, macOS 12+ |
| Linux beta | [Debian package](https://commabird.com/download/linux) | Ubuntu 24.04+, x64, X11 |

The Windows installer is unsigned and may trigger SmartScreen. You can check the [Mac publisher](https://commabird.com/privacy#publisher) and [current version](https://commabird.com/#download) before installing. Cancel if you are unsure about a file.

1. Choose a microphone and a shortcut. On Mac, allow Microphone and Accessibility when prompted.
2. Choose on-device speech in **Voice & AI**. The initial model download needs a connection.
3. Try “Before we merge, can you check the Windows build?” in an empty text field. Open **History** to compare what the speech engine heard with the final wording.

**Speech recognition and cleanup are separate choices.** Choose local options for both, or turn cleanup off, to keep dictation on your computer. If you connect an external service, it may receive audio or text and charge for usage. See [source build privacy](docs/PRIVACY.md), [model downloads](docs/MODELS.md) and the [official app privacy policy](https://commabird.com/privacy).

## Make it yours

- Teach CommaBird a name or an abbreviation. Expand a spoken shortcut into a longer snippet.
- Use different writing styles for different apps. Keep code verbatim and clean up punctuation in messages.
- Transcribe an audio file or record a call with permission. Search past dictations and transcripts locally.
- Control what gets saved or shared. Audio retention, folder sync and access by AI clients start off in source builds.

## Try it without a microphone

[Download the offline demo](https://github.com/JavaScriptJohn/commabird/releases/latest/download/CommaBird-demo.zip), extract it and open `CommaBird.html`. Select **Try a sample** and **Finish sample**. See the original self-correction in **History**, or try **Chips & cards**. The demo uses scripted examples and a simulated clipboard. It runs entirely in your browser.

To build the demo yourself, run these commands in the repository root with Node.js 22.12+ and npm.

```sh
npm ci --ignore-scripts --no-audit --no-fund
npm run demo --workspace @commabird/desktop
```

Open `apps/desktop/dist/CommaBird.html`.

## Build the native app

The [build guide](docs/BUILDING.md) covers Rust, CMake and platform dependencies. Once they're installed, run these commands from the repository root.

```sh
npm ci --ignore-scripts --no-audit --no-fund
npm run tauri --workspace @commabird/desktop -- dev
```

The local app is called **CommaBird Source**. It uses its own data folder, credential store and AI client entry. The default shortcut is **Ctrl + Alt + J** (**Control + Option + J** on Mac). Close another dictation app if it already owns that shortcut.

On Mac, turn on **Settings → System → Hide the Dock icon** to keep CommaBird in the menu bar and out of the Dock and ⌘Tab. Click the bird in the menu bar to reopen the window. The setting starts off and stays on that Mac.

This repository contains the standalone desktop app. Official account services, updater, diagnostics upload and signing infrastructure are separate. Source builds update when you pull changes and rebuild. The [source notes](docs/SOURCE.md) explain how these builds relate to the installers.

## Contribute

Have three minutes? Try the [three-field exercise](https://commabird.com/test) with the desktop app. Read the fictional sentences and [share the result labels](https://github.com/JavaScriptJohn/commabird/issues/5). A clean result helps too. If words go to the wrong field or data leaves unexpectedly, stop and [report it privately](SECURITY.md).

On GitHub, the [offline exercise](docs/Field-check.html) opens in the HTML source viewer. Choose **Download raw file**, save the file and open it in your browser. The desktop app performs the dictation. The exercise works offline and submits nothing. To try just the exercise without the app, select **Typed test**.

For other problems, [file a bug report](https://github.com/JavaScriptJohn/commabird/issues/new/choose) with a made-up example. New to the project? Pick a [good first issue](https://github.com/JavaScriptJohn/commabird/labels/good%20first%20issue).

The [contribution guide](CONTRIBUTING.md) shows where to find the Rust engine, the React interface and tests. [MIT license](LICENSE) · [Credits and notices](CREDITS.md)

## Feed the bird

ChatGPT and Claude eat tokens. CommaBird works for seeds and takes tips in small bills.

If CommaBird saved you some typing, [leave John a tip on Ko-fi](https://ko-fi.com/johnsz), click **Star** at the top of this page or [share it with a friend](https://commabird.com/). Tips are optional. Every feature is free.
