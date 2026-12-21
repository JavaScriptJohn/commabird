// The Mac's own sound, for call recording: what plays through the speakers or
// headphones, which on a call is the other side's voice. A Core Audio process
// tap (macOS 14.2+) mixes every app's output except CommaBird's own to mono; a
// private aggregate device built on the default output runs it, and an IO
// block copies each buffer into a queue that Rust drains (sysaudio.rs).
//
// The first tap asks for "System Audio Recording" permission, using
// NSAudioCaptureUsageDescription from Info.plist. If the user says no, macOS
// still runs the tap but hands it silence, so commabird_tap_permission() reads the
// answer to say so instead of recording a silent track.
//
// Built into the same static library as AppleAI.swift (see build.rs).

import AudioToolbox
import CoreAudio
import Foundation

/// Samples waiting for Rust, at the tap's own rate. Written on the IO queue,
/// read on CommaBird's recorder thread.
private final class Pending {
    private let lock = NSLock()
    private var buf: [Float] = []
    /// About a minute at 48 kHz; older audio is dropped if Rust stops reading.
    private let cap = 48_000 * 60

    func add(_ p: UnsafePointer<Float>, frames: Int, channels: Int, stride: Int) {
        lock.lock()
        defer { lock.unlock() }
        if channels <= 1 {
            if stride == 1 {
                buf.append(contentsOf: UnsafeBufferPointer(start: p, count: frames))
            } else {
                for i in 0..<frames { buf.append(p[i * stride]) }
            }
        } else {
            let k = Float(channels)
            for i in 0..<frames {
                var acc: Float = 0
                for c in 0..<channels { acc += p[i * stride + c] }
                buf.append(acc / k)
            }
        }
        if buf.count > cap { buf.removeFirst(buf.count - cap) }
    }

    func take(into out: UnsafeMutablePointer<Float>, max: Int) -> Int {
        lock.lock()
        defer { lock.unlock() }
        let n = min(max, buf.count)
        if n == 0 { return 0 }
        buf.withUnsafeBufferPointer { src in
            out.update(from: src.baseAddress!, count: n)
        }
        buf.removeFirst(n)
        return n
    }

    func clear() {
        lock.lock()
        buf.removeAll()
        lock.unlock()
    }
}

private let pending = Pending()

private func address(_ selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
}

private func defaultOutput() -> AudioObjectID {
    var addr = address(kAudioHardwarePropertyDefaultOutputDevice)
    var id = AudioObjectID(kAudioObjectUnknown)
    var size = UInt32(MemoryLayout<AudioObjectID>.size)
    let err = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &id)
    return err == noErr ? id : AudioObjectID(kAudioObjectUnknown)
}

private func deviceUID(_ id: AudioObjectID) -> String? {
    var addr = address(kAudioDevicePropertyDeviceUID)
    var uid: Unmanaged<CFString>?
    var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    let err = AudioObjectGetPropertyData(id, &addr, 0, nil, &size, &uid)
    guard err == noErr, let u = uid else { return nil }
    return u.takeRetainedValue() as String
}

/// CommaBird's own audio object, so its sounds stay off the recording.
private func ownProcessObject() -> AudioObjectID? {
    var addr = address(kAudioHardwarePropertyTranslatePIDToProcessObject)
    var pid = getpid()
    var obj = AudioObjectID(kAudioObjectUnknown)
    var size = UInt32(MemoryLayout<AudioObjectID>.size)
    let err = AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject), &addr, UInt32(MemoryLayout<pid_t>.size), &pid, &size, &obj)
    return err == noErr && obj != kAudioObjectUnknown ? obj : nil
}

@available(macOS 14.2, *)
private final class Tap {
    var tap = AudioObjectID(kAudioObjectUnknown)
    var device = AudioObjectID(kAudioObjectUnknown)
    var proc: AudioDeviceIOProcID?
    var output = AudioObjectID(kAudioObjectUnknown)
    var rate: Double = 48_000
    let queue = DispatchQueue(label: "commabird.system-audio", qos: .userInitiated)

