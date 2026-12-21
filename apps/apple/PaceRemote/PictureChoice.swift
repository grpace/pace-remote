import SwiftUI

/// The picture preset for a computer none was chosen for in its Session
/// Bar (Settings, Picture): the core's presets, words and all, Balanced
/// the default. A computer sends no more than its own frame-rate setting
/// allows (`pace-host`'s `fps`, 120 unless changed), and above 60 holds
/// the picture to 1080p.
@MainActor
final class PictureChoice: ObservableObject {
    static let shared = PictureChoice()

    @Published var choice: PicturePreset {
        didSet { UserDefaults.standard.set(presetKey(preset: choice), forKey: "picture.choice") }
    }

    /// This screen's highest refresh rate: 120 on ProMotion, else 60. What
    /// a session asks for; the preset lowers it where it favors the size.
    var screenRate: Int { max(60, UIScreen.main.maximumFramesPerSecond) }

    /// Every preset, as each reads on this device.
    var presets: [PresetInfo] { picturePresets(screenFps: UInt32(screenRate)) }

    private init() {
        choice = presetNamed(key: UserDefaults.standard.string(forKey: "picture.choice") ?? "")
    }
}

extension PicturePreset: Identifiable {
    public var id: String { presetKey(preset: self) }
}

/// The video codec a session asks for: Automatic, or the one a person
/// chose in Settings, from the next session.
final class VideoCodecChoice: ObservableObject {
    enum Choice: String, CaseIterable, Identifiable {
        case automatic, av1, hevc, h264
        var id: String { rawValue }
        var name: String {
            switch self {
            case .automatic: return "Automatic"
            case .av1: return "AV1"
            case .hevc: return "HEVC"
            case .h264: return "H.264"
            }
        }
        var codec: VideoCodec? {
            switch self {
            case .automatic: return nil
            case .av1: return .av1
            case .hevc: return .hevc
            case .h264: return .h264
            }
        }
    }

    static let shared = VideoCodecChoice()

    /// Automatic, and what this device decodes.
    var choices: [Choice] {
        let decoded = VideoDecoder.supportedCodecs()
        return Choice.allCases.filter { $0.codec.map(decoded.contains) ?? true }
    }

    @Published var choice: Choice {
        didSet { UserDefaults.standard.set(choice.rawValue, forKey: "video.codec") }
    }

    private init() {
        choice = Choice(rawValue: UserDefaults.standard.string(forKey: "video.codec") ?? "") ?? .automatic
    }
}

/// What a computer's picture favors, in the open Session Bar's panel
/// (brand/README.md, "Session Bar"): the core's presets (`picture_presets`),
/// each with its sentence whole under its name, wrapping, the chosen one
/// checked; while the touch controller is up, its layout's editing after
/// a divider. A choice of one among a few described options is rows a
/// finger reads before it taps, not a system menu, which cut each sentence
/// to three lines and ran off a phone held sideways.
struct PictureMenu: View {
    let words: SessionWords
    let presets: [PresetInfo]
    let chosen: PicturePreset
    /// The touch controller is up, so its layout can be edited.
    let editLayout: Bool
    /// A guest's choice is for this visit: nothing is kept.
    let guest: Bool
    let choose: (PresetInfo) -> Void
    let edit: () -> Void
    @Environment(\.accent) private var accent

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(words.pictureHeading)
                .kit(.label).foregroundStyle(Kit.text)
                .padding(.horizontal, Kit.s8)
                .padding(.top, Kit.s8)
                .padding(.bottom, Kit.s4)
                .accessibilityAddTraits(.isHeader)
            if !guest {
                Text(words.pictureHint)
                    .kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, Kit.s8)
                    .padding(.bottom, Kit.s4)
            }
            ForEach(presets, id: \.name) { info in
                row(info.name, info.says, chosen: info.preset == chosen) { choose(info) }
            }
            if editLayout {
                Rectangle().fill(Kit.border).frame(height: Kit.border1).padding(.vertical, Kit.s4)
                row(words.editLayout, words.editLayoutHint, chosen: false, action: edit)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private func row(_ name: String, _ says: String, chosen: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(alignment: .firstTextBaseline, spacing: Kit.s8) {
                Image(systemName: "checkmark").font(.system(size: 15, weight: .medium)).frame(width: 20)
                    .opacity(chosen ? 1 : 0)
                VStack(alignment: .leading, spacing: Kit.s2) {
                    Text(name).kit(.label).foregroundStyle(chosen ? accent.text : Kit.text)
                    Text(says).kit(.small).foregroundStyle(Kit.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, Kit.s8)
            .padding(.vertical, Kit.s8)
            .frame(minHeight: Kit.control)
            .contentShape(Rectangle())
        }
        .buttonStyle(MenuRowStyle())
        .accessibilityLabel(name)
        .accessibilityHint(says)
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }
}

/// How the session goes, in the open Session Bar's panel (brand/README.md,
/// "Statistics"): the core's facts, one to a line, then Keep in View, which
/// leaves the one line that matters over the picture, and Copy for AI.
struct StatisticsPanel: View {
    let words: SessionWords
    let statistics: Statistics
    @Binding var kept: Bool
    let forAi: () -> String

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.s4) {
            ForEach(statistics.facts, id: \.name) { fact in
                HStack(alignment: .firstTextBaseline, spacing: Kit.s12) {
                    Text(fact.name).kit(.small).foregroundStyle(Kit.muted)
                    Spacer(minLength: 0)
                    Text(fact.value).kit(fact.number ? .code : .small).foregroundStyle(Kit.text)
                        .multilineTextAlignment(.trailing)
                }
                .accessibilityElement(children: .combine)
            }
            ForEach(statistics.notes, id: \.self) { note in
                Text(note).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Rectangle().fill(Kit.border).frame(height: Kit.border1).padding(.vertical, Kit.s4)
            Toggle(isOn: $kept) {
                Text(words.keepStatistics).kit(.label).foregroundStyle(Kit.text)
            }
            .toggleStyle(KitToggleStyle())
            .frame(minHeight: Kit.control)
            CopyButton(forAi: forAi)
        }
        .padding(Kit.s8)
        .fixedSize(horizontal: false, vertical: true)
    }
}

/// Statistics' one line over the picture, while Keep in View is on. It
/// takes no touch.
struct KeptStatistics: View {
    let line: String

    var body: some View {
        Text(line).kit(.code).foregroundStyle(Kit.text).lineLimit(1).minimumScaleFactor(0.7)
            .padding(.horizontal, Kit.s8)
            .padding(.vertical, Kit.s4)
            .background(Kit.bar.opacity(0.85), in: RoundedRectangle(cornerRadius: Kit.radiusKey, style: .continuous))
            .padding(Kit.s8)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}
