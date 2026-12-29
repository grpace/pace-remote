import SwiftUI

/// The component gallery (docs/development.md, "The Component Gallery"):
/// every shared component in its states, for side-by-side parity shots.
/// `-PaceGallery YES` shows it in place of the pages; nothing in the app
/// leads here. What only the app draws (the lock chip, the Fleet ID's large
/// print) comes first, then the gallery flow, which every app draws from
/// the same blocks (`FlowKind.gallery`).
struct GalleryView: View {
    @EnvironmentObject private var model: AppModel
    @State private var walk: Walk?
    @State private var large: LargeCode?

    /// Whether the app was started to show it.
    static var asked: Bool { UserDefaults.standard.bool(forKey: "PaceGallery") }

    private let fleetId = "85854a2cc0de1f2e9b7d3a61e04f5c28"

    /// Home's cards, the sidebar, the rail and the Fleet table, from the
    /// core's sample fleet. None of its computers has a picture.
    private var pages: some View {
        let sample = galleryPages(tries: true)
        return VStack(alignment: .leading, spacing: Kit.s24) {
            VStack(alignment: .leading, spacing: Kit.s12) {
                SectionHeading(title: "Home")
                Chips(
                    chips: sample.home.chips.map { Chip(id: $0.group, label: $0.label, chosen: $0.chosen) },
                    menu: { _ in nil }) { _ in }
                if let lead = sample.home.lead { LeadCard(card: lead, width: 0) }
                ForEach(sample.home.cards, id: \.name) { card in PictureCard(card: card, compact: false) }
                HStack(alignment: .top, spacing: Tokens.Layout.CardGrid.touch) {
                    ForEach(sample.home.cards.prefix(2), id: \.name) { card in PictureCard(card: card, compact: true) }
                }
                .fixedSize(horizontal: false, vertical: true)
            }
            VStack(alignment: .leading, spacing: Kit.s12) {
                SectionHeading(title: "Fleet")
                FleetTableView(table: sample.fleet)
            }
            VStack(alignment: .leading, spacing: Kit.s12) {
                SectionHeading(title: "Dock")
                Dock(page: .constant(.home))
            }
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Kit.s24) {
                // The notices first, still, in their states: a page's, then
                // those over a picture, the same samples every app draws.
                VStack(alignment: .leading, spacing: Kit.s8) {
                    SectionHeading(title: "Notices")
                    let samples = galleryNotices()
                    ForEach(Array(samples.filter { !$0.overPicture }.enumerated()), id: \.offset) { _, n in
                        Notice(
                            lamp: n.tone.noticeLamp,
                            icon: n.tone.noticeLamp == nil && n.tone != .working ? "checkmark" : nil,
                            working: n.tone == .working,
                            text: n.title,
                            detail: n.detail.isEmpty ? nil : n.detail,
                            action: n.action.isEmpty ? nil : (n.action, {}),
                            dismiss: {}
                        )
                    }
                    VStack(spacing: Kit.s16) {
                        ForEach(Array(samples.filter { $0.overPicture }.enumerated()), id: \.offset) { _, n in
                            Notice(
                                text: n.title,
                                detail: n.detail.isEmpty ? nil : n.detail,
                                action: n.action.isEmpty ? nil : (n.action, {}),
                                dismiss: {},
                                overPicture: true
                            )
                        }
                    }
                    .padding(.vertical, Kit.s16)
                    .frame(maxWidth: .infinity)
                    .background(Kit.pictureGround)
                }
                VStack(alignment: .leading, spacing: Kit.s8) {
                    SectionHeading(title: "Lock Chip")
                    // Each state with what it is under it, as the desktop's
                    // gallery shows them: the two Locked chips differ only in
                    // what a tap offers.
                    VStack(alignment: .leading, spacing: Kit.s8) {
                        ForEach(Array([
                            (true, UInt32?(14), false, "Unlocked"),
                            (false, nil, true, "Locked, Unlocks Here"),
                            (false, nil, false, "Locked, Asks at the Next Change"),
                        ].enumerated()), id: \.offset) { _, state in
                            if let chip = adminLockChip(
                                admin: true, staysUnlocked: true, unlocked: state.0, minutesLeft: state.1,
                                canUnlockNow: state.2)
                            {
                                HStack(spacing: Kit.s12) {
                                    LockChipView(chip: chip) {}
                                    Text(state.3).kit(.small).foregroundStyle(Kit.muted)
                                }
                            }
                        }
                    }
                }
                pages
                // The kit's Menu, every kind of row in it.
                VStack(alignment: .leading, spacing: Kit.s8) {
                    SectionHeading(title: "Menu")
                    Menu {
                        Button {} label: { Label("Open studio", systemImage: "desktopcomputer") }
                        Button {} label: { Label("Terminal on studio", systemImage: "terminal") }
                        Button {} label: { Label("Browse Files", systemImage: "folder") }.disabled(true)
                        Section("Picture") {
                            Button {} label: { Label("Balanced", systemImage: "checkmark") }
                            Button("Save Data") {}
                        }
                        Button(role: .destructive) {} label: { Label("Remove studio…", systemImage: "trash") }
                    } label: {
                        Text("Open the Menu")
                    }
                    .buttonStyle(KitButtonStyle(kind: .secondary))
                }
                VStack(alignment: .leading, spacing: Kit.s8) {
                    SectionHeading(title: "Fleet ID")
                    Button {
                        large = fleetIdLarge(id: fleetId)
                    } label: {
                        Text(groupedFleetId(id: fleetId)).kit(.code).foregroundStyle(Kit.text)
                    }
                    .buttonStyle(PressStyle())
                }
                // The laptop pose's deck at the size it has under the
                // crease: the iPhone Duo's under a screen, an Android
                // foldable's under a terminal.
                VStack(alignment: .leading, spacing: Kit.s8) {
                    SectionHeading(title: "Laptop Deck")
                    Text("Under a screen, 455 tall (iPhone Duo)").kit(.small).foregroundStyle(Kit.muted)
                    DeckPreview(hostOS: "linux", sessionKey: true).frame(maxWidth: 669).frame(height: 455)
                    Text("Under a terminal, 336 tall (an Android foldable)").kit(.small).foregroundStyle(Kit.muted)
                    DeckPreview(hostOS: "macos", sessionKey: false).frame(maxWidth: 841).frame(height: 336)
                }
                if let walk { FlowPage(walk: walk) }
            }
            .kitPage()
        }
        .background(Kit.background.ignoresSafeArea())
        .statusBarScrim()
        .overlay(alignment: .top) { NoticeStack(board: model.notices) { model.start($0.flow) } }
        .sheet(item: $large) { LargeCodeSheet(code: $0).kitSheet() }
        .task(id: model.device == nil) {
            if walk == nil, let device = model.device {
                walk = Walk(device: device, kind: .gallery, model: model)
            }
        }
    }
}
