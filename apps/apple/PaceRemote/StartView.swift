import SwiftUI

/// What stands in the pages' place while there is no fleet to show: first
/// run, a guest's visit that ended, a device its fleet removed, and a start
/// that failed.
struct StartView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var workspace: Workspace
    @EnvironmentObject private var posture: Posture
    @Environment(\.verticalSizeClass) private var height

    /// Whether this is what to show, not the pages.
    static func shows(_ model: AppModel) -> Bool {
        model.startupError != nil || model.removal != nil || model.setup != nil
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.s16) {
                    if let removal = model.removal {
                        PageHeader(removal.replaced ? "Replaced in Your Fleet" : "Removed From Your Fleet")
                    }
                    // A visit open behind this page, and the way back to it.
                    if !workspace.view.items.isEmpty {
                        OpenBehind(says: workspace.view.summary) { workspace.shown = true }
                    }
                    if let problem = model.problem {
                        Banner(kind: .danger, text: problem, action: "Close") { model.problem = nil }
                    }
                    content
                }
                .kitPage()
            }
            .revealsFields(proxy)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Kit.background.ignoresSafeArea())
        // First run's step actions, under a thumb; held sideways, in the page
        // under the step, so the keyboard leaves room for the field being
        // typed in.
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if let setup = model.setup, model.removal == nil, model.startupError == nil, model.visitEnded == nil,
                !posture.short(height)
            {
                SetupFooter(walk: setup)
            }
        }
        .statusBarScrim()
    }

    @ViewBuilder private var content: some View {
        if let error = model.startupError {
            EmptyState(title: "Pace Remote Can't Start", text: error, lamp: .failed) {}
        } else if let removal = model.removal {
            RemovedFromFleet(removal: removal) {
                model.rejoin = true
                model.leaveFleet()
            } leave: {
                model.leaveFleet()
            } useCode: {
                model.start(.useRecoveryCode)
            }
        } else if model.setup != nil, model.sheet?.joins == true {
            // Joining as a guest on a device in no fleet: the sheet is
            // the only thing to read, over neither setup nor the last
            // visit's end.
            Logo(height: 32)
                .padding(.top, Kit.s24)
        } else if let ended = model.visitEnded, model.setup != nil {
            // A guest's visit is over: what happened, and the way back
            // in while the invite lasts, never the setup of a fleet it
            // never asked for.
            VStack(alignment: .leading, spacing: Kit.s24) {
                Logo(height: 32)
                    .padding(.top, Kit.s24)
                VStack(alignment: .leading, spacing: Kit.s8) {
                    Text(ended.words.title).kit(.display).foregroundStyle(Kit.text)
                        .accessibilityAddTraits(.isHeader)
                    sentence(ended.words.detail).kit(.body).foregroundStyle(Kit.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                VStack(spacing: Kit.s8) {
                    if ended.words.joinAgain {
                        // Cancel comes back here: the visit's end is
                        // what this device last did.
                        Button("Join Again") { model.start(.joinAsGuest(link: ended.link)) }
                        .kitButton(.primary, fill: true)
                    }
                    Button("Set Up This \(ThisDevice.title)") { model.visitEnded = nil }
                        .kitButton(ended.words.joinAgain ? .secondary : .primary, fill: true)
                }
            }
        } else if let setup = model.setup {
            // First run: the flow every app draws, with generous top
            // breathing room now that the navigation bar is hidden.
            VStack(alignment: .leading, spacing: Kit.s24) {
                Logo(height: 32)
                    .padding(.top, Kit.s24)
                FlowPage(walk: setup)
                if posture.short(height) {
                    SetupFooter(walk: setup, inPage: true)
                }
            }
        }
    }
}

/// What is open behind a page that has no card for it, and the way back.
struct OpenBehind: View {
    let says: String
    let show: () -> Void

    var body: some View {
        Button(action: show) {
            HStack(spacing: Kit.s12) {
                Lamp(kind: .live)
                Text(says).kit(.label).foregroundStyle(Kit.text).lineLimit(2)
                Spacer(minLength: Kit.s8)
                Text(openWords().show).kit(.label).foregroundStyle(Kit.text)
                Image(systemName: "arrow.right")
                    .font(.system(size: Kit.icon, weight: .regular))
                    .foregroundStyle(Kit.muted)
            }
        }
        .buttonStyle(CardButtonStyle())
    }
}

/// First run's step actions at the foot of the Fleet page.
private struct SetupFooter: View {
    @ObservedObject var walk: Walk
    /// Drawn in the page, under the step, rather than pinned at its foot.
    var inPage = false

    var body: some View {
        if inPage {
            VStack(spacing: Kit.s8) {
                ForEach(walk.screen.buttons, id: \.id) { button in
                    FlowButtonView(walk: walk, button: button, fill: true)
                }
            }
        } else {
            FlowFooter(walk: walk, buttons: walk.screen.buttons)
        }
    }
}

/// A device the fleet removed or replaced (brand/README.md, and the
/// desktop app's screen of the same name): what happened and when this
/// device learned of it, that its key opens nothing there now, and the
/// ways on. Joining again is a new pairing, by the code this device shows,
/// which an admin device types or scans.
private struct RemovedFromFleet: View {
    let removal: FleetRemoval
    let joinAgain: () -> Void
    let leave: () -> Void
    let useCode: () -> Void
    @State private var confirmLeave = false

    init(
        removal: FleetRemoval, joinAgain: @escaping () -> Void,
        leave: @escaping () -> Void, useCode: @escaping () -> Void
    ) {
        self.removal = removal
        self.joinAgain = joinAgain
        self.leave = leave
        self.useCode = useCode
    }

    private var what: String {
        let fleet = "`\(groupedFleetId(id: removal.fleetId))`"
        let when = removal.learned.map { secs -> String in
            let date = Date(timeIntervalSince1970: TimeInterval(secs))
            // The kit's one clock: "Nov 19, 14:02", 24-hour everywhere.
            return " on \(date.formatted(.dateTime.month(.abbreviated).day())), \(clock(date, seconds: false))"
        } ?? ""
        if removal.takenOverAs != nil {
            let who = removal.name ?? "This \(ThisDevice.word)"
            return "\(who) was left out of fleet \(fleet) when it was taken over with its recovery code. This \(ThisDevice.word) learned of it\(when)."
        }
        switch (removal.name, removal.replaced) {
        case let (name?, true):
            return "Another device took \(name)'s place in fleet \(fleet). This device learned of it\(when)."
        case let (name?, false):
            return "\(name) was removed from fleet \(fleet) by an admin device. This device learned of it\(when)."
        default:
            return "This device was removed from fleet \(fleet) by an admin device, and learned of it\(when)."
        }
    }

    /// Who could have done it, by what this device checked: a take-over
    /// only the recovery code makes, or a removal any root key signs.
    private var wasntYou: String {
        if removal.takenOverAs == nil {
            return "Only a device with the fleet key can remove one. If none of yours did, someone else has that key. With the recovery code, this \(ThisDevice.word) takes the fleet back with a new key, and the old one stops working."
        }
        if removal.newCode {
            return "Only the recovery code takes over a fleet, so whoever did has it, and made a new one. The code you have no longer works. Start a new fleet."
        }
        return "Only the recovery code takes over a fleet, so whoever did has it. Yours still works: this \(ThisDevice.word) takes the fleet back as an admin device, with a new key."
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.s24) {
            sentence(what).kit(.body).foregroundStyle(Kit.muted)
                .fixedSize(horizontal: false, vertical: true)
            Card {
                VStack(alignment: .leading, spacing: Kit.s8) {
                    Status(kind: .failed, word: "Not in Your Fleet")
                    Text("Its key no longer works in that fleet.")
                        .kit(.body).foregroundStyle(Kit.text)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(removal.takenOverAs != nil
                        ? "Removed using your recovery code. This device can no longer connect to that fleet."
                        : "Removed by an admin device. This device can no longer connect to that fleet.")
                        .kit(.small).foregroundStyle(Kit.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            // A removal the owner did not make: the fleet's root key is in
            // other hands, and the recovery code outranks it.
            VStack(alignment: .leading, spacing: Kit.s12) {
                Text("If It Wasn't You").kit(.heading).foregroundStyle(Kit.text)
                    .accessibilityAddTraits(.isHeader)
                Text(wasntYou)
                    .kit(.body).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                if !removal.newCode {
                    Button("Use Recovery Code…", action: useCode).kitButton(.secondary, fill: true)
                }
            }
            VStack(alignment: .leading, spacing: Kit.s12) {
                Text("Coming Back").kit(.heading).foregroundStyle(Kit.text)
                    .accessibilityAddTraits(.isHeader)
                Text("It needs a new code: this \(ThisDevice.word) shows one, and an admin device adds it again.")
                    .kit(.body).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                Button("Join Again", action: joinAgain).kitButton(.primary, fill: true)
                Text("Forgets the old fleet here first, then shows the ways to join.")
                    .kit(.small).foregroundStyle(Kit.muted)
                Button("Leave the Fleet…") { confirmLeave = true }
                    .kitButton(.secondary, fill: true, destructive: true)
                    .confirmationDialog("Leave the Fleet?", isPresented: $confirmLeave, titleVisibility: .visible) {
                        Button("Leave the Fleet", role: .destructive, action: leave)
                        Button("Cancel", role: .cancel) {}
                    } message: {
                        Text("This device forgets the fleet and its computers.")
                    }
                    .padding(.top, Kit.s8)
                Text("Forgets the fleet on this device, to join another later.")
                    .kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}
