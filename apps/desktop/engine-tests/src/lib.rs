//! The parts of the desktop app that decide what ends up on screen, compiled
//! on their own so they can be tested anywhere (`cargo test` here). The files
//! are the app's own sources, not copies.

#[path = "../../src-tauri/src/dsp.rs"]
pub mod dsp;

#[path = "../../src-tauri/src/textflow.rs"]
pub mod textflow;

#[path = "../../src-tauri/src/natural.rs"]
pub mod natural;

#[path = "../../src-tauri/src/hearing.rs"]
pub mod hearing;

#[path = "../../src-tauri/src/context.rs"]
pub mod context;

#[cfg(target_os = "macos")]
#[path = "../../src-tauri/src/axmac.rs"]
pub mod axmac;

#[path = "../../src-tauri/src/keylogic.rs"]
pub mod keylogic;

#[path = "../../src-tauri/src/dictaudio.rs"]
pub mod dictaudio;

#[path = "../../src-tauri/src/config.rs"]
pub mod config;

#[path = "../../src-tauri/src/sync.rs"]
pub mod sync;

#[path = "../../src-tauri/src/ratelimit.rs"]
pub mod ratelimit;

#[path = "../../src-tauri/src/callaudio.rs"]
pub mod callaudio;

#[path = "../../src-tauri/src/calllines.rs"]
pub mod calllines;

#[path = "../../src-tauri/src/calllive.rs"]
pub mod calllive;

#[path = "../../src-tauri/src/callturn.rs"]
pub mod callturn;

#[path = "../../src-tauri/src/echo.rs"]
pub mod echo;

// (Elsewhere it needs the app's Swift library or its process list.)
#[cfg(target_os = "linux")]
#[path = "../../src-tauri/src/calldetect.rs"]
pub mod calldetect;

#[path = "../../src-tauri/src/callask.rs"]
pub mod callask;

#[path = "../../src-tauri/src/calevent.rs"]
pub mod calevent;

#[path = "../../src-tauri/src/history.rs"]
pub mod history;

#[path = "../../src-tauri/src/mcp.rs"]
pub mod mcp;

#[path = "../../src-tauri/src/learn.rs"]
pub mod learn;
