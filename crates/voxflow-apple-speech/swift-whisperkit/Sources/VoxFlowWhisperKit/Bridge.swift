#if canImport(WhisperKit)
import WhisperKit
import CoreML
import ArgmaxCore
import Foundation
public typealias JSONCallback = @convention(c) (UnsafeMutableRawPointer?, UnsafeMutablePointer<CChar>?) -> Void

// The upstream loader falls back to Hub downloads after local tokenizer errors.
// Override it with local-only loading; invalid files fail instead of networking.
// The SDK's tokenizer wrapper has an internal initializer. Implement its public
// protocol around ArgmaxCore's local tokenizer instead of using the Hub loader.
private final class LocalTokenizer: WhisperTokenizer {
    private let wrapped: TokenizerWrapper
    let specialTokens: SpecialTokens
    let allLanguageTokens: Set<Int>

    init(_ wrapped: TokenizerWrapper) throws {
        self.wrapped = wrapped
        func required(_ name: String) throws -> Int {
            guard let token = wrapped.convertTokenToId(name) else {
                throw NSError(domain: "VoxFlow", code: 6, userInfo: [NSLocalizedDescriptionKey: "Local tokenizer is missing a required special token"])
            }
            return token
        }
        let end = try required("<|endoftext|>")
        let time = try required("<|0.00|>")
        specialTokens = try SpecialTokens(endToken: end,
            englishToken: required("<|en|>"), noSpeechToken: required("<|nospeech|>"),
            noTimestampsToken: required("<|notimestamps|>"), specialTokenBegin: end,
            startOfPreviousToken: required("<|startofprev|>"), startOfTranscriptToken: required("<|startoftranscript|>"),
            timeTokenBegin: time, transcribeToken: required("<|transcribe|>"),
            translateToken: required("<|translate|>"), whitespaceToken: wrapped.encode(text: " ").first ?? 220)
        allLanguageTokens = Set((end..<time).filter { id in
            guard let text = wrapped.convertIdToToken(id) else { return false }
            return text.range(of: #"^<\|[a-z]{2,3}\|>$"#, options: .regularExpression) != nil
        })
    }
    func encode(text: String) -> [Int] { wrapped.encode(text: text) }
    func decode(tokens: [Int]) -> String { wrapped.decode(tokens: tokens) }
    func convertTokenToId(_ token: String) -> Int? { wrapped.convertTokenToId(token) }
    func convertIdToToken(_ id: Int) -> String? { wrapped.convertIdToToken(id) }

    // US English words begin at spaces, punctuation, or special tokens. Buffer
    // incomplete UTF-8 token sequences before assigning a word boundary.
    func splitToWordTokens(tokenIds: [Int]) -> (words: [String], wordTokens: [[Int]]) {
        var words: [String] = []
        var groups: [[Int]] = []
        var pending: [Int] = []
        for id in tokenIds {
            pending.append(id)
            let piece = decode(tokens: pending)
            if piece.contains("\u{fffd}") { continue }
            let punctuation = !piece.isEmpty && piece.unicodeScalars.allSatisfy { CharacterSet.punctuationCharacters.contains($0) }
            if words.isEmpty || piece.hasPrefix(" ") || id >= specialTokens.specialTokenBegin || punctuation {
                words.append(piece)
                groups.append(pending)
            } else {
                words[words.count - 1] += piece
                groups[groups.count - 1].append(contentsOf: pending)
            }
            pending = []
        }
        if !pending.isEmpty {
            words.append(decode(tokens: pending))
            groups.append(pending)
        }
        return (words, groups)
    }
}

private final class OfflineWhisperKit: WhisperKit {
    let expectedVariant: ModelVariant
    init(config: WhisperKitConfig, variant: ModelVariant) async throws {
        expectedVariant = variant
        try await super.init(config)
    }
    override func loadTokenizerIfNeeded() async throws {
        guard tokenizer == nil else { return }
        guard let folder = tokenizerFolder else {
            throw NSError(domain: "VoxFlow", code: 5, userInfo: [NSLocalizedDescriptionKey: "Verified tokenizer folder is missing"])
        }
        textDecoder.isModelMultilingual = expectedVariant == .largev3
        let local = HubApiWrapper(downloadBase: folder, endpoint: "file:///voxflow-network-disabled")
        let wrapper = try await AutoTokenizerWrapper.from(modelFolder: folder, hubApi: local)
        tokenizer = try LocalTokenizer(wrapper)
    }
}

private actor LocalWhisperKit {
    static let shared = LocalWhisperKit()
    var pipeline: WhisperKit?
    var modelID: String?

    func prepare(_ model: String, install _: Bool) async throws {
        if pipeline != nil && modelID == model { return }
        guard ["openai_whisper-base.en", "openai_whisper-small.en", "openai_whisper-large-v3-v20240930_turbo"].contains(model) else {
            throw NSError(domain: "VoxFlow", code: 1, userInfo: [NSLocalizedDescriptionKey: "Unknown WhisperKit model"])
        }
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("com.maskedsyntax.VoxFlow/whisperkit", isDirectory: true)
        // Rust installs and verifies every artifact from the pinned registry
        // before this bridge is called. Swift never invokes a downloader.
        let folder = base.appendingPathComponent("weights/" + model)
        let tokenizer = base.appendingPathComponent("tokenizers/" + model)
        guard FileManager.default.fileExists(atPath: folder.path),
              FileManager.default.fileExists(atPath: tokenizer.appendingPathComponent("tokenizer.json").path) else {
            throw NSError(domain: "VoxFlow", code: 2, userInfo: [NSLocalizedDescriptionKey: "Prepare the verified local model first"])
        }
        let variant: ModelVariant = model == "openai_whisper-base.en" ? .baseEn : model == "openai_whisper-small.en" ? .smallEn : .largev3
        let loaded = try await OfflineWhisperKit(config: WhisperKitConfig(model: model,
            modelEndpoint: "file:///voxflow-network-disabled", modelFolder: folder.path, tokenizerFolder: tokenizer,
            computeOptions: ModelComputeOptions(melCompute: .cpuOnly,
                audioEncoderCompute: .cpuAndNeuralEngine, textDecoderCompute: .cpuAndNeuralEngine),
            verbose: false, prewarm: true, load: true, download: false), variant: variant)
        pipeline = loaded
        modelID = model
    }

    func transcribe(_ audio: [Float], model: String, prompt: String) async throws -> String {
        guard let pipeline, modelID == model else {
            throw NSError(domain: "VoxFlow", code: 3, userInfo: [NSLocalizedDescriptionKey: "WhisperKit is not prepared"])
        }
        var options = DecodingOptions(task: .transcribe, language: "en", detectLanguage: false)
        options.withoutTimestamps = audio.count <= 30 * WhisperKit.sampleRate
        if !prompt.isEmpty, let tokenizer = pipeline.tokenizer {
            options.promptTokens = tokenizer.encode(text: " " + prompt).filter { $0 < tokenizer.specialTokens.specialTokenBegin }
        }
        return try await pipeline.transcribe(audioArray: audio, decodeOptions: options).map(\.text).joined(separator: " ")
    }
}

private func respond(_ context: UnsafeMutableRawPointer?, _ callback: JSONCallback, _ value: [String: Any]) {
    let data = try! JSONSerialization.data(withJSONObject: value)
    callback(context, strdup(String(decoding: data, as: UTF8.self)))
}

@_cdecl("vf_whisperkit_prepare")
public func prepareWhisperKit(_ model: UnsafePointer<CChar>, _ install: Int32, _ context: UnsafeMutableRawPointer?, _ callback: @escaping JSONCallback) {
    let model = String(cString: model)
    Task {
        do { try await LocalWhisperKit.shared.prepare(model, install: install != 0); respond(context, callback, ["ok": true]) }
        catch { respond(context, callback, ["error": error.localizedDescription]) }
    }
}

@_cdecl("vf_whisperkit_transcribe")
public func transcribeWhisperKit(_ model: UnsafePointer<CChar>, _ prompt: UnsafePointer<CChar>, _ samples: UnsafePointer<Int16>, _ count: Int, _ context: UnsafeMutableRawPointer?, _ callback: @escaping JSONCallback) {
    let model = String(cString: model)
    let prompt = String(cString: prompt)
    let audio = UnsafeBufferPointer(start: samples, count: count).map { Float($0) / 32768.0 }
    Task {
        do { let text = try await LocalWhisperKit.shared.transcribe(audio, model: model, prompt: prompt); respond(context, callback, ["text": text]) }
        catch { respond(context, callback, ["error": error.localizedDescription]) }
    }
}
#endif
