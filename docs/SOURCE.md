# Desktop source and releases

The [download page](https://commabird.com/#download) offers packaged builds for everyday use. The source here builds a native desktop app from Rust and React, plus a separate browser demo with scripted examples.

The `v0.21.1-source` tag is the first standalone edition, based on desktop 0.21.1. It includes the open-source Share screen. The source and installer builds use different defaults and integrations. This tag is not a byte-for-byte reproduction of the signed installers.

| Area | Build from this repository | Packaged desktop download |
| --- | --- | --- |
| Name and data | CommaBird Source, profile `app.commabird.source` | CommaBird, existing desktop profile |
| Dictation | Local speech, optional providers and configurable cleanup | Same core capabilities |
| Shortcut | Ctrl + Alt + J, Control + Option + J on Mac. Leaves the system microphone key alone. | Platform defaults and saved user choice |
| Storage | Separate credentials, settings, recordings and history | Preserves existing profiles on upgrade |
| Sync | Optional folder sync in `CommaBird Source/sync.json` | Folder sync and optional sign-in |
| AI client access | Off by default, independent `commabird-source` entry | Separate installed client entry |
| Diagnostics | Review and copy locally | Can also submit a reviewed report |
| Distribution | Rebuild to update. Local Mac builds use an ad hoc signature. | Official updater, login integration and platform installers |

Source builds start with screen context, live insertion, automatic call offers, recording retention and sharing disabled. You can turn features on individually. Review [data and network behavior](PRIVACY.md) before doing so.

## Desktop source 0.21.2

The [0.21.2 source release](https://github.com/JavaScriptJohn/commabird/releases/tag/v0.21.2-source) includes the Mac menu bar option, handling for short replies and microphone taps, stricter Windows field checks and an updated Windows ZIP reader. The [download page](https://commabird.com/#download) lists the current installer version.

On Mac, if an Electron app only exposes its focused field after dictation starts, an ordinary insert can now finish in that same window. If the field was known at the start it still has to match. Erasing existing text still requires a known field. See the [focus checks and regression test](../apps/desktop/src-tauri/src/axmac.rs).

### Since the tag

On Windows, a very short first dictation could finish before the editor responded. The [change on main](https://github.com/JavaScriptJohn/commabird/pull/12) gives the original lookup time to finish within its three-second limit. A late answer must identify an editor. CommaBird still checks the field before pasting. Include the short commit ID from `git rev-parse --short HEAD` in a source-build report so we can distinguish it from the tagged version.

## Try the preview

The [offline preview](https://github.com/JavaScriptJohn/commabird/releases/latest/download/CommaBird-demo.zip) uses fictional examples. Choose **Try a sample**, then **Finish sample** and compare the wording in History. The [tour workflow](../.github/workflows/offline-demo.yml) captures this screen with networking disabled. It produces a 30-second video, WebVTT captions, a poster and a verified ZIP for review. It has no publisher credentials.

[Watch the captioned tour or read its transcript](https://commabird.com/#demo). To test real insertion, use a desktop build and the [three-field check](https://commabird.com/test). The [offline copy](Field-check.html) works without a connection. The check can copy a summary of fixed labels for the [community test](https://github.com/JavaScriptJohn/commabird/issues/5). If the paste lands in the wrong place, stop and [report privately](../SECURITY.md).

## Make a local build

Use the [build guide](BUILDING.md) for individual platform instructions. Dev builds do not need publishing keys or access to a hosted account project. The checkout intentionally excludes production service configuration, deployment workflows and signing credentials.

To get newer code, keep work on a feature branch and update a clean `main` checkout with `git pull --ff-only`. Reinstall dependencies if lockfiles changed and repeat the build. Your local app may contain changes ahead of the official download.

## What the checks cover

The [portable tests](../apps/desktop/engine-tests) exercise audio cutting, cleanup, silence and simulated calls without personal recordings. The [Desktop workflow](../.github/workflows/desktop.yml) builds and tests native packages on GitHub. The Linux clipboard exercise uses a disposable X display. Windows uses an interactive desktop for native, Chrome and Electron field checks.

The [offline replay tools](../apps/desktop/src-tauri/build-support) use generated samples in CI. The speech replay checks silence, noise, short replies and longer speech through both the raw and microphone paths. The field replay compares words, exact text, punctuation placement, the final mark and negation. It measures offline English recognition with cleanup disabled. Real microphones, accents, background noise and cleanup models can change results.

Open a completed [Desktop run](https://github.com/JavaScriptJohn/commabird/actions/workflows/desktop.yml) for the English speech summary. It covers six fictional sentences in two generated voices. A green check can still include a punctuation or capitalization difference. The [minimum scores](../apps/desktop/src-tauri/build-support/field-replay.py) require every word, final mark and expected “not” to survive.
