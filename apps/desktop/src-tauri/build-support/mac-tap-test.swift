// Checks the Mac system-audio tap on its own, without building CommaBird:
//   xcrun swiftc -parse-as-library -O -o /tmp/taptest swift/SystemAudio.swift build-support/mac-tap-test.swift
//   /tmp/taptest
// It starts the tap, has the Mac say a sentence, and prints how loud the tap
// heard it. Silence while `say` talks means the permission was refused.

import Foundation

@main
struct TapTest {
    static func main() {
        print("available:", commabird_tap_available(), "permission:", commabird_tap_permission())
        let r = commabird_tap_start()
        print("start:", r, "rate:", commabird_tap_rate())
        guard r == 0 else { exit(1) }
        let say = Process()
        say.executableURL = URL(fileURLWithPath: "/usr/bin/say")
        say.arguments = ["Testing the CommaBird call recorder, one two three."]
        var got: [Float] = []
        var buf = [Float](repeating: 0, count: 48_000)
        // One quiet second, then speech, then a quiet second.
        for i in 0..<60 {
            if i == 10 { try? say.run() }
            Thread.sleep(forTimeInterval: 0.1)
            let n = buf.withUnsafeMutableBufferPointer { commabird_tap_read($0.baseAddress!, $0.count) }
            got.append(contentsOf: buf[0..<n])
        }
        commabird_tap_stop()
        let rate = Int(commabird_tap_rate())
        func rms(_ s: ArraySlice<Float>) -> Float { s.isEmpty ? 0 : (s.reduce(0) { $0 + $1 * $1 } / Float(s.count)).squareRoot() }
        print("samples:", got.count, "(\(String(format: "%.1f", Double(got.count) / Double(rate))) s)")
        let quiet = rms(got.prefix(rate / 2))
        let loud = got.count > rate * 2 ? rms(got[rate * 1 + rate / 2 ..< min(got.count, rate * 4)]) : 0
        print(String(format: "rms quiet %.5f, while speaking %.5f", quiet, loud))
        print(loud > 0.003 ? "OK: the tap hears the Mac" : "SILENT: check System Audio Recording permission")
    }
}
