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
        setupTask = Task { try await self.setUp() }
    }

    private func setUp() async throws {
        guard let locale = await Self.resolveLocale(preferredLocale) else {
            throw NSError(domain: "VoxFlowAppleSpeech", code: 1, userInfo: [NSLocalizedDescriptionKey: "Unsupported English locale"])
        }
        var preset = DictationTranscriber.Preset.progressiveLongDictation
        preset.transcriptionOptions.insert(.punctuation)
        preset.reportingOptions.formUnion([.volatileResults, .alternativeTranscriptions, .frequentFinalization])
        preset.attributeOptions.insert(.transcriptionConfidence)
        let transcriber = DictationTranscriber(locale: locale, preset: preset)
        let context = AnalysisContext()
        context.contextualStrings[.general] = Self.builtInVocabulary + vocabulary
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
        resultsTask = Task {
            for try await result in transcriber.results {
                self.record(result)
            }
        }
        try await analyzer.prepareToAnalyze(in: analyzerFormat)
        try await analyzer.start(inputSequence: inputSequence)
        while true {
            let queued = lock.withLock { () -> [Data]? in
                guard !queuedAudio.isEmpty else {
                    self.analyzer = analyzer
                    self.inputBuilder = builder
                    self.inputFormat = analyzerFormat
                    self.localeIdentifier = locale.identifier(.bcp47)
                    return nil
                }
                let value = queuedAudio
                queuedAudio.removeAll(keepingCapacity: false)
                return value
            }
            guard let queued else { break }
            for data in queued {
                if let input = Self.makeInput(data, format: analyzerFormat) {
                    builder.yield(input)
                }
            }
        }
    }

    func push(_ samples: UnsafePointer<Int16>, count: Int) {
        guard count > 0 else { return }
        let data = Data(bytes: samples, count: count * MemoryLayout<Int16>.size)
        let builder = lock.withLock { inputBuilder }
        if builder == nil {
            lock.withLock { queuedAudio.append(data) }
        } else {
            yield(data)
        }
    }

    private func yield(_ data: Data) {
        let format = lock.withLock { inputFormat }
        guard let format, let input = Self.makeInput(data, format: format) else { return }
        lock.withLock { inputBuilder }?.yield(input)
    }

    private static func makeInput(_ data: Data, format: AVAudioFormat) -> AnalyzerInput? {
        let sampleCount = data.count / MemoryLayout<Int16>.size
        guard sampleCount > 0,
              format.commonFormat == .pcmFormatInt16,
              format.channelCount == 1,
              format.sampleRate == 16_000,
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(sampleCount)),
              let destination = buffer.int16ChannelData?[0]
        else { return nil }
        buffer.frameLength = AVAudioFrameCount(sampleCount)
        data.withUnsafeBytes { bytes in
            let source = bytes.bindMemory(to: Int16.self)
            destination.update(from: source.baseAddress!, count: sampleCount)
        }
        return AnalyzerInput(buffer: buffer)
    }

    private func record(_ result: DictationTranscriber.Result) {
        let text = String(result.text.characters)
        var confidences: [Double] = []
        for run in result.text.runs {
            if let value = run[AttributeScopes.SpeechAttributes.ConfidenceAttribute.self] {
                confidences.append(value)
            }
        }
        lock.withLock {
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
        try await setupTask?.value
        let (analyzer, builder, task) = lock.withLock { (self.analyzer, self.inputBuilder, self.resultsTask) }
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
                "dropped_audio": false,
                "timings": [:]
            ]
        }
    }

    func cancel() {
        setupTask?.cancel()
        resultsTask?.cancel()
        let (analyzer, builder) = lock.withLock { () -> (SpeechAnalyzer?, AsyncStream<AnalyzerInput>.Continuation?) in
            let values = (self.analyzer, self.inputBuilder)
            self.analyzer = nil
            self.inputBuilder = nil
            self.inputFormat = nil
            queuedAudio.removeAll(keepingCapacity: false)
            finalizedTranscript = ""
            volatileTranscript = ""
            confidenceValues = []
            return values
        }
        builder?.finish()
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

    static let builtInVocabulary = ["VoxFlow", "SwiftUI", "Tauri", "Rust", "Cargo", "GitHub", "TypeScript", "JavaScript", "React", "LeetCode", "Cloudflare", "WebRTC", "Whisper"]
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
        let selected = await SpeechSession.resolveLocale(requested)?.identifier(.bcp47) ?? "en-US"
        callback(context, jsonCString(["available": true, "selected_locale": selected, "supported_english_locales": supported, "installed_locales": installed, "downloadable_locales": supported.filter { !installed.contains($0) }]))
    }
}

@_cdecl("vf_apple_speech_prepare")
public func prepare(_ locale: UnsafePointer<CChar>, _ progressContext: UnsafeMutableRawPointer?, _ progress: @escaping ProgressCallback, _ completionContext: UnsafeMutableRawPointer?, _ completion: @escaping JSONCallback) {
    guard #available(macOS 26, *) else { completion(completionContext, jsonCString(["ok": false, "error": "unavailable"])); return }
    let preferred = String(cString: locale)
    Task {
        do {
            guard let selected = await SpeechSession.resolveLocale(preferred) else { throw NSError(domain: "VoxFlowAppleSpeech", code: 1, userInfo: [NSLocalizedDescriptionKey: "Unsupported locale"]) }
            let transcriber = DictationTranscriber(locale: selected, preset: .progressiveLongDictation)
            if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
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
}

@_cdecl("vf_apple_speech_free_string")
public func freeString(_ value: UnsafeMutablePointer<CChar>?) { free(value) }
