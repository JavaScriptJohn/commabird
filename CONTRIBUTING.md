# Contributing to CommaBird

We welcome fixes, clear bug reports, better documentation and small interface improvements for Windows, macOS and Linux. You can help without a compiler or AI key.

## Test a field

1. Open the [three-field check](https://commabird.com/test) or save [Field-check.html](docs/Field-check.html) and open it locally. The page keeps your text in the browser. The desktop app uses your chosen speech and cleanup providers.
2. Dictate the three fictional sentences into a plain input, a text area and an editable paragraph. Choose **Check** before editing. Look for the comma and question mark in **Before we merge, can you check the Windows build?** and the word “not” in **Do not publish this draft.** If text reaches the wrong destination, stop and use [private reporting](SECURITY.md).
3. Review the result labels before copying. Share those labels, the app version and browser in the [community test](https://github.com/JavaScriptJohn/commabird/issues/5). Use [a bug report](https://github.com/JavaScriptJohn/commabird/issues/new/choose) for a reproducible problem. Include the field type and repeat count.

To compare cleanup, try one run with cleanup off and one with Natural cleanup if available. Keep the speech engine and language the same. Use typed mode only to check the exercise itself.

Use fictional examples. Leave out recordings, personal dictation, clipboard contents, logs, API keys, local settings and screenshots with private text. Public issues are visible to everyone.

## Find the code

| Area | Entry point |
| --- | --- |
| Desktop setup, recording chip, history and settings | [React interface](apps/desktop/src) and [artwork notes](apps/desktop/brand/README.md) |
| Defaults and provider choices | [Shared TypeScript settings](packages/core/src) and [Rust config](apps/desktop/src-tauri/src/config.rs) |
| Microphone, speech and insertion | [Dictation](apps/desktop/src-tauri/src/dictation), [recognition pipeline](apps/desktop/src-tauri/src/pipeline.rs) and [destination checks](apps/desktop/src-tauri/src/destination.rs) |
| Punctuation and word preservation | [Text rules](apps/desktop/src-tauri/src/textflow.rs), [natural cleanup](apps/desktop/src-tauri/src/natural.rs) and [engine tests](apps/desktop/engine-tests) |
| Models and downloads | [Inventory](docs/MODELS.md) and [local engines](apps/desktop/src-tauri/src/local.rs) |

## Send a change

Fork the repository, make a branch from `main` and open a pull request against `main`. Keep the change focused. For a larger feature, open an issue to compare approaches first. Explain what changed for someone dictating and which checks you ran. Identify any untested platform. Include the origin and license of new third-party code or assets.

For a bug fix, add a failing example first. Include a nearby case the change should leave alone. A question like “Can we meet on Friday?” and a statement like “I wonder if we can meet on Friday.” need different punctuation. Preserve names, numbers, corrections and negatives. Avoid rules specific to one sentence.

[GitHub Actions](https://github.com/JavaScriptJohn/commabird/actions/workflows/desktop.yml) runs the desktop checks on pull requests. A maintainer reviews changes from forks before enabling a run. No need to own all three operating systems. Describe how someone can reproduce the change with synthetic data. Never put personal material in a commit or a test log.

To reproduce a check yourself, see the [build guide](docs/BUILDING.md) for tools and platform dependencies.

```sh
npm ci --ignore-scripts --no-audit --no-fund
npm run typecheck
npm run build --workspace @commabird/desktop
cargo test --release --locked --manifest-path apps/desktop/engine-tests/Cargo.toml
cargo test --locked --lib --manifest-path apps/desktop/src-tauri/Cargo.toml
```

For interface changes try 760 × 560 and 960 × 680, light and dark appearance, keyboard navigation and reduced motion. The offline demo simulates insertion. A real destination, microphone or clipboard change needs a native check on the affected platform.

Do not commit personal recordings, model weights, build outputs, secrets or local profiles. Treat untrusted pull requests as code that can run during a build. Review them in isolation from personal data and signing credentials.
