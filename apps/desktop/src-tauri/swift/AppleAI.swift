// Apple Intelligence's on-device model (FoundationModels, macOS 26+), exposed
// to Rust as plain C functions. Built into a static library by build.rs and
// weak-linked, so CommaBird still opens on older macOS and simply reports the model
// as unsupported there.

import Foundation
#if canImport(FoundationModels)
import FoundationModels
#endif

/// 0 ready, 1 needs a newer macOS, 2 this Mac can't run it, 3 Apple
/// Intelligence is off, 4 the model is still downloading, 5 other.
@_cdecl("commabird_fm_status")
public func commabird_fm_status() -> Int32 {
    #if canImport(FoundationModels)
    if #available(macOS 26.0, *) {
        switch SystemLanguageModel.default.availability {
        case .available:
            return 0
        case .unavailable(let reason):
            switch reason {
            case .deviceNotEligible: return 2
            case .appleIntelligenceNotEnabled: return 3
            case .modelNotReady: return 4
            @unknown default: return 5
            }
        }
    }
    #endif
    return 1
}

#if canImport(FoundationModels)
@available(macOS 26.0, *)
private func model() -> SystemLanguageModel {
    // Cleanup rewrites the user's own words, so use the guardrails Apple
    // offers for transforming text rather than the stricter defaults.
    SystemLanguageModel(useCase: .general, guardrails: .permissiveContentTransformations)
}

/// Kept alive so the model stays loaded between dictations.
nonisolated(unsafe) private var warm: AnyObject?
#endif

/// Loads the model ahead of the first request, while the user is talking.
@_cdecl("commabird_fm_prewarm")
public func commabird_fm_prewarm() {
    #if canImport(FoundationModels)
    if #available(macOS 26.0, *) {
        guard case .available = SystemLanguageModel.default.availability else { return }
        let session = LanguageModelSession(model: model())
        session.prewarm()
        warm = session
    }
    #endif
}

private final class Box: @unchecked Sendable {
    var text = ""
    var ok = false
}

#if canImport(FoundationModels)
@available(macOS 26.0, *)
private func describe(_ error: Error) -> String {
    if let e = error as? LanguageModelSession.GenerationError {
        switch e {
        case .exceededContextWindowSize: return "The text is too long for Apple Intelligence."
        case .guardrailViolation: return "Apple Intelligence declined this text."
        case .refusal: return "Apple Intelligence declined this text."
        case .unsupportedLanguageOrLocale: return "Apple Intelligence doesn't support this language yet."
        case .assetsUnavailable: return "Apple Intelligence is still getting ready. Try again in a minute."
        case .rateLimited: return "Apple Intelligence is busy. Try again in a moment."
        case .concurrentRequests: return "Apple Intelligence is busy. Try again in a moment."
        default: return "Apple Intelligence: \(e.localizedDescription)"
        }
    }
    return "Apple Intelligence: \(error.localizedDescription)"
}
#endif

/// One instructions + prompt turn. Blocks the calling thread until the answer
/// is in. Returns a malloc'd string (the answer, or an error message when `ok`
/// is set to 0) that the caller frees with `commabird_fm_free`.
@_cdecl("commabird_fm_respond")
public func commabird_fm_respond(
    _ instructions: UnsafePointer<CChar>,
    _ prompt: UnsafePointer<CChar>,
    _ temperature: Double,
    _ ok: UnsafeMutablePointer<Int32>
) -> UnsafeMutablePointer<CChar>? {
    let system = String(cString: instructions)
    let user = String(cString: prompt)
    let box = Box()
    box.text = "Apple Intelligence needs macOS 26 or later."
    #if canImport(FoundationModels)
    if #available(macOS 26.0, *) {
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            do {
                let session = LanguageModelSession(model: model(), instructions: system)
                let answer = try await session.respond(to: user, options: GenerationOptions(temperature: temperature))
                box.text = answer.content
                box.ok = true
            } catch {
                box.text = describe(error)
            }
            done.signal()
        }
        done.wait()
    }
    #endif
    ok.pointee = box.ok ? 1 : 0
    return strdup(box.text)
}

@_cdecl("commabird_fm_free")
public func commabird_fm_free(_ s: UnsafeMutablePointer<CChar>?) {
    free(s)
}

