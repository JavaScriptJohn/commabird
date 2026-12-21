// Observe only the packaged test app's activation policy and window bounds.
// No accessibility permissions, screenshots or UI scripting are needed.
import AppKit

struct Failure: Error, CustomStringConvertible {
    let description: String
    init(_ message: String) { description = message }
}

func waitFor(_ message: String, process: Process, until ready: () -> Bool) throws {
    let deadline = Date().addingTimeInterval(15)
    repeat {
        guard process.isRunning else { throw Failure("App exited while waiting for \(message)") }
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        if ready() { return }
    } while Date() < deadline
    throw Failure("Timed out waiting for \(message)")
}

// Window titles and contents are private. The pill and call card are smaller
// than the minimum size of the main window.
func hasMainWindow(_ pid: pid_t) -> Bool {
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
    let windows = list as? [[String: Any]] ?? []
    return windows.contains { window in
        guard (window[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == pid,
              let bounds = window[kCGWindowBounds as String] as? [String: NSNumber] else { return false }
        return (bounds["Width"]?.intValue ?? 0) >= 740 && (bounds["Height"]?.intValue ?? 0) >= 540
    }
}

func check(bundle: URL, hideIcon: Bool, background: Bool) throws {
    let files = FileManager.default
    let home = files.temporaryDirectory.appendingPathComponent("dock-\(UUID().uuidString)")
    let profile = home.appendingPathComponent("Library/Application Support/app.commabird.source")
    try files.createDirectory(at: profile, withIntermediateDirectories: true)
    defer { try? files.removeItem(at: home) }

    // A profile saved by a version without the switch should stay regular.
    let prefs: [String: Bool] = hideIcon ? ["hideDockIcon": true] : [:]
    let settings: [String: Any] = ["onboarded": true, "setupVersion": 2, "prefs": prefs]
    try JSONSerialization.data(withJSONObject: settings).write(to: profile.appendingPathComponent("settings.json"))

    let child = Process()
    child.executableURL = bundle.appendingPathComponent("Contents/MacOS/commabird-source")
    child.arguments = background ? ["--hidden"] : []
    var env = ProcessInfo.processInfo.environment
    env["HOME"] = home.path
    env["CFFIXED_USER_HOME"] = home.path
    child.environment = env
    child.standardOutput = FileHandle.nullDevice
    child.standardError = FileHandle.nullDevice
    try child.run()
    defer {
        if child.isRunning { child.terminate() }
        child.waitUntilExit()
    }

    let pid = child.processIdentifier
    let expected: NSApplication.ActivationPolicy = hideIcon ? .accessory : .regular
    func policyMatches() -> Bool {
        guard let running = NSRunningApplication(processIdentifier: pid) else { return false }
        return running.isFinishedLaunching && running.activationPolicy == expected
    }
    try waitFor("activation policy \(expected.rawValue)", process: child, until: policyMatches)
    if background {
        // Give the ordinary window time to appear if the login flag was ignored.
        RunLoop.current.run(until: Date().addingTimeInterval(1))
        guard !hasMainWindow(pid) && policyMatches() else { throw Failure("Background launch showed the app") }
        let reopen = Process()
        reopen.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        reopen.arguments = [bundle.path]
        try reopen.run()
        reopen.waitUntilExit()
        guard reopen.terminationStatus == 0 else { throw Failure("Launch Services failed to reopen the app") }
    }
    try waitFor("the original process to show its main window", process: child) {
        hasMainWindow(pid) && policyMatches()
    }
    RunLoop.current.run(until: Date().addingTimeInterval(0.5))
    guard hasMainWindow(pid) && policyMatches() else { throw Failure("Dock or window changed after launch") }
    print("Mac passed: hide icon=\(hideIcon), background and reopen=\(background)")
}

let environment = ProcessInfo.processInfo.environment
guard environment["GITHUB_ACTIONS"] == "true", environment["COMMABIRD_RUNNER"] == "github-hosted",
      CommandLine.arguments.count == 2 else { throw Failure("This test opens windows on a disposable GitHub Mac only") }
let bundle = URL(fileURLWithPath: CommandLine.arguments[1]).standardizedFileURL
guard Bundle(url: bundle)?.bundleIdentifier == "app.commabird.source" else { throw Failure("Expected the source app") }
try check(bundle: bundle, hideIcon: false, background: false)
try check(bundle: bundle, hideIcon: true, background: false)
try check(bundle: bundle, hideIcon: true, background: true)
