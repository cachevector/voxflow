import AVFoundation
import Foundation
import Speech

public typealias JSONCallback = @convention(c) (UnsafeMutableRawPointer?, UnsafeMutablePointer<CChar>?) -> Void
public typealias ProgressCallback = @convention(c) (UnsafeMutableRawPointer?, Double) -> Void

@available(macOS 26, *)
private final class SpeechSession: @unchecked Sendable {
    let preferredLocale: String
    let vocabulary: [String]
    private let lock = NSLock()
    private var analyzer: SpeechAnalyzer?
    private var inputBuilder: AsyncStream<AnalyzerInput>.Continuation?
    private var inputFormat: AVAudioFormat?
    private var converter: AVAudioConverter?
    private var generation: UInt64 = 0
    private var rejectedChunks = 0
    private var setupTask: Task<Void, Error>?
    private var resultsTask: Task<Void, Error>?
    private var queuedAudio: [Data] = []
    private var finalizedTranscript = ""
    private var volatileTranscript = ""
    private var confidenceValues: [Double] = []
    private var localeIdentifier = "en-US"

    init(preferredLocale: String, vocabulary: [String]) {
        self.preferredLocale = preferredLocale
        self.vocabulary = vocabulary
    }

    func start() {
        cancel()
        lock.withLock {
            finalizedTranscript = ""
            volatileTranscript = ""
            confidenceValues = []
            queuedAudio = []
        }
        let current = lock.withLock { generation }
        let task = Task { try await self.setUp(generation: current) }
        let accepted = lock.withLock { () -> Bool in
            guard generation == current else { return false }
            setupTask = task; return true
        }
        if !accepted { task.cancel() }
    }

