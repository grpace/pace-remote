import SwiftUI

// Notices (brand/README.md, "Notice and Banner"), the same on every
// platform: how long each stays is the shared core's (`KitNotice.ms`,
// `noticeMs`); at most three show, the newest nearest the screen's edge; a
// finger on one holds it, a tap puts it away, and one with a key takes the
// place of the one before it. They float over the page and never move it.

/// The notices showing now, and their times.
@MainActor
final class NoticeBoard: ObservableObject {
    /// One notice showing.
    struct Shown: Identifiable, Equatable {
        let id = UUID()
        let notice: KitNotice
        static func == (a: Shown, b: Shown) -> Bool { a.id == b.id }
    }

    /// The most shown at once.
    static let atOnce = 3

    @Published private(set) var shown: [Shown] = []
    private var timers: [UUID: DispatchWorkItem] = [:]
    private var held: UUID?

    /// Shows `notice`: in the place of one with its key, else newest.
    func show(_ notice: KitNotice) {
        if !notice.key.isEmpty, let old = shown.first(where: { $0.notice.key == notice.key }) {
            remove(old.id)
        }
        let item = Shown(notice: notice)
        withAnimation(Motion.animation(.move)) { shown.append(item) }
        start(item)
        // A fourth sends the oldest timed one on.
        if shown.count > Self.atOnce, let oldest = shown.first(where: { $0.notice.ms > 0 }) {
            remove(oldest.id)
        }
    }

    /// Takes back the notice with this key, if it still shows.
    func withdraw(_ key: String) {
        for item in shown where item.notice.key == key { remove(item.id) }
    }

    /// A tap: read, gone.
    func dismiss(_ id: UUID) { remove(id) }

    /// A finger on it: it stays while held, and has a moment after.
    func hold(_ id: UUID, _ on: Bool) {
        guard let item = shown.first(where: { $0.id == id }), item.notice.ms > 0 else { return }
        if on {
            held = id
            timers[id]?.cancel()
        } else if held == id {
            held = nil
            start(item, after: Double(noticeReleaseMs()) / 1000)
        }
    }

    private func start(_ item: Shown, after: Double? = nil) {
        timers[item.id]?.cancel()
        guard item.notice.ms > 0 else { return }
        let clear = DispatchWorkItem { [weak self] in self?.remove(item.id) }
        timers[item.id] = clear
        DispatchQueue.main.asyncAfter(deadline: .now() + (after ?? Double(item.notice.ms) / 1000), execute: clear)
    }

    private func remove(_ id: UUID) {
        timers.removeValue(forKey: id)?.cancel()
        withAnimation(Motion.animation(.move)) { shown.removeAll { $0.id == id } }
    }
}

extension Tone {
    /// A notice's mark: the green lamp only for something live because of
    /// it, amber for attention, else the quiet check (`nil`).
    var noticeLamp: LampKind? {
        switch self {
        case .live: return .live
        case .warning, .danger: return .warning
        case .good, .working: return nil
        }
    }
}

/// The notices over a page: at the top on a phone, newest at the top; at
/// the bottom right where there is room (an iPad), newest at the foot.
struct NoticeStack: View {
    @ObservedObject var board: NoticeBoard
    /// What a notice's action opens.
    var perform: (FlowEntry) -> Void = { _ in }
    @Environment(\.horizontalSizeClass) private var size

    var body: some View {
        let wide = size == .regular
        VStack(spacing: Tokens.Notice.stackGap) {
            ForEach(wide ? board.shown : board.shown.reversed()) { item in
                let n = item.notice
                Notice(
                    lamp: n.tone.noticeLamp,
                    icon: n.tone.noticeLamp == nil && n.tone != .working ? "checkmark" : nil,
                    working: n.tone == .working,
                    text: n.title,
                    detail: n.detail.isEmpty ? nil : n.detail,
                    action: n.action.map { entry in
                        (entry.label, {
                            board.dismiss(item.id)
                            perform(entry)
                        })
                    },
                    dismiss: { board.dismiss(item.id) }
                )
                .onTapGesture { board.dismiss(item.id) }
                .onLongPressGesture(minimumDuration: 30, pressing: { board.hold(item.id, $0) }, perform: {})
                .accessibilityAction(named: "Dismiss") { board.dismiss(item.id) }
                .transition(Motion.arrive(from: wide ? .bottom : .top))
            }
        }
        .frame(maxWidth: wide ? Tokens.Notice.width : .infinity)
        .padding(.horizontal, wide ? Kit.s24 : Kit.s16)
        .padding(wide ? .bottom : .top, wide ? Kit.s24 : Kit.s8)
        .frame(maxWidth: .infinity, maxHeight: wide ? .infinity : nil, alignment: wide ? .bottomTrailing : .top)
    }
}

/// The admin lock chip at the Fleet page's head (brand/README.md, "Lock
/// Chip"), as the core words it (`adminLockChip`): a pill with the padlock
/// and its words. A tap opens what it means, with `press` there to do it.
struct LockChipView: View {
    let chip: LockChip
    let press: () -> Void
    @State private var open = false

    private var padlock: some View {
        Image(systemName: chip.locked ? "lock" : "lock.open")
            .font(.system(size: Kit.icon * 0.8, weight: .medium))
            .frame(width: Kit.icon, height: Kit.icon)
            .foregroundStyle(Kit.muted)
    }

    var body: some View {
        Button {
            Haptic.selection()
            open = true
        } label: {
            // Its words are never cut: where they don't fit, the padlock
            // alone, and the popover says the rest.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Kit.s8) {
                    padlock
                    Text(chip.label).kit(.status).foregroundStyle(Kit.text).fixedSize()
                }
                padlock
            }
            .padding(.horizontal, Kit.s12)
            .frame(minHeight: Kit.chip)
            .background(Kit.surface, in: Capsule())
            .overlay(Capsule().strokeBorder(Kit.border, lineWidth: Kit.border1))
            // A finger's target around the pill.
            .frame(minHeight: Kit.control)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressStyle())
        // Past the largest standard size the chip stops growing, as the
        // Session Bar's button names do, so it stays one line in reach.
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .accessibilityLabel(chip.label)
        .accessibilityHint(chip.help)
        .popover(isPresented: $open) {
            VStack(alignment: .leading, spacing: Kit.s8) {
                Text(chip.title).kit(.label).foregroundStyle(Kit.text)
                    .accessibilityAddTraits(.isHeader)
                Text(chip.help).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                if !chip.press.isEmpty {
                    Button(chip.press) {
                        open = false
                        press()
                    }
                    .buttonStyle(KitButtonStyle(kind: .secondary))
                    .padding(.top, Kit.s8)
                }
            }
            .padding(Kit.s16)
            .frame(width: 300, alignment: .leading)
            .presentationCompactAdaptation(.popover)
            .presentationBackground(Kit.surface)
        }
    }
}
