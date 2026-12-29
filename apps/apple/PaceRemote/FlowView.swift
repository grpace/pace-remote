import AVFoundation
import Combine
import SwiftUI
import UIKit
import VisionKit

// Drawing a flow (`pace_client::flow`): the one place this app turns a
// flow's screen into views, and does what a flow asks of it.
//
// A flow is a walk a person takes through a change to their fleet
// (creating it, adding a machine, using the recovery code…). Its steps,
// its words and its work are in the Rust core, shared with the desktop
// and Android apps; here each kind of block is drawn once with the kit,
// as a sheet or as part of a page. Nothing in this file knows which flow
// it draws.

/// One flow the app is walking: the flow, and its screen as last read.
@MainActor
final class Walk: ObservableObject, Identifiable {
    let flow: Flow
    @Published private(set) var screen: Screen
    private weak var model: AppModel?
    private var hears: Hears?
    /// Invite a Guest's computer: a new sheet for it takes over from this
    /// one, kept listening.
    let inviteFor: String?
    /// Join as a Guest: on a device in no fleet, the only thing on screen.
    let joins: Bool
    /// Kept, its sheet closed, to say what it hears (`Flow.listens`).
    var listening = false
    /// The answers its banners offer ("Let In"), and those new since the
    /// last screen: a request that just came, or a confirmation a press
    /// raised, scrolls into view where it is. Nothing moves as it opens.
    private var asks: Set<String> = []
    @Published private(set) var fresh: Set<String> = []

    init(device: Device, kind: FlowKind, model: AppModel) {
        if case let .inviteGuest(computer) = kind { inviteFor = computer } else { inviteFor = nil }
        if case .joinAsGuest = kind { joins = true } else { joins = false }
        flow = device.startFlow(kind: kind)
        screen = flow.screen()
        asks = Walk.asks(of: screen)
        self.model = model
        let hears = Hears(walk: self)
        self.hears = hears
        flow.watch(listener: hears)
        refresh()
    }

    /// Does what the flow asked since the last look, then reads its
    /// screen again.
    func refresh() {
        for effect in flow.takeEffects() { model?.perform(effect, from: self) }
        if listening && !flow.listens() {
            model?.stopListening(self)
            return
        }
        let now = flow.screen()
        if now != screen {
            let next = Walk.asks(of: now)
            fresh = next.subtracting(asks)
            asks = next
            screen = now
        }
        if now.finished { model?.finished(self) }
    }

    private static func asks(of screen: Screen) -> Set<String> {
        Set(screen.blocks.compactMap { block in
            if case let .banner(_, _, _, buttons) = block { return buttons.first?.id }
            return nil
        })
    }

    func setText(_ id: String, _ text: String) {
        flow.setText(id: id, text: text)
        refresh()
    }

    func setOn(_ id: String, _ on: Bool) {
        flow.setOn(id: id, on: on)
        refresh()
    }

    func press(_ id: String) {
        hideKeyboard()
        flow.press(id: id)
        refresh()
    }

    /// The step's main button, for Return in a field: the first enabled
    /// Primary button, or the sole enabled Primary choice when the screen
    /// has no footer Primary button (such as Setup Step 1).
    func submit() {
        if let main = screen.buttons.first(where: { $0.role == .primary && $0.enabled && $0.busy == nil }) {
            press(main.id)
            return
        }
        var choices: [String] = []
        for block in screen.blocks {
            guard case let .actions(_, actions) = block else { continue }
            for action in actions {
                let button = action.button
                if button.role == .primary, button.enabled, button.busy == nil { choices.append(button.id) }
            }
        }
        if choices.count == 1, let only = choices.first {
            press(only)
        }
    }

    func close() {
        flow.close()
    }

    /// Its sheet closed: let go, unless it still listens for something
    /// the person must answer (Invite a Guest, while an invite asks first).
    func letGo() {
        if flow.listens(), let model { model.keepListening(self) } else { close() }
    }

    /// Whether the screen shows a clock, which runs: it is read again
    /// each second.
    var ticks: Bool {
        screen.blocks.contains {
            switch $0 {
            case let .working(_, clock): return clock != nil
            case let .qrPair(_, _, _, clock, _, _): return clock != nil
            default: return false
            }
        }
    }
}

/// Hears a flow change on one of the core's threads, and hops to the main
/// one.
private final class Hears: FlowListener, @unchecked Sendable {
    private weak var walk: Walk?

    init(walk: Walk) { self.walk = walk }

    func changed() {
        Task { @MainActor [weak walk] in walk?.refresh() }
    }
}

/// Puts the keyboard away, so what a step says below it shows.
@MainActor
func hideKeyboard() {
    UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
}

/// A flow as a sheet: its title in the bar with the button that leaves
/// it, its blocks, and its other buttons filling the width under them.
struct FlowSheet: View {
    @ObservedObject var walk: Walk
    @Environment(\.dismiss) private var dismiss
    @Environment(\.verticalSizeClass) private var height
    @EnvironmentObject private var posture: Posture
    private let second = Timer.publish(every: 1, on: .main, in: .common).autoconnect()
    /// The sheet has been at its large height: it stays there, so a step
    /// with less to show ("Asking the computer…") never drops it to half
    /// and back under the person's eyes.
    @State private var grown = false

    /// What the step shows that must not be in the app switcher's picture.
    private static func showsSecret(_ screen: Screen) -> Bool {
        screen.blocks.contains { block in
            switch block {
            case .code(_, .secret, _): return true
            case let .field(_, _, value, _, _, _, kind, _, _, _): return kind == .secret && !value.isEmpty
            default: return false
            }
        }
    }