    private func setUp(generation current: UInt64) async throws {
        guard let locale = await Self.resolveLocale(preferredLocale) else {
            throw NSError(domain: "VoxFlowAppleSpeech", code: 1, userInfo: [NSLocalizedDescriptionKey: "Unsupported English locale"])
        }
        let installed = await DictationTranscriber.installedLocales
        guard installed.contains(where: { $0.identifier(.bcp47) == locale.identifier(.bcp47) }) else {
            throw NSError(domain: "VoxFlowAppleSpeech", code: 4, userInfo: [NSLocalizedDescriptionKey: "Install the Apple speech asset in Settings before using this engine"])
        }
        try Task.checkCancellation()
        var preset = DictationTranscriber.Preset.progressiveLongDictation
        preset.transcriptionOptions.insert(.punctuation)
        preset.reportingOptions.formUnion([.volatileResults, .alternativeTranscriptions, .frequentFinalization])
        preset.attributeOptions.insert(.transcriptionConfidence)
        let transcriber = DictationTranscriber(locale: locale, preset: preset)
        let context = AnalysisContext()
        context.contextualStrings[.general] = vocabulary
        let options = SpeechAnalyzer.Options(priority: .userInitiated, modelRetention: .processLifetime)
        let analyzer = SpeechAnalyzer(modules: [transcriber], options: options)
        try await analyzer.setContext(context)

        let (inputSequence, builder) = AsyncStream.makeStream(of: AnalyzerInput.self)
        guard let naturalFormat = AVAudioFormat(
            commonFormat: .pcmFormatInt16,
            sampleRate: 16_000,
            channels: 1,
            interleaved: false
        ), let analyzerFormat = await SpeechAnalyzer.bestAvailableAudioFormat(
            compatibleWith: [transcriber],
            considering: naturalFormat
        ) else {
            throw NSError(
                domain: "VoxFlowAppleSpeech",
                code: 2,
                userInfo: [NSLocalizedDescriptionKey: "No compatible Apple speech audio format"]
            )
        }
        let resultTask = Task {
            for try await result in transcriber.results {
                self.record(result, generation: current)
            }
        }
        try Task.checkCancellation()
        let sourceFormat = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16_000, channels: 1, interleaved: false)!
        guard let conversion = AVAudioConverter(from: sourceFormat, to: analyzerFormat) else {
            throw NSError(domain: "VoxFlowAppleSpeech", code: 3, userInfo: [NSLocalizedDescriptionKey: "Cannot convert microphone audio"])
        }
        let accepted = lock.withLock { () -> Bool in
            guard generation == current else { return false }
            self.analyzer = analyzer
            self.resultsTask = resultTask
            return true
        }
        guard accepted else { resultTask.cancel(); builder.finish(); await analyzer.cancelAndFinishNow(); return }
        try await analyzer.prepareToAnalyze(in: analyzerFormat)
        try await analyzer.start(inputSequence: inputSequence)
        try Task.checkCancellation()
        let published = lock.withLock { () -> Bool in
            guard generation == current else { return false }
            self.inputBuilder = builder
            self.inputFormat = analyzerFormat
            self.converter = conversion
            self.localeIdentifier = locale.identifier(.bcp47)
            for data in queuedAudio { yieldLocked(data) }
            queuedAudio.removeAll(keepingCapacity: false)
            return true
        }
        if !published { builder.finish(); await analyzer.cancelAndFinishNow() }
    }

    func push(_ samples: UnsafePointer<Int16>, count: Int) {
        guard count > 0 else { return }
        let data = Data(bytes: samples, count: count * MemoryLayout<Int16>.size)
        lock.withLock {
            if inputBuilder == nil { queuedAudio.append(data) }
            else { yieldLocked(data) }
        }
    }

    private func yieldLocked(_ data: Data) {
        guard let format = inputFormat, let converter else { rejectedChunks += 1; return }
        let count = data.count / MemoryLayout<Int16>.size
        let sourceFormat = converter.inputFormat
        guard count > 0,
              let source = AVAudioPCMBuffer(pcmFormat: sourceFormat, frameCapacity: AVAudioFrameCount(count)),
              let destination = source.int16ChannelData?[0] else { rejectedChunks += 1; return }
        source.frameLength = AVAudioFrameCount(count)
        data.withUnsafeBytes { bytes in
            destination.update(from: bytes.bindMemory(to: Int16.self).baseAddress!, count: count)
        }
        if sourceFormat == format { inputBuilder?.yield(AnalyzerInput(buffer: source)); return }
        let capacity = AVAudioFrameCount(ceil(Double(count) * format.sampleRate / sourceFormat.sampleRate)) + 32
        guard let output = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { rejectedChunks += 1; return }
        var supplied = false
        var error: NSError?
        let status = converter.convert(to: output, error: &error) { _, state in
            if supplied { state.pointee = .noDataNow; return nil }
            supplied = true; state.pointee = .haveData; return source
        }
        if status == .error || error != nil { rejectedChunks += 1; return }
        if output.frameLength > 0 { inputBuilder?.yield(AnalyzerInput(buffer: output)) }
    }

    private func record(_ result: DictationTranscriber.Result, generation current: UInt64) {
        let text = String(result.text.characters)
        var confidences: [Double] = []
        for run in result.text.runs {
            if let value = run[AttributeScopes.SpeechAttributes.ConfidenceAttribute.self] {
                confidences.append(value)
            }
        }
        lock.withLock {
            guard generation == current else { return }
            if result.isFinal {
                if !finalizedTranscript.isEmpty && !text.hasPrefix(" ") { finalizedTranscript += " " }
                finalizedTranscript += text
                volatileTranscript = ""
                confidenceValues.append(contentsOf: confidences)
            } else {
                volatileTranscript = text
            }
        }
    }

    func finish() async throws -> [String: Any] {
        let setup = lock.withLock { setupTask }
        try await setup?.value
        let (analyzer, builder, task) = lock.withLock { () -> (SpeechAnalyzer?, AsyncStream<AnalyzerInput>.Continuation?, Task<Void, Error>?) in
            if let converter, let format = inputFormat, converter.inputFormat != format {
                for _ in 0..<8 {
                    guard let tail = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 4096) else { rejectedChunks += 1; break }
                    var error: NSError?
                    let status = converter.convert(to: tail, error: &error) { _, state in state.pointee = .endOfStream; return nil }
                    if error != nil || status == .error { rejectedChunks += 1; break }
                    if tail.frameLength > 0 { inputBuilder?.yield(AnalyzerInput(buffer: tail)) }
                    if status == .endOfStream || tail.frameLength == 0 { break }
                }
            }
            return (self.analyzer, self.inputBuilder, self.resultsTask)
        }
        builder?.finish()
        try await analyzer?.finalizeAndFinishThroughEndOfInput()
        try await task?.value
        return lock.withLock {
            let text = (finalizedTranscript + (volatileTranscript.isEmpty ? "" : " " + volatileTranscript)).trimmingCharacters(in: .whitespacesAndNewlines)
            let mean = confidenceValues.isEmpty ? nil : confidenceValues.reduce(0, +) / Double(confidenceValues.count)
            let confidence: Any = mean.map { $0 as Any } ?? NSNull()
            return [
                "text": text,
                "engine": "apple",
                "model": "DictationTranscriber",
                "locale": localeIdentifier,
                "confidence": confidence,
                "word_confidences": confidenceValues,
                "fallback_reason": NSNull(),
                "dropped_audio": rejectedChunks > 0,
                "timings": [:]
            ]
        }
    }

    func cancel() {
        let (analyzer, builder, setup, results) = lock.withLock { () -> (SpeechAnalyzer?, AsyncStream<AnalyzerInput>.Continuation?, Task<Void, Error>?, Task<Void, Error>?) in
            generation &+= 1
            let values = (self.analyzer, inputBuilder, setupTask, resultsTask)
            self.analyzer = nil; inputBuilder = nil; setupTask = nil; resultsTask = nil
            inputFormat = nil; converter = nil; rejectedChunks = 0
            queuedAudio.removeAll(keepingCapacity: false)
            finalizedTranscript = ""; volatileTranscript = ""; confidenceValues = []
            return values
        }
        setup?.cancel(); results?.cancel(); builder?.finish()
        if let analyzer { Task { await analyzer.cancelAndFinishNow() } }
    }

    static func resolveLocale(_ preferred: String) async -> Locale? {
        let supported = await DictationTranscriber.supportedLocales.filter { $0.identifier(.bcp47).lowercased().hasPrefix("en-") }
        let requested: Locale
        if preferred == "system" {
            requested = Locale.current.language.languageCode?.identifier == "en" ? Locale.current : Locale(identifier: "en-US")
        } else {
            requested = Locale(identifier: preferred)
        }
        return await DictationTranscriber.supportedLocale(equivalentTo: requested)
            ?? supported.first(where: { $0.identifier(.bcp47) == "en-US" })
            ?? supported.first
    }


}