    /// 0 when running, otherwise a Core Audio status or one of ours:
    /// -1 no output device, -2 the tap's format isn't float.
    func start() -> Int32 {
        output = defaultOutput()
        guard output != kAudioObjectUnknown, let outputUID = deviceUID(output) else { return -1 }

        let exclude: [AudioObjectID] = ownProcessObject().map { [$0] } ?? []
        let desc = CATapDescription(monoGlobalTapButExcludeProcesses: exclude)
        desc.name = "CommaBird call recording"
        desc.uuid = UUID()
        desc.isPrivate = true
        desc.muteBehavior = .unmuted
        var err = AudioHardwareCreateProcessTap(desc, &tap)
        guard err == noErr else { return err }

        var addr = address(kAudioTapPropertyFormat)
        var asbd = AudioStreamBasicDescription()
        var size = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        err = AudioObjectGetPropertyData(tap, &addr, 0, nil, &size, &asbd)
        guard err == noErr else { stop(); return err }
        guard asbd.mFormatFlags & kAudioFormatFlagIsFloat != 0, asbd.mBitsPerChannel == 32 else { stop(); return -2 }
        rate = asbd.mSampleRate
        let interleaved = asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved == 0

        let agg: [String: Any] = [
            kAudioAggregateDeviceNameKey: "CommaBird call recording",
            kAudioAggregateDeviceUIDKey: UUID().uuidString,
            kAudioAggregateDeviceMainSubDeviceKey: outputUID,
            kAudioAggregateDeviceIsPrivateKey: true,
            kAudioAggregateDeviceIsStackedKey: false,
            kAudioAggregateDeviceTapAutoStartKey: true,
            kAudioAggregateDeviceSubDeviceListKey: [[kAudioSubDeviceUIDKey: outputUID]],
            kAudioAggregateDeviceTapListKey: [[kAudioSubTapDriftCompensationKey: true, kAudioSubTapUIDKey: desc.uuid.uuidString]],
        ]
        err = AudioHardwareCreateAggregateDevice(agg as CFDictionary, &device)
        guard err == noErr else { stop(); return err }

        pending.clear()
        err = AudioDeviceCreateIOProcIDWithBlock(&proc, device, queue) { _, input, _, _, _ in
            let list = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: input))
            // Non-interleaved stereo arrives as one buffer per channel; a mono
            // tap is a single buffer either way. Mix whatever came to mono.
            if !interleaved && list.count > 1 {
                let frames = Int(list[0].mDataByteSize) / MemoryLayout<Float>.size
                var mixed = [Float](repeating: 0, count: frames)
                for b in list {
                    guard let d = b.mData else { continue }
                    let p = d.assumingMemoryBound(to: Float.self)
                    for i in 0..<min(frames, Int(b.mDataByteSize) / MemoryLayout<Float>.size) { mixed[i] += p[i] }
                }
                let k = Float(list.count)
                for i in 0..<frames { mixed[i] /= k }
                mixed.withUnsafeBufferPointer { pending.add($0.baseAddress!, frames: frames, channels: 1, stride: 1) }
                return
            }
            for b in list {
                guard let d = b.mData else { continue }
                let ch = max(1, Int(b.mNumberChannels))
                let frames = Int(b.mDataByteSize) / MemoryLayout<Float>.size / ch
                pending.add(d.assumingMemoryBound(to: Float.self), frames: frames, channels: ch, stride: ch)
            }
        }
        guard err == noErr, proc != nil else { stop(); return err == noErr ? -3 : err }
        err = AudioDeviceStart(device, proc)
        guard err == noErr else { stop(); return err }
        return 0
    }

    func stop() {
        if device != kAudioObjectUnknown {
            if let p = proc {
                AudioDeviceStop(device, p)
                AudioDeviceDestroyIOProcID(device, p)
            }
            AudioHardwareDestroyAggregateDevice(device)
        }
        if tap != kAudioObjectUnknown {
            AudioHardwareDestroyProcessTap(tap)
        }
        proc = nil
        device = AudioObjectID(kAudioObjectUnknown)
        tap = AudioObjectID(kAudioObjectUnknown)
    }
}

/// One recording at a time; only CommaBird's recorder thread calls in.
private var current: AnyObject?

/// Whether this macOS has process taps (14.2+).
@_cdecl("commabird_tap_available")
public func commabird_tap_available() -> Bool {
    if #available(macOS 14.2, *) { return true }
    return false
}