    var body: some View {
        let screen = walk.screen
        // A short screen (the flow says, `compact`) opens at half height.
        let compact = screen.compact && !grown
        let leave = screen.buttons.first { $0.role == .close || $0.role == .done }
        let actions = screen.buttons.filter { $0.role != .close && $0.role != .done }
        // Held sideways the sheet is short: a step's one main action goes
        // to the bar's right, where Done would be, so it is never under
        // the keyboard (Join as a Guest's Join), and the step's other
        // buttons scroll with what is above them rather than ride on the
        // keyboard and leave the field being typed in no room.
        let short = posture.short(height)
        let barAction = actions.count == 1 && short && leave?.role != .done
            && actions[0].role == .primary && actions[0].busy == nil ? actions[0] : nil
        let footer = barAction == nil ? actions : []
        NavigationStack {
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: Kit.s12) {
                        FlowBlocks(walk: walk, blocks: screen.blocks)
                        // Why the action in the bar can't be pressed yet.
                        if let barAction, !barAction.enabled, !barAction.why.isEmpty {
                            sentence(barAction.why).kit(.small).foregroundStyle(Kit.muted)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        if short, !footer.isEmpty {
                            VStack(spacing: Kit.s8) {
                                ForEach(footer, id: \.id) { button in
                                    FlowButtonView(walk: walk, button: button, fill: true)
                                }
                            }
                            .padding(.top, Kit.s4)
                        }
                    }
                    .kitSheetPage()
                }
                .revealsFields(proxy)
                // A question new since the last screen comes into view.
                .onChange(of: walk.fresh) { _, fresh in
                    if let ask = fresh.first { proxy.scrollTo("ask:\(ask)", anchor: .center) }
                }
            }
            .scrollDismissesKeyboard(.interactively)
            .background(Kit.background)
            // The step's actions stay at the foot, where a thumb is
            // (brand/README.md, "Reach"), and ride up with the keyboard.
            .safeAreaInset(edge: .bottom, spacing: 0) {
                FlowFooter(walk: walk, buttons: short ? [] : footer)
            }
            .kitSheetBar()
            .navigationTitle(screen.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                // One header on every sheet and dialog: the act, and under
                // it whose ("Invite a Guest", "studio").
                if !screen.subtitle.isEmpty {
                    ToolbarItem(placement: .principal) {
                        VStack(spacing: 0) {
                            Text(screen.title).kit(.title).foregroundStyle(Kit.text).lineLimit(1)
                            Text(screen.subtitle).kit(.small).foregroundStyle(Kit.muted).lineLimit(1)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(.isHeader)
                    }
                }
                // Done goes at the right, as iOS puts it; Cancel at the left
                // (the flow's role says which). Held sideways, the step's
                // main action takes Done's place.
                if let leave, leave.role == .close {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(leave.label) { walk.press(leave.id) }.disabled(!leave.enabled)
                    }
                    .kitFlat()
                }
                if let right = leave?.role == .done ? leave : barAction {
                    ToolbarItem(placement: .confirmationAction) {
                        Button(right.label) {
                            hideKeyboard()
                            walk.press(right.id)
                        }
                        .disabled(!right.enabled)
                    }
                    .kitFlat()
                }
            }
        }
        .presentationDetents(compact ? [.medium, .large] : [.large])
        .onAppear { if !screen.compact { grown = true } }
        .onChange(of: screen.compact) { _, now in if !now { grown = true } }
        .privacyCover(Self.showsSecret(screen))
        .presentationDragIndicator(.visible)
        .interactiveDismissDisabled(screen.busy)
        .onChange(of: screen.finished) { _, finished in if finished { dismiss() } }
        .onReceive(second) { _ in if walk.ticks { walk.refresh() } }
        .onDisappear { walk.letGo() }
    }
}

/// A step's actions at the foot of a sheet or a page, on its ground with
/// a line above them.
struct FlowFooter: View {
    @ObservedObject var walk: Walk
    let buttons: [FlowButton]
    @Environment(\.horizontalSizeClass) private var width

    var body: some View {
        if !buttons.isEmpty {
            VStack(spacing: Kit.s8) {
                ForEach(buttons, id: \.id) { button in
                    FlowButtonView(walk: walk, button: button, fill: true)
                }
            }
            .frame(maxWidth: Kit.pageMax)
            .padding(.horizontal, width == .regular ? Kit.s24 : Kit.s16)
            .padding(.vertical, Kit.s12)
            .frame(maxWidth: .infinity)
            .background(Kit.background)
            .overlay(alignment: .top) { Rectangle().fill(Kit.border).frame(height: Kit.border1) }
        }
    }
}

/// A flow as part of a page: its title and the line under it, and its
/// blocks. Its buttons are the page's `FlowFooter`.
struct FlowPage: View {
    @ObservedObject var walk: Walk
    private let second = Timer.publish(every: 1, on: .main, in: .common).autoconnect()