private func jsonCString(_ value: Any) -> UnsafeMutablePointer<CChar>? {
    let data: Data
    do { data = try JSONSerialization.data(withJSONObject: value) }
    catch { return strdup("{\"error\":\"JSON serialization failed\"}") }
    return strdup(String(decoding: data, as: UTF8.self))
}

@_cdecl("vf_apple_speech_create")
public func create(_ locale: UnsafePointer<CChar>, _ vocabularyJSON: UnsafePointer<CChar>) -> UnsafeMutableRawPointer? {
    guard #available(macOS 26, *) else { return nil }
    let preferred = String(cString: locale)
    let data = Data(String(cString: vocabularyJSON).utf8)
    let vocabulary = (try? JSONDecoder().decode([String].self, from: data)) ?? []
    return Unmanaged.passRetained(SpeechSession(preferredLocale: preferred, vocabulary: vocabulary)).toOpaque()
}

@_cdecl("vf_apple_speech_destroy")
public func destroy(_ handle: UnsafeMutableRawPointer) {
    guard #available(macOS 26, *) else { return }
    Unmanaged<SpeechSession>.fromOpaque(handle).release()
}

@_cdecl("vf_apple_speech_start")
public func start(_ handle: UnsafeMutableRawPointer) -> Int32 {
    guard #available(macOS 26, *) else { return -1 }
    Unmanaged<SpeechSession>.fromOpaque(handle).takeUnretainedValue().start()
    return 0
}

@_cdecl("vf_apple_speech_push_pcm")
public func pushPCM(_ handle: UnsafeMutableRawPointer, _ samples: UnsafePointer<Int16>, _ count: Int) -> Int32 {
    guard #available(macOS 26, *) else { return -1 }
    Unmanaged<SpeechSession>.fromOpaque(handle).takeUnretainedValue().push(samples, count: count)
    return 0
}

@_cdecl("vf_apple_speech_finish")
public func finish(_ handle: UnsafeMutableRawPointer, _ context: UnsafeMutableRawPointer?, _ callback: @escaping JSONCallback) {
    guard #available(macOS 26, *) else { callback(context, strdup("{\"error\":\"unavailable\"}")); return }
    let session = Unmanaged<SpeechSession>.fromOpaque(handle).takeUnretainedValue()
    Task {
        do { callback(context, jsonCString(try await session.finish())) }
        catch { callback(context, jsonCString(["error": error.localizedDescription])) }
    }
}

@_cdecl("vf_apple_speech_cancel")
public func cancel(_ handle: UnsafeMutableRawPointer) {
    guard #available(macOS 26, *) else { return }
    Unmanaged<SpeechSession>.fromOpaque(handle).takeUnretainedValue().cancel()
}

