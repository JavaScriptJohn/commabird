// Puts a dictation on the Mac clipboard as a promise: macOS asks CommaBird for
// the text only when an app actually reads it, and that request tells CommaBird
// the paste happened, so the user's own clipboard can go back right after
// instead of after a guessed delay. Built into the same static library as
// AppleAI.swift (see build.rs) and called from Rust (cliptx.rs).

import AppKit

// Keep each promise bound to its own immutable string. A late read of
// an earlier item must never return the next piece or count as its read.
final class CommaBirdPromise: NSObject, NSPasteboardItemDataProvider {
    private let lock = NSLock()
    private let text: String
    private var reads = 0

    init(_ text: String) {
        self.text = text
    }

    func count() -> Int {
        lock.lock()
        defer { lock.unlock() }
        return reads
    }

    func pasteboard(_ pasteboard: NSPasteboard?, item: NSPasteboardItem, provideDataForType type: NSPasteboard.PasteboardType) {
        guard item.setString(text, forType: type) else { return }
        lock.lock()
        reads += 1
        lock.unlock()
    }

    func pasteboardFinishedWithDataProvider(_ pasteboard: NSPasteboard) {}
}

final class CommaBirdClipboard {
    private let lock = NSLock()
    private var current: CommaBirdPromise?

    func publish(_ promise: CommaBirdPromise, on pb: NSPasteboard) -> Int {
        let item = NSPasteboardItem()
        guard item.setDataProvider(promise, forTypes: [.string]) else { return -1 }
        // Clipboard managers skip these (nspasteboard.org), so they don't read
        // the promise early or keep dictations in their history.
        item.setString("", forType: NSPasteboard.PasteboardType("org.nspasteboard.TransientType"))
        item.setString("", forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
        pb.clearContents()
        guard pb.writeObjects([item]) else { return -1 }
        lock.lock()
        current = promise
        lock.unlock()
        return pb.changeCount
    }

    func reads() -> Int {
        lock.lock()
        defer { lock.unlock() }
        return current?.count() ?? 0
    }
}

private let clipboard = CommaBirdClipboard()

/// Returns the pasteboard change count after publishing, or -1 on failure.
@_cdecl("commabird_pb_publish")
public func commabird_pb_publish(_ text: UnsafePointer<CChar>) -> Int {
    clipboard.publish(CommaBirdPromise(String(cString: text)), on: .general)
}

@_cdecl("commabird_pb_reads")
public func commabird_pb_reads() -> Int {
    clipboard.reads()
}

@_cdecl("commabird_pb_change_count")
public func commabird_pb_change_count() -> Int {
    return NSPasteboard.general.changeCount
}
