# Credits

[John Szafraniec](https://github.com/JavaScriptJohn) created CommaBird. Thanks to [nyeo34](https://github.com/nyeo34) for work on speaker audio, optional muting, draggable controls over full-screen Mac apps and the option to hide the Mac Dock icon. Development also included assistance from Claude and Codex. The desktop code is available under the [MIT license](LICENSE).

## Interface

The [bird artwork and tray icon](apps/desktop/brand/README.md) use a golden chick with a comma in its wing. The original chick was created with OpenAI ImageGen. The tray silhouette was drawn separately. The screenshots show the offline demo with fictional data.

The browser demo uses React, Tauri’s JavaScript libraries, Inter and Instrument Serif. The [UI notices](docs/UI-NOTICES.txt) include their license information and ship inside the demo. Check these notices when changing dependencies.

## Native components and downloads

The desktop app uses Tauri, CPAL, transcribe.cpp, Sonora, llama.cpp on supported configurations, system frameworks and other components. See the [desktop lockfile](apps/desktop/src-tauri/Cargo.lock), [engine test lockfile](apps/desktop/engine-tests/Cargo.lock) and [npm lockfile](package-lock.json). Check the individual licenses when packaging dependencies. The UI notices cover the browser demo only.

The [model inventory](docs/MODELS.md) lists optional downloads. Models and runtimes have separate upstream terms. The speech checks use synthetic input. An optional test supports [MS-SNSD](https://github.com/microsoft/MS-SNSD) through a pinned [manifest](apps/desktop/src-tauri/build-support/replay/ms-snsd.json). The repository includes no model weights or dataset recordings.
