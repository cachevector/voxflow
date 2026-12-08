import XCTest
@testable import VoxFlowAppleSpeech
final class FakePasteboard: PasteboardAccess {
    var changeCount = 0
    var contents: PasteboardSnapshot = [["public.png": Data([1, 2, 3])], ["public.utf8-plain-text": Data("original".utf8)]]
    func snapshot() -> PasteboardSnapshot { contents }
    func write(_ text: String) { changeCount += 1; contents = [["text": Data(text.utf8)]] }
    func restore(_ data: PasteboardSnapshot) { changeCount += 1; contents = data }
}
final class ClipboardTests: XCTestCase {
    func testOverlappingPastesRestoreTheOriginalRichClipboard() {
        let board = FakePasteboard(); let original = board.contents
        var restores: [() -> Void] = []
        let session = ClipboardSession(board: board, schedule: { restores.append($0) }, postPaste: { true })
        XCTAssertTrue(session.paste("first", restore: true))
        XCTAssertTrue(session.paste("second", restore: true))
        restores[0]()
        XCTAssertEqual(board.contents, [["text": Data("second".utf8)]])
        restores[1]()
        XCTAssertEqual(board.contents, original)
    }
    func testAUserCopyDuringTheRestoreWindowWins() {
        let board = FakePasteboard(); var restores: [() -> Void] = []
        let session = ClipboardSession(board: board, schedule: { restores.append($0) }, postPaste: { true })
        XCTAssertTrue(session.paste("dictated", restore: true))
        board.write("user copy"); restores[0]()
        XCTAssertEqual(board.contents, [["text": Data("user copy".utf8)]])
    }
    func testFailedDispatchRestoresClipboardImmediately() {
        let board = FakePasteboard(); let original = board.contents
        let session = ClipboardSession(board: board, postPaste: { false })
        XCTAssertFalse(session.paste("dictated", restore: true))
        XCTAssertEqual(board.contents, original)
    }
}
