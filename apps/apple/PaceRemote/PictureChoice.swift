import SwiftUI

/// What a session asks of the computer's picture, in words rather than
/// numbers: Balanced (the default: as many frames as this screen shows,
/// 120 on a ProMotion display, which a computer sends at 1080p, since on a
/// phone the frames count for more than the pixels), Sharp Text (60, at up
/// to the screen's full size), or Smooth Motion (as many frames as this
/// screen shows). A computer sends no more than its own frame-rate setting
/// allows (`pace-host`'s `fps`, 120 unless changed), and above 60 holds
/// the picture to 1080p.
@MainActor
final class PictureChoice: ObservableObject {
    enum Choice: String, CaseIterable, Identifiable {
        case balanced, sharpText, smoothMotion
        var id: String { rawValue }
        var name: String {
            switch self {
            case .balanced: return "Balanced"
            case .sharpText: return "Sharp Text"
            case .smoothMotion: return "Smooth Motion"
            }
        }
    }

    static let shared = PictureChoice()

    @Published var choice: Choice {
        didSet { UserDefaults.standard.set(choice.rawValue, forKey: "picture.choice") }
    }

    /// This screen's highest refresh rate: 120 on ProMotion, else 60.
    var screenRate: Int { max(60, UIScreen.main.maximumFramesPerSecond) }

    /// The frame rate a session asks for.
    var maxFps: UInt32 {
        switch choice {
        case .balanced, .smoothMotion: return UInt32(screenRate)
        case .sharpText: return 60
        }
    }

    private init() {
        choice = Choice(rawValue: UserDefaults.standard.string(forKey: "picture.choice") ?? "") ?? .balanced
    }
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
    let chosen: PicturePreset
    /// The touch controller is up, so its layout can be edited.
    let editLayout: Bool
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
            Text(words.pictureHint)
                .kit(.small).foregroundStyle(Kit.muted)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, Kit.s8)
                .padding(.bottom, Kit.s4)
            ForEach(picturePresets(), id: \.name) { info in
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