/// The user's answer to "System Audio Recording": 0 allowed, 1 refused,
/// 2 not asked yet or unknown.
@_cdecl("commabird_tap_permission")
public func commabird_tap_permission() -> Int32 {
    // TCC's preflight is private but stable; Apple's own docs offer no public
    // way to read this answer. Missing → unknown, and recording goes ahead.
    typealias Preflight = @convention(c) (CFString, CFDictionary?) -> Int32
    guard let h = dlopen("/System/Library/PrivateFrameworks/TCC.framework/Versions/A/TCC", RTLD_NOW),
          let sym = dlsym(h, "TCCAccessPreflight")
    else { return 2 }
    let f = unsafeBitCast(sym, to: Preflight.self)
    switch f("kTCCServiceAudioCapture" as CFString, nil) {
    case 0: return 0
    case 1: return 1
    default: return 2
    }
}

/// Starts the tap. 0 when running, otherwise an error code to report.
@_cdecl("commabird_tap_start")
public func commabird_tap_start() -> Int32 {
    guard #available(macOS 14.2, *) else { return -10 }
    (current as? Tap)?.stop()
    let t = Tap()
    let r = t.start()
    current = r == 0 ? t : nil
    return r
}

/// The tap's sample rate.
@_cdecl("commabird_tap_rate")
public func commabird_tap_rate() -> Double {
    if #available(macOS 14.2, *), let t = current as? Tap { return t.rate }
    return 48_000
}

/// Moves up to `max` waiting mono samples into `out`; returns how many.
@_cdecl("commabird_tap_read")
public func commabird_tap_read(_ out: UnsafeMutablePointer<Float>, _ max: Int) -> Int {
    pending.take(into: out, max: max)
}

/// Whether the default output moved (headphones plugged in, AirPods
/// connected) since the tap started, so it should start again on the new one.
@_cdecl("commabird_tap_output_changed")
public func commabird_tap_output_changed() -> Bool {
    if #available(macOS 14.2, *), let t = current as? Tap { return defaultOutput() != t.output }
    return false
}

@_cdecl("commabird_tap_stop")
public func commabird_tap_stop() {
    if #available(macOS 14.2, *) { (current as? Tap)?.stop() }
    current = nil
    pending.clear()
}

// MARK: - Which apps are using a microphone

/// The bundle ids of the apps recording from a microphone right now, one per
/// line, written into `out` (at most `max` bytes). Returns the byte count,
/// or -1 where macOS can't say (before 14).
@_cdecl("commabird_mic_users")
public func commabird_mic_users(_ out: UnsafeMutablePointer<UInt8>, _ max: Int) -> Int {
    guard #available(macOS 14.0, *) else { return -1 }
    let system = AudioObjectID(kAudioObjectSystemObject)
    var addr = address(kAudioHardwarePropertyProcessObjectList)
    var size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(system, &addr, 0, nil, &size) == noErr else { return -1 }
    var objects = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
    guard !objects.isEmpty, AudioObjectGetPropertyData(system, &addr, 0, nil, &size, &objects) == noErr else { return 0 }
    var ids: [String] = []
    for o in objects {
        var running: UInt32 = 0
        var rsize = UInt32(MemoryLayout<UInt32>.size)
        var raddr = address(kAudioProcessPropertyIsRunningInput)
        guard AudioObjectGetPropertyData(o, &raddr, 0, nil, &rsize, &running) == noErr, running != 0 else { continue }
        var baddr = address(kAudioProcessPropertyBundleID)
        var bundle: Unmanaged<CFString>?
        var bsize = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        if AudioObjectGetPropertyData(o, &baddr, 0, nil, &bsize, &bundle) == noErr, let b = bundle {
            let id = b.takeRetainedValue() as String
            if !id.isEmpty { ids.append(id) }
        }
    }
    let bytes = Array(ids.joined(separator: "\n").utf8.prefix(max))
    if !bytes.isEmpty {
        bytes.withUnsafeBufferPointer { out.update(from: $0.baseAddress!, count: bytes.count) }
    }
    return bytes.count
}

// MARK: - Muting the output while dictating

// "Mute while dictating" (an opt-in setting, outmute.rs): the default
// output's own mute, or, on outputs without one (some HDMI and USB), its
// volume taken to 0 and put back after.

