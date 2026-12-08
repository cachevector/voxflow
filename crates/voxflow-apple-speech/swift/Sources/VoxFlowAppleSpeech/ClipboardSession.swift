import AppKit
import CoreGraphics

typealias PasteboardSnapshot = [[String: Data]]
protocol PasteboardAccess {
    var changeCount: Int { get }
    func snapshot() -> PasteboardSnapshot
    func write(_ text: String)
    func restore(_ data: PasteboardSnapshot)
}
struct SystemPasteboard: PasteboardAccess {
    var board: NSPasteboard = .general
    var changeCount: Int { board.changeCount }
    func snapshot() -> PasteboardSnapshot {
        (board.pasteboardItems ?? []).map { item in
            Dictionary(uniqueKeysWithValues: item.types.compactMap { type in item.data(forType: type).map { (type.rawValue, $0) } })
        }
    }
    func write(_ text: String) {
        board.clearContents()
        let item = NSPasteboardItem()
        item.setString(text, forType: .string)
        item.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.TransientType"))
        item.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
        board.writeObjects([item])
    }
    func restore(_ data: PasteboardSnapshot) {
        let items = data.map { representations in
            let item = NSPasteboardItem()
            for (type, value) in representations { item.setData(value, forType: NSPasteboard.PasteboardType(type)) }
            return item
        }
        board.clearContents()
        board.writeObjects(items)
    }
}

final class ClipboardSession {
    static let shared = ClipboardSession()
    private var saved: PasteboardSnapshot?
    private var changeCount = 0
    private var generation = 0
    private let board: PasteboardAccess
    private let schedule: (@escaping () -> Void) -> Void
    private let postPaste: () -> Bool
    init(board: PasteboardAccess = SystemPasteboard(), schedule: @escaping (@escaping () -> Void) -> Void = { action in DispatchQueue.main.asyncAfter(deadline: .now() + 0.25, execute: action) }, postPaste: @escaping () -> Bool = ClipboardSession.postCommandV) {
        self.board = board; self.schedule = schedule; self.postPaste = postPaste
    }
    func paste(_ text: String, restore: Bool) -> Bool {
        if saved != nil && board.changeCount != changeCount { saved = nil }
        let before = board.snapshot()
        if restore && saved == nil { saved = before }
        if !restore { saved = nil }
        generation += 1
        let current = generation
        board.write(text)
        changeCount = board.changeCount
        guard postPaste() else { board.restore(saved ?? before); saved = nil; return false }
        if restore {
            schedule { [self] in
                guard generation == current, let snapshot = saved else { return }
                saved = nil
                guard board.changeCount == changeCount else { return }
                board.restore(snapshot)
            }
        }
        return true
    }
    static func postCommandV() -> Bool {
        guard let source = CGEventSource(stateID: .privateState),
              let down = CGEvent(keyboardEventSource: source, virtualKey: 9, keyDown: true),
              let up = CGEvent(keyboardEventSource: source, virtualKey: 9, keyDown: false) else { return false }
        down.flags = .maskCommand; up.flags = .maskCommand
        down.post(tap: .cgSessionEventTap); up.post(tap: .cgSessionEventTap)
        return true
    }
}