// ---- speech to text (SpeechAnalyzer, macOS 26+) ------------------------------

#if canImport(Speech)
import Speech
import AVFoundation
#endif

private func localeFor(_ code: UnsafePointer<CChar>) -> Locale {
    let c = String(cString: code)
    return (c.isEmpty || c == "auto") ? Locale.current : Locale(identifier: c)
}

#if canImport(Speech)
@available(macOS 26.0, *)
private func transcriber(_ locale: Locale) async -> SpeechTranscriber? {
    guard let supported = await SpeechTranscriber.supportedLocale(equivalentTo: locale) else { return nil }
    return SpeechTranscriber(locale: supported, transcriptionOptions: [], reportingOptions: [], attributeOptions: [])
}

/// Makes sure macOS has the speech model for this language, downloading it if needed.
@available(macOS 26.0, *)
private func ensureAssets(_ t: SpeechTranscriber) async throws {
    if let request = try await AssetInventory.assetInstallationRequest(supporting: [t]) {
        try await request.downloadAndInstall()
    }
}
#endif

/// 0 ready, 1 needs a newer macOS, 2 language not supported, 3 the language's
/// model isn't downloaded yet (it downloads on first use).
@_cdecl("commabird_sa_status")
public func commabird_sa_status(_ language: UnsafePointer<CChar>) -> Int32 {
    let locale = localeFor(language)
    let box = Box()
    var code: Int32 = 1
    #if canImport(Speech)
    if #available(macOS 26.0, *) {
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            if let t = await transcriber(locale) {
                let installed = await SpeechTranscriber.installedLocales
                let id = t.selectedLocales.first?.identifier(.bcp47) ?? ""
                box.text = installed.contains { $0.identifier(.bcp47) == id } ? "0" : "3"
            } else {
                box.text = "2"
            }
            done.signal()
        }
        done.wait()
        code = Int32(box.text) ?? 2
    }
    #endif
    return code
}

/// Downloads the language's speech model if macOS doesn't have it yet.
/// Returns 1 when ready, 0 on failure.
@_cdecl("commabird_sa_prepare")
public func commabird_sa_prepare(_ language: UnsafePointer<CChar>) -> Int32 {
    let locale = localeFor(language)
    let box = Box()
    #if canImport(Speech)
    if #available(macOS 26.0, *) {
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            if let t = await transcriber(locale) {
                do {
                    try await ensureAssets(t)
                    box.ok = true
                } catch {}
            }
            done.signal()
        }
        done.wait()
    }
    #endif
    return box.ok ? 1 : 0
}

/// Transcribes an audio file. Returns a malloc'd string (the transcript, or an
/// error message when `ok` is set to 0) for `commabird_fm_free`.
@_cdecl("commabird_sa_transcribe")
public func commabird_sa_transcribe(
    _ path: UnsafePointer<CChar>,
    _ language: UnsafePointer<CChar>,
    _ ok: UnsafeMutablePointer<Int32>
) -> UnsafeMutablePointer<CChar>? {
    let url = URL(fileURLWithPath: String(cString: path))
    let locale = localeFor(language)
    let box = Box()
    box.text = "Apple's speech engine needs macOS 26 or later."
    #if canImport(Speech)
    if #available(macOS 26.0, *) {
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            do {
                guard let t = await transcriber(locale) else {
                    box.text = "Apple's speech engine doesn't support this language. Pick another in Voice & AI."
                    done.signal()
                    return
                }
                try await ensureAssets(t)
                let analyzer = SpeechAnalyzer(modules: [t])
                let collect = Task {
                    var text = ""
                    for try await r in t.results where r.isFinal {
                        text += String(r.text.characters)
                    }
                    return text
                }
                let file = try AVAudioFile(forReading: url)
                if let last = try await analyzer.analyzeSequence(from: file) {
                    try await analyzer.finalizeAndFinish(through: last)
                } else {
                    await analyzer.cancelAndFinishNow()
                }
                box.text = try await collect.value.trimmingCharacters(in: .whitespacesAndNewlines)
                box.ok = true
            } catch {
                box.text = "Apple's speech engine: \(error.localizedDescription)"
            }
            done.signal()
        }
        done.wait()
    }
    #endif
    ok.pointee = box.ok ? 1 : 0
    return strdup(box.text)
}
