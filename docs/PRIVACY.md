# What stays local and what can leave

This describes the standalone build with its default Cargo features. Use fictional material for testing. Local files, app permissions, system clipboards and other software on your computer can affect privacy.

## Before you dictate

- **Browser demo.** The single HTML file renders prepared sample data. Its policy blocks web connections. It simulates the hotkey, microphone selection, model installation and dictation. In the packaged HTML, Copy shows a simulated clipboard. Reloading the file resets the examples. The Vite development server runs the app outside the demo sandbox, where real browser clipboard and storage APIs can be available.
- **Native first run.** The source build creates its own profile and registers a shortcut. Starting setup requests a 1.2 MB voice detector from Hugging Face and opens a microphone level check. A missing detector can be retried after setup. Larger local speech models are selected separately. An Apple engine may need system assets and permissions.
- **Downloads.** Download hosts and their delivery services can see normal request metadata, such as the requesting IP and file URL. Local text cleanup on supported systems uses a separate llama.cpp runtime from GitHub. If a configured local text model exists and the runtime is missing, the app can try to repair it. See [models](MODELS.md).
- **No official services.** Official sign-in, Google Calendar integration, app updates, launch at login and diagnostic uploads are disabled or absent. The [desktop checks](../.github/workflows/desktop.yml) run on GitHub-hosted machines. Changes you submit and their build logs are public. Keep personal recordings, keys and local settings out of contributions.

## During use

| Choice | Behavior |
| --- | --- |
| On-device dictation | Choose Apple speech where available or an offline speech model. Check the separate cleanup setting. The Mac setup can use Apple Intelligence. Windows and Linux setup starts with cleanup off. |
| Provider or custom endpoint | A chosen speech service can receive audio, prompts and spelling hints. Cleanup may send the transcript, style, dictionary or command context. A combined request can do both. A remote endpoint may retain data or charge for use. Review provider settings first. |
| Context and delivery | Screen context, live typing, automatic call offers and sending game chat start off. Focus and destination checks still run during insertion. Enabling context can use nearby text for capitalization and supply names as hints. Command mode can use selected text. Successful paste can temporarily put text on the clipboard. A failed paste may leave it there and in History. |
| History and audio | Dictated text, raw recognition and some application metadata can be kept on disk. Keeping recent dictation audio starts off, including on provider errors. Opt-in keeps up to 20 recent dictation recordings. This switch is distinct from explicit call recording and imported transcripts. Transient audio files and memory buffers can exist while processing. |
| Calls and files | Recording a call can capture microphone and system sound and keep audio, transcripts and notes on this computer. Only use content you have permission to record. The transcription path uses local engines. |
| Keys and sync | Native API keys use the OS credential store under `app.commabird.source`. Folder sync starts off. If selected, it writes `CommaBird Source/sync.json` inside the chosen folder. A cloud drive can transfer your dictionary, snippets, per-app styles and ignored apps. |
| AI clients | MCP access to calls and dictations starts off. Adding the optional `commabird-source` entry can change a client’s configuration. A connected AI client may send the results it reads to its own provider. |
| Diagnostics | The in-app report contains app version, platform and up to 24 predefined session labels. Copy is manual. The raw local logs are different files that can contain details from errors. Never share them as an anonymous report. |

## External links

The Share screen can open the project on GitHub or John's public Ko-fi page in your browser. These are ordinary links. The app includes no payment widget or tracking code and sends no dictation, account or clipboard data with those links. Ko-fi and its payment provider handle any tip outside the app. No feature or update depends on tipping.

## Where to look

The profile ID is `app.commabird.source`. macOS uses `~/Library/Application Support/app.commabird.source`. Windows uses `%APPDATA%\app.commabird.source`. Linux uses `$XDG_CONFIG_HOME/app.commabird.source` and `$XDG_DATA_HOME/app.commabird.source` with the usual `~/.config` and `~/.local/share` fallbacks. Local settings, history, transcripts, models and recordings can be stored there. Look for `commabird-source-dictation.log` and `commabird-source-llm.log` in the OS temporary directory. WebView and operating-system caches can have separate locations.

To retire a test profile, remove its saved provider keys and optional AI client connections in the source build first. Disconnect folder sync and review any copies made by your sync provider separately. Quit CommaBird Source from its tray or menu bar. Only remove data you recognize as belonging to this test. A dedicated disposable OS profile makes cleanup simpler.

## Optional integration for maintainers

The `custom-account` feature defaults off. With it enabled, sign-in stays disabled unless all four build-time settings below are supplied for a separate project. The official project configuration is absent. Empty placeholders are intentional.

```text
COMMABIRD_SOURCE_FIREBASE_API_KEY=
COMMABIRD_SOURCE_FIREBASE_PROJECT=
COMMABIRD_SOURCE_GOOGLE_CLIENT_ID=
COMMABIRD_SOURCE_GOOGLE_CLIENT_SECRET=
```

Anything compiled into a desktop client can be extracted. Never supply server credentials. A configured integration changes these privacy assumptions. Google OAuth and Firebase would participate in sync, and enabling key sync could store provider keys remotely. Check your own cloud access rules, account deletion and token revocation before using the integration. Keep the feature disabled when testing the standalone path.
