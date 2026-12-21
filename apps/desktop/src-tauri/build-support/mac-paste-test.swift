// No app window, simulated keystrokes or access to the general pasteboard.
import AppKit

@main
struct PasteTest {
    static func main() {
        let first = NSPasteboard.withUniqueName()
        let second = NSPasteboard.withUniqueName()
        defer {
            first.releaseGlobally()
            second.releaseGlobally()
        }
        let clipboard = CommaBirdClipboard()
        let old = CommaBirdPromise("earlier piece")
        let next = "second piece 👩🏽‍💻 e\u{301}"
        precondition(clipboard.publish(old, on: first) == first.changeCount)
        let change = clipboard.publish(CommaBirdPromise(next), on: second)
        precondition(change >= 0 && change == second.changeCount)
        precondition(clipboard.reads() == 0)

        // Delay the first request until the next piece has been published.
        withExtendedLifetime(old) {
            precondition(first.string(forType: .string) == "earlier piece")
            precondition(old.count() > 0)
            precondition(clipboard.reads() == 0)
        }
        precondition(second.string(forType: .string) == next)
        precondition(clipboard.reads() > 0)
        precondition(second.changeCount == change)
        second.clearContents()
        precondition(second.changeCount != change)
        print("Private pasteboards kept both Unicode text and reads with the right piece.")
    }
}