private func outputAddress(_ selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioDevicePropertyScopeOutput, mElement: kAudioObjectPropertyElementMain)
}

/// The default output, to mute and later put back.
@_cdecl("commabird_output_default")
public func commabird_output_default() -> UInt32 {
    defaultOutput()
}

/// The output's UID, which (unlike its number) stays the same across a
/// restart, written into `out` (at most `max` bytes). Returns the byte count.
@_cdecl("commabird_output_uid")
public func commabird_output_uid(_ dev: UInt32, _ out: UnsafeMutablePointer<UInt8>, _ max: Int) -> Int {
    guard let uid = deviceUID(dev) else { return 0 }
    let bytes = Array(uid.utf8.prefix(max))
    if !bytes.isEmpty {
        bytes.withUnsafeBufferPointer { out.update(from: $0.baseAddress!, count: bytes.count) }
    }
    return bytes.count
}

/// The output with this UID now, or 0 when it's gone.
@_cdecl("commabird_output_with_uid")
public func commabird_output_with_uid(_ uid: UnsafePointer<UInt8>, _ len: Int) -> UInt32 {
    guard let s = String(bytes: UnsafeBufferPointer(start: uid, count: len), encoding: .utf8) else { return 0 }
    var cf = s as CFString
    var addr = address(kAudioHardwarePropertyTranslateUIDToDevice)
    var id = AudioObjectID(kAudioObjectUnknown)
    var size = UInt32(MemoryLayout<AudioObjectID>.size)
    let err = withUnsafeMutablePointer(to: &cf) { qualifier in
        AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, UInt32(MemoryLayout<CFString>.size), qualifier, &size, &id)
    }
    return err == noErr ? id : 0
}

/// 1 muted, 0 not, -1 the output has no mute it lets CommaBird set.
@_cdecl("commabird_output_muted")
public func commabird_output_muted(_ dev: UInt32) -> Int32 {
    var addr = outputAddress(kAudioDevicePropertyMute)
    guard AudioObjectHasProperty(dev, &addr) else { return -1 }
    var settable: DarwinBoolean = false
    guard AudioObjectIsPropertySettable(dev, &addr, &settable) == noErr, settable.boolValue else { return -1 }
    var value: UInt32 = 0
    var size = UInt32(MemoryLayout<UInt32>.size)
    guard AudioObjectGetPropertyData(dev, &addr, 0, nil, &size, &value) == noErr else { return -1 }
    return value != 0 ? 1 : 0
}

@_cdecl("commabird_output_set_muted")
public func commabird_output_set_muted(_ dev: UInt32, _ muted: Bool) -> Bool {
    var addr = outputAddress(kAudioDevicePropertyMute)
    var value: UInt32 = muted ? 1 : 0
    return AudioObjectSetPropertyData(dev, &addr, 0, nil, UInt32(MemoryLayout<UInt32>.size), &value) == noErr
}

/// The output's volume, 0...1, or -1 when it has none CommaBird can set.
@_cdecl("commabird_output_volume")
public func commabird_output_volume(_ dev: UInt32) -> Float {
    var addr = outputAddress(kAudioHardwareServiceDeviceProperty_VirtualMainVolume)
    guard AudioHardwareServiceHasProperty(dev, &addr) else { return -1 }
    var settable: DarwinBoolean = false
    guard AudioHardwareServiceIsPropertySettable(dev, &addr, &settable) == noErr, settable.boolValue else { return -1 }
    var value: Float32 = 0
    var size = UInt32(MemoryLayout<Float32>.size)
    guard AudioHardwareServiceGetPropertyData(dev, &addr, 0, nil, &size, &value) == noErr else { return -1 }
    return value
}

@_cdecl("commabird_output_set_volume")
public func commabird_output_set_volume(_ dev: UInt32, _ volume: Float) -> Bool {
    var addr = outputAddress(kAudioHardwareServiceDeviceProperty_VirtualMainVolume)
    var value = Float32(max(0, min(1, volume)))
    return AudioHardwareServiceSetPropertyData(dev, &addr, 0, nil, UInt32(MemoryLayout<Float32>.size), &value) == noErr
}