    var body: some View {
        let screen = walk.screen
        VStack(alignment: .leading, spacing: Kit.s24) {
            VStack(alignment: .leading, spacing: Kit.s4) {
                // A page's title is Display, as on every platform
                // (brand/README.md, "Page Head").
                Text(screen.title).kit(.display).foregroundStyle(Kit.text)
                    .accessibilityAddTraits(.isHeader)
                if !screen.subtitle.isEmpty {
                    sentence(screen.subtitle).kit(.body).foregroundStyle(Kit.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            VStack(alignment: .leading, spacing: Kit.s16) {
                FlowBlocks(walk: walk, blocks: screen.blocks)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // Escape on a hardware keyboard steps back where the flow says
        // (`Screen.back`), as Escape does on a desktop and Back on Android.
        .background {
            if let back = screen.back {
                Button("Back") { walk.press(back) }
                    .keyboardShortcut(.escape, modifiers: [])
                    .opacity(0)
                    .accessibilityHidden(true)
            }
        }
        // A screen can follow what the flow does not hear of (Tailscale
        // coming on): read again each second while it shows.
        .onReceive(second) { _ in walk.refresh() }
    }
}

/// One of a flow's buttons, in its role's look.
struct FlowButtonView: View {
    let walk: Walk
    let button: FlowButton
    var fill = true

    var body: some View {
        // Standing alone in a flow, a Quiet button wears the Secondary's
        // outline, as on every platform: bare words read as text
        // (brand/README.md, "Button").
        let kind: ButtonKind
        switch button.role {
        case .primary: kind = .primary
        case .secondary, .close, .done, .destructive, .quiet: kind = .secondary
        case .danger: kind = .danger
        }
        // Every button of a step takes the column's width, so the
        // buttons down a step share one (brand/README.md, "Button Groups
        // and Choice Rows").
        return VStack(alignment: .leading, spacing: Kit.s4) {
            Button(unbroken(button.busy ?? button.label)) { walk.press(button.id) }
                .kitButton(kind, fill: fill, busy: button.busy != nil, destructive: button.role == .destructive)
                // Busy keeps its look and takes no press; only disabled
                // fades (brand/README.md, "Button").
                .disabled(!button.enabled)
                .allowsHitTesting(button.busy == nil)
            if !button.enabled, !button.why.isEmpty {
                sentence(button.why).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// A flow's blocks, top to bottom. A step's heading takes the blocks
/// after it as its content, up to the next step; a Quiet action the flow
/// puts beside a step or a heading rides on its line.
struct FlowBlocks: View {
    let walk: Walk
    let blocks: [Block]

    /// The blocks in runs: a step with its content, or the blocks before
    /// the first step together.
    private var runs: [(step: Block?, blocks: [Block])] {
        var out: [(Block?, [Block])] = []
        for block in blocks {
            if case .step = block {
                out.append((block, []))
            } else if !out.isEmpty {
                out[out.count - 1].1.append(block)
            } else {
                out.append((nil, [block]))
            }
        }
        return out
    }

    var body: some View {
        ForEach(Array(runs.enumerated()), id: \.offset) { _, run in
            if case let .step(number, title, state) = run.step {
                Step(number: Int(number), title: title, state: state) {
                    ForEach(Array(run.blocks.filter(isBeside).enumerated()), id: \.offset) { _, block in
                        BesideActions(walk: walk, block: block)
                    }
                } content: {
                    FlowRun(walk: walk, blocks: run.blocks.filter { !isBeside($0) })
                }
            } else {
                FlowRun(walk: walk, blocks: run.blocks)
            }
        }
    }
}

/// Whether a block is a Quiet action that rides on the line above it.
func isBeside(_ block: Block) -> Bool {
    if case .actions(.beside, _) = block { return true }
    return false
}

/// Blocks in order; a heading followed by a Quiet action beside it shares
/// its line.
private struct FlowRun: View {
    let walk: Walk
    let blocks: [Block]

    /// Each block with what rides beside it.
    private var items: [(block: Block, beside: Block?)] {
        var out: [(Block, Block?)] = []
        var i = 0
        while i < blocks.count {
            if case .heading = blocks[i], i + 1 < blocks.count, isBeside(blocks[i + 1]) {
                out.append((blocks[i], blocks[i + 1]))
                i += 2
            } else {
                out.append((blocks[i], nil))
                i += 1
            }
        }
        return out
    }

    var body: some View {
        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
            if let beside = item.beside, case let .heading(text) = item.block {
                HStack(alignment: .center, spacing: Kit.s8) {
                    Text(unbroken(text)).kit(.heading).foregroundStyle(Kit.text)
                        .accessibilityAddTraits(.isHeader)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    BesideActions(walk: walk, block: beside)
                }
                .padding(.top, Kit.s4)
            } else {
                FlowBlock(walk: walk, block: item.block)
            }
        }
    }
}

/// A Quiet action on the line of a heading or a finished step.
private struct BesideActions: View {
    let walk: Walk
    let block: Block

    var body: some View {
        if case let .actions(_, actions) = block {
            HStack(spacing: Kit.s8) {
                ForEach(Array(actions.enumerated()), id: \.offset) { _, action in
                    Button(unbroken(action.button.busy ?? action.button.label)) { walk.press(action.button.id) }
                        .kitButton(.quiet, busy: action.button.busy != nil)
                        .disabled(!action.button.enabled || action.button.busy != nil)
                }
            }
        }
    }
}

private struct FlowBlock: View {
    let walk: Walk
    let block: Block
    @State private var scanning = false
    @State private var large: LargeCode?
    @Environment(\.accent) private var accent
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        switch block {
        case let .text(text, style):
            sentence(text)
                .kit(style == .body ? .body : .small)
                .foregroundStyle(style == .warning ? Kit.warningText : style == .danger ? Kit.dangerText : Kit.muted)
                .fixedSize(horizontal: false, vertical: true)
        case let .heading(text):
            Text(unbroken(text)).kit(.heading).foregroundStyle(Kit.text)
                .accessibilityAddTraits(.isHeader)
                .padding(.top, Kit.s4)
        case .step:
            // Drawn by `FlowBlocks`, with its content.
            EmptyView()
        case let .field(id, label, value, placeholder, hint, error, kind, enabled, scan, focus):
            VStack(alignment: .leading, spacing: Kit.s12) {
                if let scan {
                    let available = ScanCodeView.canScan
                    VStack(alignment: .leading, spacing: Kit.s4) {
                        Button {
                            scanning = true
                        } label: {
                            Label(scan.label, systemImage: "qrcode.viewfinder")
                        }
                        .kitButton(.secondary, fill: true)
                        .disabled(!enabled || !available)
                        if !available {
                            Text("Camera scanning isn't available on this device.")
                                .kit(.small)
                                .foregroundStyle(Kit.muted)
                        }
                    }
                    .sheet(isPresented: $scanning) {
                        ScanCodeView(words: scan) { found in
                            scanning = false
                            walk.setText(id, found)
                            walk.press("scanned")
                        } typeInstead: {
                            scanning = false
                        }
                        .kitSheet()
                    }
                }
                // Its keyboard and face are its kind's (`FieldKind`); the
                // flow keeps a code in capitals. It takes the keyboard when
                // the flow says the person types here now, unless the
                // camera is the first way in on a phone.
                Field(
                    label: label,
                    text: Binding(get: { value }, set: { walk.setText(id, $0) }),
                    prompt: placeholder, hint: hint.isEmpty ? nil : hint, error: error,
                    mono: kind != .name,
                    url: kind == .address,
                    secure: kind == .secret,
                    capitals: kind == .code,
                    words: kind == .name,
                    autofocus: focus && scan == nil
                )
                .onSubmit { walk.submit() }
                .disabled(!enabled)
            }
        case let .toggle(id, label, detail, on, enabled, why, badge, look, pending):
            toggle(id: id, label: label, detail: enabled || why.isEmpty ? detail : why, on: on, enabled: enabled, pending: pending, badge: badge, look: look)
        case let .code(text, look, big):
            switch look {
            case .join:
                VStack(spacing: Kit.s12) {
                    Button {
                        Haptic.selection()
                        large = big
                    } label: {
                        VStack(spacing: Kit.s16) {
                            Text(text).kit(.pairing).foregroundStyle(Kit.text)
                                .lineLimit(1).minimumScaleFactor(0.5)
                            QRPanel(text: text)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(PressStyle())
                    .disabled(big == nil)
                    .accessibilityLabel("Join Code: \(text)")
                    .accessibilityHint("Shows it large.")
                }
                .frame(maxWidth: .infinity)
                .sheet(item: $large) { LargeCodeSheet(code: $0).kitSheet() }
            case .link:
                InviteLink(link: text, large: big, computer: walk.screen.subtitle)
            case .secret:
                CodeBlock(code: text, large: big)
            case .fingerprint:
                CodeBlock(code: text, fingerprint: true)
            case .command:
                CodeBlock(code: text)
            }
        case let .banner(tone, title, text, buttons):
            FlowBanner(
                tone: tone, title: title, text: text, flowButtons: buttons, walk: walk
            )
            .id(buttons.first.map { "ask:\($0.id)" } ?? "banner:\(title)")
        case let .status(name, lamp, word, text, working):
            statusRow(name: name, lamp: lamp, word: word, text: text, working: working)
        case let .working(text, clock):
            HStack(alignment: .firstTextBaseline, spacing: Kit.s8) {
                KitSpinner(size: 12).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 1 }
                (sentence(text) + Text(clock.map { " \($0)" } ?? "").font(TypeStyle.code.font))
                    .kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        case let .actions(look, actions):
            switch look {
            case .choices:
                // Alternatives: rows of one width, each saying what it does.
                VStack(spacing: Kit.s8) {
                    ForEach(Array(actions.enumerated()), id: \.offset) { _, action in
                        ChoiceRow(walk: walk, button: action.button, text: action.text)
                    }
                }
            case .stack, .fix:
                // Buttons of one width, the column's, each with what it
                // does under it; on a phone what fixes a status is too.
                VStack(alignment: .leading, spacing: Kit.s8) {
                    ForEach(Array(actions.enumerated()), id: \.offset) { _, action in
                        FlowButtonView(walk: walk, button: action.button, fill: true)
                        if !action.text.isEmpty {
                            sentence(action.text).kit(.small).foregroundStyle(Kit.muted)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
            case .beside:
                // Drawn on its heading's or step's line; alone, at the right.
                BesideActions(walk: walk, block: block)
                    .frame(maxWidth: .infinity, alignment: .trailing)
            }
        case let .change(label, was, now):
            HStack(spacing: Kit.s8) {
                Text(label).kit(.small).foregroundStyle(Kit.muted)
                Text(was).kit(.code).foregroundStyle(Kit.muted)
                Text("→").kit(.small).foregroundStyle(Kit.muted)
                Text(now).kit(.code).foregroundStyle(Kit.text)
            }
        case let .activity(row):
            ActivityRowView(row: row)
        case let .radioGroup(_, selected, options):
            radioGroup(selected: selected, options: options)
        case let .segmented(_, selected, options):
            segmented(selected: selected, options: options)
        case let .qrPair(payload, code, status, clock, note, big):
            pairingCard(payload: payload, code: code, status: status, clock: clock, note: note, big: big)
        case let .disclosure(id, title, summary, lines, code, button):
            DisclosureBlockView(
                walk: walk,
                title: title,
                summary: summary,
                lines: lines,
                code: code,
                button: button
            )
            .id(id)
        case let .permission(id, name, holder, lamp, word, text, working, path, command, buttons):
            permissionRow(name: name, holder: holder, lamp: lamp, word: word, text: text, working: working, path: path, command: command, buttons: buttons)
                .id(id)
        case .divider:
            Rectangle().fill(Kit.border).frame(height: Kit.border1)
        }
    }

    /// One permission on every platform (brand/README.md, "Parity", Permission Row): the
    /// status row, the program to add and a command each with Copy, then what fixes it.
    @ViewBuilder
    private func permissionRow(
        name: String, holder: String, lamp: LampKind, word: String, text: String,
        working: Bool, path: String, command: String, buttons: [FlowButton]
    ) -> some View {
        VStack(alignment: .leading, spacing: Kit.s8) {
            let mark = Group {
                if working {
                    HStack(spacing: Kit.s8) {
                        KitSpinner(size: 12)
                        Text(unbroken(word)).kit(.status).foregroundStyle(Kit.text)
                    }
                } else {
                    Status(kind: lamp, word: unbroken(word))
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .firstTextBaseline, spacing: Kit.s12) {
                    badged(name, badge: holder, enabled: true)
                    Spacer(minLength: Kit.s8)
                    mark
                }
                VStack(alignment: .leading, spacing: Kit.s4) {
                    badged(name, badge: holder, enabled: true)
                    mark
                }
            }
            .accessibilityElement(children: .combine)
            if !text.isEmpty {
                sentence(text).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !path.isEmpty {
                CodeBlock(code: path)
            }
            if !command.isEmpty {
                CodeBlock(code: command)
            }
            if !buttons.isEmpty {
                VStack(alignment: .leading, spacing: Kit.s8) {
                    ForEach(Array(buttons.enumerated()), id: \.offset) { _, button in
                        FlowButtonView(walk: walk, button: button, fill: true)
                    }
                }
            }
        }
    }

    /// One status row on every platform (brand/README.md, "Parity", Status Row).
    @ViewBuilder
    private func statusRow(name: String, lamp: LampKind, word: String, text: String, working: Bool) -> some View {
        // One status row on every platform: the name at the left, its
        // lamp (or the spinner) and word at the right, what it means
        // under them; the two stack where they don't fit side by side.
        VStack(alignment: .leading, spacing: Kit.s4) {
            let mark = Group {
                if working {
                    HStack(spacing: Kit.s8) {
                        KitSpinner(size: 12)
                        Text(unbroken(word)).kit(.status).foregroundStyle(Kit.text)
                    }
                } else {
                    Status(kind: lamp, word: unbroken(word))
                }
            }
            if name.isEmpty {
                mark
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: Kit.s12) {
                        Text(unbroken(name)).kit(.label).foregroundStyle(Kit.text)
                        Spacer(minLength: Kit.s8)
                        mark
                    }
                    VStack(alignment: .leading, spacing: Kit.s4) {
                        Text(unbroken(name)).kit(.label).foregroundStyle(Kit.text)
                        mark
                    }
                }
            }
            if !text.isEmpty {
                sentence(text).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .accessibilityElement(children: .combine)
    }

    /// One choice of several, each a row with its radio mark (brand/README.md, "Parity", Radio Group).
    @ViewBuilder
    private func radioGroup(selected: String, options: [RadioOption]) -> some View {
        VStack(alignment: .leading, spacing: Kit.s8) {
            ForEach(options, id: \.id) { opt in
                let chosen = opt.id == selected
                Button {
                    if opt.enabled, !chosen {
                        Haptic.selection()
                        walk.press(opt.id)
                    }
                } label: {
                    HStack(alignment: .top, spacing: Kit.s12) {
                        ZStack {
                            Circle()
                                .fill(chosen ? Color.accentColor : Kit.surface)
                                .overlay(
                                    Circle().stroke(chosen ? Color.accentColor : Kit.borderStrong, lineWidth: 1.5)
                                )
                                .frame(width: 18, height: 18)
                            if chosen {
                                Circle()
                                    .fill(Color(uiColor: KitUI.onAccent))
                                    .frame(width: 7, height: 7)
                            }
                        }
                        .padding(.top, 2)
                        // The badge rides on the label's line, so the
                        // description keeps the row's whole width.
                        VStack(alignment: .leading, spacing: Kit.s2) {
                            badged(opt.label, badge: opt.badge, enabled: opt.enabled)
                            if !opt.detail.isEmpty {
                                sentence(opt.detail).kit(.small).foregroundStyle(Kit.muted)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(minHeight: Kit.control)
                    .contentShape(Rectangle())
                    .opacity(opt.enabled ? 1 : Kit.disabledOpacity)
                }
                .buttonStyle(PressStyle())
                .disabled(!opt.enabled)
                .accessibilityAddTraits(chosen ? .isSelected : [])
            }
        }
    }

    /// A few choices side by side, one chosen (brand/README.md, "Parity", Segmented).
    @ViewBuilder
    private func segmented(selected: String, options: [SegmentOption]) -> some View {
        let innerRadius = Kit.concentric(Kit.radiusControl, Kit.s4)
        HStack(spacing: Kit.s4) {
            ForEach(options, id: \.id) { opt in
                let chosen = opt.id == selected
                Button {
                    if opt.enabled, !chosen {
                        Haptic.selection()
                        walk.press(opt.id)
                    }
                } label: {
                    Text(opt.label)
                        .kit(.label)
                        .foregroundStyle(chosen ? accent.onAccent : (opt.enabled ? Kit.text : Kit.muted))
                        .lineLimit(1)
                        .minimumScaleFactor(0.8)
                        .frame(maxWidth: .infinity, minHeight: Kit.control)
                        .padding(.horizontal, Kit.s8)
                        // The chosen one takes the accent's fill, as a switch
                        // that is on does: never mistaken for focus.
                        .background(
                            chosen ? accent.accent : Color.clear,
                            in: Kit.continuous(innerRadius)
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(PressStyle())
                .disabled(!opt.enabled)
                .accessibilityAddTraits(chosen ? .isSelected : [])
            }
        }
        .padding(Kit.s4)
        .background(Kit.sunken, in: Kit.continuous(Kit.radiusControl))
        .overlay(Kit.continuous(Kit.radiusControl).stroke(Kit.border, lineWidth: Kit.border1))
    }

    /// A join code to scan or type, with what the other device has done (brand/README.md, "Parity", Pairing Card).
    @ViewBuilder
    private func pairingCard(payload: String, code: String, status: String, clock: String?, note: String, big: LargeCode?) -> some View {
        VStack(alignment: .leading, spacing: Kit.s12) {
            VStack(spacing: Kit.s16) {
                if !payload.isEmpty {
                    Button {
                        Haptic.selection()
                        large = big
                    } label: {
                        QRPanel(text: payload)
                    }
                    .buttonStyle(PressStyle())
                    .accessibilityLabel("Join QR Code")
                    .accessibilityHint("Shows it large.")
                }
                if !code.isEmpty {
                    HStack(alignment: .center, spacing: Kit.s8) {
                        Button {
                            Haptic.selection()
                            large = big
                        } label: {
                            HStack(spacing: Kit.s8) {
                                Text(code)
                                    .kit(.code)
                                    .foregroundStyle(Kit.text)
                                    .fixedSize(horizontal: false, vertical: true)
                                Image(systemName: "viewfinder")
                                    .font(.system(size: 12, weight: .medium))
                                    .foregroundStyle(Kit.muted)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(PressStyle())
                        .accessibilityLabel("Join Code: \(code)")
                        .accessibilityHint("Shows it large.")
                        CopyButton(text: code)
                            .padding(.vertical, -(Kit.control - Kit.controlInline) / 2)
                    }
                    .padding(.horizontal, Kit.s16)
                    .padding(.vertical, Kit.s12)
                    .background(Kit.surface, in: Kit.continuous(Kit.radiusControl))
                    .overlay(Kit.continuous(Kit.radiusControl).strokeBorder(Kit.border, lineWidth: Kit.border1))
                }
                if !status.isEmpty || clock != nil {
                    HStack(alignment: .firstTextBaseline, spacing: Kit.s8) {
                        KitSpinner(size: 12).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 1 }
                        (sentence(status) + Text(clock.map { " \($0)" } ?? "").font(TypeStyle.code.font))
                            .kit(.small).foregroundStyle(Kit.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .frame(maxWidth: .infinity, alignment: .center)
                }
            }
            .padding(Kit.s20)
            .frame(maxWidth: .infinity)
            .background(Kit.sunken, in: Kit.continuous(Kit.radiusPanel))
            .overlay(Kit.continuous(Kit.radiusPanel).strokeBorder(Kit.border, lineWidth: Kit.border1))
            if !note.isEmpty {
                sentence(note).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .frame(maxWidth: .infinity)
        .sheet(item: $large) { LargeCodeSheet(code: $0).kitSheet() }
    }

    /// A label with its badge ("Recommended") after it on its line, or
    /// under it when the two don't fit side by side.
    @ViewBuilder
    private func badged(_ label: String, badge: String, enabled: Bool) -> some View {
        let name = Text(unbroken(label)).kit(.label).foregroundStyle(enabled ? Kit.text : Kit.muted)
        if badge.isEmpty {
            name.fixedSize(horizontal: false, vertical: true)
        } else {
            let chip = Text(unbroken(badge))
                .kit(.status)
                .foregroundStyle(Kit.muted)
                .lineLimit(1)
                .fixedSize()
                .padding(.horizontal, Kit.s8)
                .padding(.vertical, 2)
                .background(Kit.sunken, in: Kit.continuous(Kit.radiusKey))
                .overlay(Kit.continuous(Kit.radiusKey).strokeBorder(Kit.border, lineWidth: Kit.border1))
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .center, spacing: Kit.s8) {
                    name.fixedSize()
                    chip
                }
                VStack(alignment: .leading, spacing: Kit.s4) {
                    name.fixedSize(horizontal: false, vertical: true)
                    chip
                }
            }
        }
    }

    @ViewBuilder
    private func toggle(id: String, label: String, detail: String, on: Bool, enabled: Bool, pending: Bool, badge: String, look: ToggleLook) -> some View {
        let words = VStack(alignment: .leading, spacing: Kit.s2) {
            badged(label, badge: look == .check ? badge : "", enabled: enabled || !badge.isEmpty)
            if !detail.isEmpty {
                sentence(detail).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        if look == .`switch` {
            // While the change is on its way, the spinner in the thumb and
            // no press, as on every platform.
            Toggle(isOn: Binding(get: { on }, set: { walk.setOn(id, $0) })) {
                words
            }
            .toggleStyle(KitToggleStyle(pending: pending))
            .disabled(!enabled)
        } else {
            // A row with a check box: a whole-row target, the kit's way of
            // choosing more than one.
            Button {
                Haptic.selection()
                walk.setOn(id, !on)
            } label: {
                HStack(alignment: .top, spacing: Kit.s12) {
                    Image(systemName: on ? "checkmark.square.fill" : "square")
                        .font(.system(size: 18))
                        .foregroundStyle(on ? Color.accentColor : Kit.borderStrong)
                    words
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(minHeight: Kit.control)
                .contentShape(Rectangle())
            }
            .buttonStyle(PressStyle())
            .disabled(!enabled)
            .accessibilityAddTraits(on ? .isSelected : [])
        }
    }
}

/// One of a step's alternatives (Start a New Fleet, Join a Fleet, Use
/// Recovery Code…): a row the column's width, its label and what it does
/// under it, and a chevron; every row of a list the same width
/// (brand/README.md, "Button Groups and Choice Rows"). The Primary one
/// has the accent fill, the others the Secondary's surface and border.
struct ChoiceRow: View {
    let label: String
    let text: String
    var role: ButtonRole = .secondary
    var busy: String? = nil
    var enabled = true
    var why = ""
    let press: () -> Void
    @Environment(\.accent) private var accent

    var body: some View {
        let primary = role == .primary
        let title: Color = primary
            ? accent.onAccent : (role == .destructive || role == .danger ? Kit.dangerText : Kit.text)
        let detail: Color = primary ? accent.onAccent.opacity(Double(Tokens.Opacity.onAccentDetail)) : Kit.muted
        VStack(alignment: .leading, spacing: Kit.s4) {
            Button {
                Haptic.selection()
                press()
            } label: {
                HStack(alignment: .center, spacing: Kit.s12) {
                    VStack(alignment: .leading, spacing: Kit.s2) {
                        Text(unbroken(busy ?? label)).kit(.label).foregroundStyle(title)
                            .fixedSize(horizontal: false, vertical: true)
                        if !text.isEmpty {
                            sentence(text).kit(.small).foregroundStyle(detail)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    if busy != nil {
                        KitSpinner(size: 12, color: title)
                    } else {
                        Image(systemName: "chevron.right")
                            .font(.system(size: Kit.icon * 0.8, weight: .semibold))
                            .frame(width: Kit.icon, height: Kit.icon)
                            .foregroundStyle(primary ? accent.onAccent : Kit.muted)
                            .accessibilityHidden(true)
                    }
                }
                .padding(.horizontal, Kit.s16)
                .padding(.vertical, Kit.s12)
                .frame(maxWidth: .infinity, minHeight: Kit.choiceRowMin, alignment: .leading)
            }
            .buttonStyle(ChoiceRowStyle(primary: primary))
            .disabled(!enabled)
            .allowsHitTesting(busy == nil)
            .accessibilityElement(children: .combine)
            .accessibilityHint(text)
            if !enabled, !why.isEmpty {
                sentence(why).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

extension ChoiceRow {
    /// A flow's choice: its button, and what it does.
    init(walk: Walk, button: FlowButton, text: String) {
        self.init(
            label: button.label, text: text, role: button.role, busy: button.busy,
            enabled: button.enabled, why: button.why, press: { walk.press(button.id) })
    }
}

/// A choice row's surface: the accent for the Primary one, else the
/// surface with the strong border; pressed, one step darker; disabled,
/// faded. The control's 8 corner.
private struct ChoiceRowStyle: ButtonStyle {
    let primary: Bool
    @Environment(\.accent) private var accent
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let pressed = configuration.isPressed
        let shape = Kit.continuous(Kit.radiusControl)
        configuration.label
            .background(
                primary ? (pressed ? accent.hover : accent.accent) : (pressed ? Kit.rowHover : Kit.surface),
                in: shape
            )
            .overlay {
                if !primary {
                    shape.strokeBorder(Kit.borderStrong, lineWidth: Kit.border1)
                }
            }
            .contentShape(shape)
            .opacity(enabled ? 1 : Kit.disabledOpacity)
            .kitPress(pressed)
    }
}

/// An invite link to hand over (brand/README.md, "Invite Link"): its QR
/// code, which a tap shows large, and Copy Link and Share… side by side.
struct InviteLink: View {
    let link: String
    let large: LargeCode?
    /// Whose computer, for what Share sends with the link.
    var computer = ""
    @State private var showing: LargeCode?
    @State private var copied = false

    var body: some View {
        VStack(spacing: Kit.s16) {
            Button {
                Haptic.selection()
                showing = large
            } label: {
                QRPanel(text: link)
            }
            .buttonStyle(PressStyle())
            .disabled(large == nil)
            .accessibilityLabel("QR Code of the Invite Link")
            .accessibilityHint("Shows it large.")
            ButtonRow {
                Button {
                    UIPasteboard.general.string = link
                    Haptic.selection()
                    withAnimation(Motion.animation(.state)) { copied = true }
                    DispatchQueue.main.asyncAfter(deadline: .now() + Motion.copiedMs / 1000) {
                        withAnimation(Motion.animation(.state)) { copied = false }
                    }
                } label: {
                    Label(copied ? "Copied" : "Copy Link", systemImage: copied ? "checkmark" : "doc.on.doc")
                }
                .kitButton(.secondary, fill: true)
                ShareLink(item: inviteShareText(link: link, computer: computer)) {
                    Label("Share…", systemImage: "square.and.arrow.up")
                }
                .kitButton(.secondary, fill: true)
            }
            // The link itself is never shown: a key to hand over, not words
            // to read. Copy Link and Share carry it.
        }
        .frame(maxWidth: .infinity)
        .sheet(item: $showing) { LargeCodeSheet(code: $0).kitSheet() }
    }
}

/// What a flow says for as long as it is true: on the surface, its tone
/// in the mark, a title, what is wrong, and what fixes it: one button, or
/// an answer and its other way side by side (`ButtonRow`). One the person
/// may put away has the close mark at its corner.
struct FlowBanner: View {
    let tone: Tone
    let title: String
    let text: String
    var action: String?
    var flowButtons: [FlowButton] = []
    var walk: Walk? = nil
    var dismiss: (() -> Void)? = nil
    var perform: () -> Void = {}

    /// Its mark: the lamp of its tone, or the spinner (`nil`) while
    /// something runs.
    private var lamp: LampKind? {
        switch tone {
        case .live: return .live
        case .good: return .good
        case .working: return nil
        case .warning: return .warning
        case .danger: return .failed
        }
    }

    var body: some View {
        KitBanner(lamp: lamp, title: title, dismiss: dismiss) {
            if !text.isEmpty {
                sentence(text).kit(.small).foregroundStyle(Kit.muted)
                    .textSelection(.enabled)
            }
        } button: {
            if let walk, !flowButtons.isEmpty {
                // The main one last, at the right, as in a dialog.
                ButtonRow {
                    ForEach(Array(flowButtons.reversed().enumerated()), id: \.offset) { _, button in
                        FlowButtonView(walk: walk, button: button, fill: true)
                    }
                }
            } else if let action {
                Button(action, action: perform).kitButton(.secondary)
            }
        }
    }
}

/// One logged action: which device did what, how it ended, from where
/// and when, and who else holds the entry.
private struct ActivityRowView: View {
    let row: ActivityRow

    /// The kit's one clock, in this device's time: "Nov 19, 14:02", as
    /// the desktop app writes it.
    private var time: String {
        guard row.when > 0 else { return row.time }
        let date = Date(timeIntervalSince1970: TimeInterval(row.when))
        return "\(date.formatted(.dateTime.month(.abbreviated).day())), \(clock(date, seconds: false))"
    }

    /// One row of a list, as on every platform: no card of its own (a
    /// list is a list), Done as the quiet passed mark.
    var body: some View {
        VStack(alignment: .leading, spacing: Kit.s4) {
            HStack(alignment: .firstTextBaseline, spacing: Kit.s8) {
                Text(row.title).kit(.label).foregroundStyle(Kit.text)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: Kit.s8)
                Status(kind: row.lamp ?? .good, word: row.word)
            }
            Text("\(row.from), \(time).").kit(.small).foregroundStyle(Kit.muted)
            if !row.code.isEmpty {
                Text(row.code).kit(.code).foregroundStyle(Kit.text)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !row.why.isEmpty {
                sentence(row.why).kit(.small)
                    .foregroundStyle(row.lamp == .failed ? Kit.dangerText : Kit.warningText)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !row.kept.isEmpty {
                Text(row.kept).kit(.small)
                    .foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !row.dispute.isEmpty {
                sentence(row.dispute).kit(.small).foregroundStyle(Kit.dangerText)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// The camera, reading QR codes until one is what the field takes. The
/// system's data scanner; Add offers it only where the device has a
/// camera it can use.
struct ScanCodeView: View {
    let words: Scan
    let found: (String) -> Void
    /// Back to the field, to type what the camera can't read.
    var typeInstead: (() -> Void)?
    @Environment(\.dismiss) private var dismiss
    @State private var deniedHeight: CGFloat = 0
    @State private var wrong = false
    @State private var wrongToken = 0
    @State private var torchOn = false
    @State private var cameraStatus = AVCaptureDevice.authorizationStatus(for: .video)

    private var hasTorch: Bool {
        AVCaptureDevice.default(for: .video)?.hasTorch == true
    }

    private func setTorch(_ on: Bool) {
        guard let device = AVCaptureDevice.default(for: .video), device.hasTorch else { return }
        do {
            try device.lockForConfiguration()
            device.torchMode = on ? .on : .off
            device.unlockForConfiguration()
            torchOn = on
        } catch {}
    }

    var body: some View {
        NavigationStack {
            Group {
                if cameraStatus == .denied || cameraStatus == .restricted {
                    ScrollView {
                        EmptyState(
                            title: "The Camera Is Off for Pace Remote",
                            text: "Allow the camera in the Settings app to scan a code, or type the code instead."
                        ) {
                            if let typeInstead {
                                Button("Type the Code Instead", action: typeInstead)
                                    .kitButton(.primary, fill: true)
                            }
                            if let url = URL(string: UIApplication.openSettingsURLString) {
                                Button("Open Settings") {
                                    UIApplication.shared.open(url)
                                }
                                .kitButton(.secondary, fill: true)
                            }
                        }
                        .kitSheetPage()
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { deniedHeight = $0 }
                    }
                    .scrollBounceBehavior(.basedOnSize)
                    .background(Kit.background)
                } else if cameraStatus == .notDetermined {
                    VStack(spacing: Kit.s12) {
                        ProgressView()
                        Text("Requesting camera access…").kit(.small).foregroundStyle(Kit.muted)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Kit.background)
                } else {
                    ZStack(alignment: .bottom) {
                        Scanner(takes: words.takes) { payload in
                            // What the field takes: a join code, or an invite.
                            if let code = scanReads(takes: words.takes, text: payload) {
                                setTorch(false)
                                Haptic.success()
                                found(code)
                            } else {
                                Haptic.error()
                                wrong = true
                                wrongToken += 1
                            }
                        }
                        .ignoresSafeArea()
                        ViewfinderReticle()
                            .allowsHitTesting(false)
                        if wrong {
                            Notice(lamp: .warning, text: words.wrongTitle, detail: words.wrongText)
                                .padding(Kit.s16)
                                .transition(Motion.arrive)
                        }
                    }
                }
            }
            .kitSheetBar()
            .navigationTitle(words.label)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                .kitFlat()
                if hasTorch, cameraStatus == .authorized {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button {
                            Haptic.selection()
                            setTorch(!torchOn)
                        } label: {
                            Image(systemName: torchOn ? "flashlight.on.fill" : "flashlight.off.fill")
                        }
                        .accessibilityLabel(torchOn ? "Turn Flashlight Off" : "Turn Flashlight On")
                    }
                    .kitFlat()
                }
            }
            .task {
                if cameraStatus == .notDetermined {
                    let granted = await AVCaptureDevice.requestAccess(for: .video)
                    cameraStatus = granted ? .authorized : AVCaptureDevice.authorizationStatus(for: .video)
                }
            }
            .task(id: wrongToken) {
                guard wrongToken > 0 else { return }
                try? await Task.sleep(for: .seconds(3))
                if !Task.isCancelled { wrong = false }
            }
            .onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in
                cameraStatus = AVCaptureDevice.authorizationStatus(for: .video)
            }
            .onDisappear { setTorch(false) }
        }
        .modifier(ScannerDetents(denied: cameraStatus == .denied || cameraStatus == .restricted, height: deniedHeight))
    }

    /// Whether this device has hardware scanner support. Do not require
    /// `isAvailable` here, because iOS sets `isAvailable = false` when camera
    /// permission is denied — which would hide the "Open Settings" recovery view.
    static var canScan: Bool {
        DataScannerViewController.isSupported
    }
}

/// The camera at the sheet's full height; the sheet that says the camera
/// is off, only as tall as what it says.
private struct ScannerDetents: ViewModifier {
    let denied: Bool
    let height: CGFloat

    func body(content: Content) -> some View {
        if denied { content.fittedDetent(height) } else { content.presentationDetents([.large]) }
    }
}

/// Centered corner-bracket reticle over the live camera preview.
private struct ViewfinderReticle: View {
    private let boxSize: CGFloat = 240
    private let corner: CGFloat = 28
    private let stroke: CGFloat = 3.5

    var body: some View {
        GeometryReader { geo in
            let rect = CGRect(
                x: (geo.size.width - boxSize) / 2,
                y: (geo.size.height - boxSize) / 2,
                width: boxSize,
                height: boxSize
            )
            ZStack {
                Path { path in
                    path.addRect(CGRect(origin: .zero, size: geo.size))
                    path.addRoundedRect(in: rect, cornerSize: CGSize(width: 18, height: 18))
                }
                .fill(Kit.scanScrim, style: FillStyle(eoFill: true))

                Canvas { ctx, _ in
                    let r: CGFloat = 18
                    let l = corner
                    var p = Path()
                    // Top-left
                    p.move(to: CGPoint(x: rect.minX, y: rect.minY + l))
                    p.addLine(to: CGPoint(x: rect.minX, y: rect.minY + r))
                    p.addQuadCurve(to: CGPoint(x: rect.minX + r, y: rect.minY), control: CGPoint(x: rect.minX, y: rect.minY))
                    p.addLine(to: CGPoint(x: rect.minX + l, y: rect.minY))
                    // Top-right
                    p.move(to: CGPoint(x: rect.maxX - l, y: rect.minY))
                    p.addLine(to: CGPoint(x: rect.maxX - r, y: rect.minY))
                    p.addQuadCurve(to: CGPoint(x: rect.maxX, y: rect.minY + r), control: CGPoint(x: rect.maxX, y: rect.minY))
                    p.addLine(to: CGPoint(x: rect.maxX, y: rect.minY + l))
                    // Bottom-right
                    p.move(to: CGPoint(x: rect.maxX, y: rect.maxY - l))
                    p.addLine(to: CGPoint(x: rect.maxX, y: rect.maxY - r))
                    p.addQuadCurve(to: CGPoint(x: rect.maxX - r, y: rect.maxY), control: CGPoint(x: rect.maxX, y: rect.maxY))
                    p.addLine(to: CGPoint(x: rect.maxX - l, y: rect.maxY))
                    // Bottom-left
                    p.move(to: CGPoint(x: rect.minX + l, y: rect.maxY))
                    p.addLine(to: CGPoint(x: rect.minX + r, y: rect.maxY))
                    p.addQuadCurve(to: CGPoint(x: rect.minX, y: rect.maxY - r), control: CGPoint(x: rect.minX, y: rect.maxY))
                    p.addLine(to: CGPoint(x: rect.minX, y: rect.maxY - l))

                    ctx.stroke(p, with: .color(Kit.scanReticle), style: StrokeStyle(lineWidth: stroke, lineCap: .round, lineJoin: .round))
                }
                .shadow(color: Kit.scanReticleShadow, radius: 4, y: 1)
            }
        }
        // The window and its corners are measured in one frame, the camera's
        // whole area: a scrim alone past the safe area put its window a
        // status bar's height above the corners.
        .ignoresSafeArea()
    }
}

private struct Scanner: UIViewControllerRepresentable {
    let takes: ScanKind
    let read: (String) -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            qualityLevel: .balanced,
            isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        try? scanner.startScanning()
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(takes: takes, read: read) }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let takes: ScanKind
        let read: (String) -> Void
        private var done = false

        init(takes: ScanKind, read: @escaping (String) -> Void) {
            self.takes = takes
            self.read = read
        }

        func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            for case let .barcode(code) in items {
                guard !done, let payload = code.payloadStringValue else { continue }
                if scanReads(takes: takes, text: payload) != nil {
                    done = true
                    scanner.stopScanning()
                }
                read(payload)
            }
        }
    }
}

private struct DisclosureBlockView: View {
    let walk: Walk
    let title: String
    let summary: String
    let lines: [DisclosureLine]
    let code: String?
    let button: FlowButton?
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.s8) {
            Button {
                Haptic.selection()
                withAnimation(Motion.animation(.move)) {
                    expanded.toggle()
                }
            } label: {
                HStack(spacing: Kit.s8) {
                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(Kit.muted)
                        .frame(width: 14)
                    Text(unbroken(title)).kit(.label).foregroundStyle(Kit.text)
                    Spacer(minLength: Kit.s8)
                    if !summary.isEmpty {
                        Text(summary).kit(.small).foregroundStyle(Kit.muted)
                            .lineLimit(1)
                    }
                }
                .frame(minHeight: Kit.control)
                .contentShape(Rectangle())
            }
            .buttonStyle(PressStyle())

            if expanded {
                VStack(alignment: .leading, spacing: Kit.s8) {
                    ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                        HStack(alignment: .firstTextBaseline, spacing: Kit.s8) {
                            if let lamp = line.lamp {
                                Status(kind: lamp, word: line.label)
                            } else if !line.label.isEmpty {
                                Text(line.label).kit(.label).foregroundStyle(Kit.text)
                            }
                            if !line.value.isEmpty {
                                Text(line.value)
                                    .kit(line.code ? .code : .small)
                                    .foregroundStyle(Kit.muted)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                    if let code {
                        CodeBlock(code: code)
                    }
                    if let button {
                        FlowButtonView(walk: walk, button: button, fill: true)
                    }
                }
                .padding(Kit.s12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Kit.sunken, in: Kit.continuous(Kit.radiusControl))
                .overlay(Kit.continuous(Kit.radiusControl).stroke(Kit.border, lineWidth: Kit.border1))
            }
        }
    }
}
