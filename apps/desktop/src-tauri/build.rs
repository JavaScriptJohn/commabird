use std::process::Command;

fn main() {
    link_cxx_runtime();
    build_apple_ai();
    tauri_build::build()
}

fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

/// The speech engine (transcribe.cpp) is C++. Make the runtime pieces it
/// needs link into the app.
fn link_cxx_runtime() {
    let target = std::env::var("TARGET").unwrap_or_default();
    if target == "x86_64-pc-windows-gnu" {
        // The static libstdc++ (no libstdc++-6.dll to ship), placed after the
        // engine's archives on the link line, then what it needs in turn.
        for arg in ["-l:libstdc++.a", "-l:libwinpthread.a", "-lmingwex", "-lmsvcrt", "-lkernel32"] {
            println!("cargo:rustc-link-arg={arg}");
        }
    }
    if target.contains("apple-darwin") {
        // ggml's Metal code uses @available, which needs clang's runtime.
        if let Some(res) = output("xcrun", &["clang", "-print-resource-dir"]) {
            let lib = format!("{res}/lib/darwin/libclang_rt.osx.a");
            if std::path::Path::new(&lib).exists() {
                println!("cargo:rustc-link-arg={lib}");
            }
        }
    }
}

/// Compiles swift/AppleAI.swift (Apple Intelligence's on-device model) into a
/// static library. FoundationModels is weak-linked so the app still opens on
/// macOS versions without it.
fn build_apple_ai() {
    println!("cargo:rerun-if-changed=swift/AppleAI.swift");
    println!("cargo:rerun-if-changed=swift/Pasteboard.swift");
    println!("cargo:rerun-if-changed=swift/SystemAudio.swift");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("apple-darwin") {
        return;
    }
    let arch = if target.starts_with("aarch64") { "arm64" } else { "x86_64" };
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let lib = out.join("libcommabird_apple_ai.a");
    let status = Command::new("xcrun")
        .args(["swiftc", "-parse-as-library", "-emit-library", "-static", "-O", "-swift-version", "5"])
        .args(["-target", &format!("{arch}-apple-macos12.0")])
        .args(["-module-name", "CommaBirdAppleAI", "-o"])
        .arg(&lib)
        .args(["swift/AppleAI.swift", "swift/Pasteboard.swift", "swift/SystemAudio.swift"])
        .status()
        .expect("xcrun swiftc failed to start");
    assert!(status.success(), "compiling the Swift sources failed");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=commabird_apple_ai");
    // The Swift runtime ships with macOS 12+; the toolchain folder has the
    // compatibility shims the static library may ask for.
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    if let Some(dev) = output("xcode-select", &["-p"]) {
        for sub in ["Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx", "usr/lib/swift/macosx"] {
            let dir = std::path::Path::new(&dev).join(sub);
            if dir.is_dir() {
                println!("cargo:rustc-link-search=native={}", dir.display());
            }
        }
    }
    if let Some(sdk) = output("xcrun", &["--sdk", "macosx", "--show-sdk-path"]) {
        println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    }
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-link-arg=-Wl,-weak_framework,FoundationModels");
}