@_cdecl("vf_apple_speech_capabilities")
public func capabilities(_ preferred: UnsafePointer<CChar>, _ context: UnsafeMutableRawPointer?, _ callback: @escaping JSONCallback) {
    guard #available(macOS 26, *) else { callback(context, jsonCString(["available": false])); return }
    let requested = String(cString: preferred)
    Task {
        let supported = await DictationTranscriber.supportedLocales.filter { $0.identifier(.bcp47).lowercased().hasPrefix("en-") }.map { $0.identifier(.bcp47) }.sorted()
        let installed = await DictationTranscriber.installedLocales.filter { $0.identifier(.bcp47).lowercased().hasPrefix("en-") }.map { $0.identifier(.bcp47) }.sorted()
        let resolved = await SpeechSession.resolveLocale(requested)
        let selected = resolved?.identifier(.bcp47) ?? "en-US"
        callback(context, jsonCString(["available": resolved != nil && !supported.isEmpty, "selected_locale": selected, "supported_english_locales": supported, "installed_locales": installed, "downloadable_locales": supported.filter { !installed.contains($0) }]))
    }
}

private let assetLock = NSLock()
private var assetTask: Task<Void, Never>?
private var cancelAssetProgress: (() -> Void)?
private var assetGeneration: UInt64 = 0
@_cdecl("vf_cancel_asset_preparation")
public func cancelAssetPreparation() {
    let (task, cancel) = assetLock.withLock { (assetTask, cancelAssetProgress) }
    task?.cancel(); cancel?()
}

@_cdecl("vf_apple_speech_prepare")
public func prepare(_ locale: UnsafePointer<CChar>, _ progressContext: UnsafeMutableRawPointer?, _ progress: @escaping ProgressCallback, _ completionContext: UnsafeMutableRawPointer?, _ completion: @escaping JSONCallback) {
    guard #available(macOS 26, *) else { completion(completionContext, jsonCString(["ok": false, "error": "unavailable"])); return }
    let preferred = String(cString: locale)
    let current = assetLock.withLock { () -> UInt64 in assetGeneration &+= 1; return assetGeneration }
    let task = Task {
        defer { assetLock.withLock { if assetGeneration == current { assetTask = nil; cancelAssetProgress = nil } } }
        do {
            try Task.checkCancellation()
            guard let selected = await SpeechSession.resolveLocale(preferred) else { throw NSError(domain: "VoxFlowAppleSpeech", code: 1, userInfo: [NSLocalizedDescriptionKey: "Unsupported locale"]) }
            let transcriber = DictationTranscriber(locale: selected, preset: .progressiveLongDictation)
            if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
                try Task.checkCancellation()
                assetLock.withLock { cancelAssetProgress = { request.progress.cancel() } }
                let reporter = Task {
                    while !Task.isCancelled && !request.progress.isFinished {
                        progress(progressContext, request.progress.fractionCompleted)
                        try? await Task.sleep(for: .milliseconds(100))
                    }
                }
                do {
                    try await request.downloadAndInstall()
                } catch {
                    reporter.cancel()
                    await reporter.value
                    throw error
                }
                reporter.cancel()
                await reporter.value
            }
            _ = try await AssetInventory.reserve(locale: selected)
            progress(progressContext, 1.0)
            completion(completionContext, jsonCString(["ok": true]))
        } catch { completion(completionContext, jsonCString(["ok": false, "error": error.localizedDescription])) }
    }
    assetLock.withLock { if assetGeneration == current { assetTask = task } }

}

@_cdecl("vf_apple_speech_free_string")
public func freeString(_ value: UnsafeMutablePointer<CChar>?) { free(value) }

import AppKit
import ApplicationServices
import Carbon

private func onMain<T>(_ body: () -> T) -> T {
    if Thread.isMainThread { return body() }
    return DispatchQueue.main.sync(execute: body)
}
private func axValue(_ element: AXUIElement, _ attribute: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, attribute as CFString, &value) == .success else { return nil }
    return value
}
@_cdecl("vf_microphone_authorization")
public func microphoneAuthorization() -> Int32 {
    switch AVCaptureDevice.authorizationStatus(for: .audio) {
    case .notDetermined: return 0
    case .authorized: return 1
    case .denied: return 2
    case .restricted: return 3
    @unknown default: return 3
    }
}
@_cdecl("vf_request_microphone")
public func requestMicrophone() { AVCaptureDevice.requestAccess(for: .audio) { _ in } }

@_cdecl("vf_focus_snapshot")
public func focusSnapshot() -> UnsafeMutablePointer<CChar>? {
    // Kept as small, explicitly typed statements: one inferred closure ending
    // in a mixed Any/Optional/NSNull dictionary literal exceeded the Xcode 26.0
    // type checker's time limit and failed CI.
    onMain { () -> UnsafeMutablePointer<CChar>? in
        jsonCString(focusSnapshotFields())
    }
}

private func focusedElement() -> AXUIElement? {
    guard let raw = axValue(AXUIElementCreateSystemWide(), kAXFocusedUIElementAttribute),
          CFGetTypeID(raw) == AXUIElementGetTypeID() else { return nil }
    return (raw as! AXUIElement)
}

private func focusSnapshotFields() -> [String: Any] {
    let app: NSRunningApplication? = NSWorkspace.shared.frontmostApplication
    let bundleID: String = app?.bundleIdentifier ?? ""
    let focused: AXUIElement? = focusedElement()
    var window: CFTypeRef? = nil
    if let app {
        window = axValue(AXUIElementCreateApplication(app.processIdentifier), kAXFocusedWindowAttribute)
    }
    var role = ""
    var subrole = ""
    if let focused {
        role = axValue(focused, kAXRoleAttribute) as? String ?? ""
        subrole = axValue(focused, kAXSubroleAttribute) as? String ?? ""
    }
    let secure: Bool = IsSecureEventInputEnabled() || subrole == "AXSecureTextField"
    let terminals: Set<String> = ["com.apple.Terminal", "com.googlecode.iterm2", "com.mitchellh.ghostty"]
    let editableRoles: Set<String> = ["AXTextField", "AXTextArea", "AXComboBox"]
    let editable: Bool = terminals.contains(bundleID) || editableRoles.contains(role)

    var range = CFRange(location: 0, length: 0)
    var selectionKnown = false
    var before: String? = nil
    if !secure, let focused,
       let raw = axValue(focused, kAXSelectedTextRangeAttribute),
       CFGetTypeID(raw) == AXValueGetTypeID() {
        selectionKnown = AXValueGetValue(raw as! AXValue, .cfRange, &range)
        if selectionKnown && range.location > 0 {
            before = textBefore(focused, location: range.location)
        } else if selectionKnown {
            before = ""
        }
    }

    var fields: [String: Any] = [:]
    fields["bundle_id"] = bundleID
    fields["pid"] = app?.processIdentifier ?? 0
    fields["window"] = window.map { UInt(CFHash($0)) } ?? 0
    fields["element"] = focused.map { UInt(CFHash($0)) } ?? 0
    fields["secure"] = secure
    fields["editable"] = editable
    fields["selection_location"] = selectionKnown ? range.location : NSNull()
    fields["selection_length"] = selectionKnown ? range.length : NSNull()
    fields["before_cursor"] = before ?? NSNull()
    return fields
}

/// Up to two characters before the caret, used to decide on a leading space.
private func textBefore(_ element: AXUIElement, location: CFIndex) -> String? {
    var preceding = CFRange(location: max(0, location - 2), length: min(2, location))
    guard let parameter = AXValueCreate(.cfRange, &preceding) else { return nil }
    var text: CFTypeRef?
    let status = AXUIElementCopyParameterizedAttributeValue(
        element, kAXStringForRangeParameterizedAttribute as CFString, parameter, &text)
    return status == .success ? text as? String : nil
}
@_cdecl("vf_paste_text")
public func pasteText(_ text: UnsafePointer<CChar>, _ restore: Int32) -> Int32 {
    let value = String(cString: text)
    return onMain { ClipboardSession.shared.paste(value, restore: restore != 0) ? 0 : -1 }
}
@_cdecl("vf_focused_range")
public func focusedRange(_ location: Int64, _ length: Int64) -> UnsafeMutablePointer<CChar>? {
    onMain {
        guard location >= 0, length > 0, length <= 512, !IsSecureEventInputEnabled(),
              let raw = axValue(AXUIElementCreateSystemWide(), kAXFocusedUIElementAttribute) else { return nil }
        let focused = raw as! AXUIElement
        guard (axValue(focused, kAXSubroleAttribute) as? String) != "AXSecureTextField" else { return nil }
        var range = CFRange(location: Int(location), length: Int(length))
        guard let parameter = AXValueCreate(.cfRange, &range) else { return nil }
        var result: CFTypeRef?
        guard AXUIElementCopyParameterizedAttributeValue(focused, kAXStringForRangeParameterizedAttribute as CFString, parameter, &result) == .success,
              let text = result as? String else { return nil }
        return jsonCString(["text": text])
    }
}
