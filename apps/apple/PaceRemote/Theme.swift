import CoreText
import SwiftUI
import UIKit

// The brand kit's tokens (brand/tokens.json, brand/README.md) for the app:
// the one place colors, type, sizes and timings come from. A view never
// names a hex value, a point size or a font; it names a role here, and
// every value here comes from `Tokens` (Tokens.swift), which
// scripts/tokens.py writes from tokens.json. scripts/check-docs.py fails
// on a color or size written here as a number.

// MARK: Type

/// The faces the type styles are set in: the static files' PostScript
/// names (brand/fonts/static), which UIAppFonts in project.yml loads. A
/// new typeface is a change of the files, that list and `Face` alone.
enum Face: String, CaseIterable {
    case regular = "HostGrotesk-Regular"
    case medium = "HostGrotesk-Medium"
    case semibold = "HostGrotesk-SemiBold"
    case mono = "MartianMonoNarrow-Regular"
    case monoMedium = "MartianMonoNarrow-Medium"
    /// The narrow cut (width 75), for a key's fingerprint compared whole.
    case monoLong = "MartianMonoCondensed-Regular"
}

enum TypeStyle: CaseIterable {
    case leadWide, lead, display, title, heading, name, body, label, labelStrong, small, status, caption, dock, code, codeMedium, keyName, keyCap, pairing, fingerprint

    /// Face, size and line height in points at the default text size, and
    /// the Dynamic Type style it grows with (tokens.json "type").
    var spec: (face: Face, size: CGFloat, line: CGFloat, grows: Font.TextStyle, uiGrows: UIFont.TextStyle) {
        typealias T = Tokens.TypeScale
        switch self {
        // The lead card's name beside its picture, and on a phone.
        case .leadWide: return (.semibold, T.Lead.size, T.Lead.line, .title, .title1)
        case .lead: return (.semibold, T.LeadPhone.size, T.LeadPhone.line, .title3, .title3)
        // A page's title, a step larger on a phone and a tablet.
        case .display: return (.semibold, T.DisplayPhone.size, T.DisplayPhone.line, .title, .title1)
        case .title: return (.semibold, T.Title.size, T.Title.line, .title3, .title3)
        case .heading: return (.semibold, T.Heading.size, T.Heading.line, .headline, .headline)
        // The strip's name of the computer in front.
        case .name: return (.semibold, T.Body.size, T.Body.line, .body, .body)
        case .body: return (.regular, T.Body.size, T.Body.line, .body, .body)
        case .label: return (.medium, T.Label.size, T.Label.line, .callout, .callout)
        // A computer's name in the sidebar and the Fleet table.
        case .labelStrong: return (.semibold, T.Label.size, T.Label.line, .callout, .callout)
        case .small: return (.regular, T.Small.size, T.Small.line, .footnote, .footnote)
        case .status: return (.medium, T.Status.size, T.Status.line, .footnote, .footnote)
        // A sidebar's status and headings.
        case .caption: return (.medium, T.Caption.size, T.Caption.line, .caption, .caption1)
        // A place's name in the dock.
        case .dock: return (.medium, T.Dock.size, T.Dock.line, .caption2, .caption2)
        case .code: return (.mono, T.Code.size, T.Code.line, .caption, .caption1)
        case .codeMedium: return (.monoMedium, T.Code.size, T.Code.line, .caption, .caption1)
        // A key's name on a key cap in text (a tooltip, a menu).
        case .keyName: return (.medium, T.KeyName.size, T.KeyName.line, .caption, .caption1)
        // A key's name on a key cap under a finger: Label's size, which a
        // 44-point key needs (brand/README.md, "Key Cap").
        case .keyCap: return (.medium, T.Label.size, T.Label.line, .callout, .callout)
        // A join code, read across a room (tokens.json "pairing-code").
        case .pairing: return (.monoMedium, T.PairingCode.size, T.PairingCode.line, .title, .title1)
        // A key's fingerprint, compared whole (tokens.json "fingerprint").
        case .fingerprint: return (.monoLong, T.Fingerprint.size, T.Fingerprint.line, .caption, .caption1)
        }
    }

    /// Letter spacing in points (tokens.json "tracking").
    var tracking: CGFloat {
        switch self {
        case .leadWide: return Tokens.TypeScale.Lead.tracking
        case .lead: return Tokens.TypeScale.LeadPhone.tracking
        case .display: return Tokens.TypeScale.DisplayPhone.tracking
        case .title: return Tokens.TypeScale.Title.tracking
        case .pairing: return Tokens.TypeScale.PairingCode.tracking
        default: return 0
        }
    }

    var font: Font {
        let s = spec
        return .custom(s.face.rawValue, size: s.size, relativeTo: s.grows)
    }

    /// The same style for UIKit, grown with the text size in `traits`.
    func uiFont(_ traits: UITraitCollection? = nil) -> UIFont {
        let s = spec
        let base = UIFont(name: s.face.rawValue, size: s.size) ?? .systemFont(ofSize: s.size)
        return UIFontMetrics(forTextStyle: s.uiGrows).scaledFont(for: base, compatibleWith: traits)
    }

    /// The space a line needs beyond the face's own, for the kit's line
    /// height.
    /// One line's box: the face's own line, grown with the text size, and
    /// the kit's extra leading, which a notice splits above and below so
    /// the glyphs sit in its middle.
    var lineBox: CGFloat { uiFont().lineHeight + extraLeading }

    var extraLeading: CGFloat {
        let s = spec
        let natural = (UIFont(name: s.face.rawValue, size: s.size)?.lineHeight ?? s.size * 1.2)
        return max(0, s.line - natural)
    }
}

extension View {
    /// Text in one of the kit's styles.
    func kit(_ style: TypeStyle) -> some View {
        font(style.font).tracking(style.tracking).lineSpacing(style.extraLeading)
    }
}

/// The faces the app has, for the log: a face that did not load falls
/// back to the system font silently, so this says which did.
enum Fonts {
    static func report() {
        let loaded = Face.allCases.map { face in
            "\(face.rawValue) \(UIFont(name: face.rawValue, size: 12) == nil ? "missing" : "loaded")"
        }
        NSLog("fonts: %@", loaded.joined(separator: ", "))
    }
}

// MARK: Color

/// A light and a dark value that UIKit picks between as the theme changes.
private func pair(_ light: UInt32, _ dark: UInt32, alpha: CGFloat = 1) -> UIColor {
    UIColor { $0.userInterfaceStyle == .dark ? hex(dark, alpha) : hex(light, alpha) }
}

private func hex(_ v: UInt32, _ alpha: CGFloat = 1) -> UIColor {
    UIColor(
        red: CGFloat((v >> 16) & 0xFF) / 255, green: CGFloat((v >> 8) & 0xFF) / 255,
        blue: CGFloat(v & 0xFF) / 255, alpha: alpha)
}

/// The theme's roles as UIKit colors (brand/tokens.json, "theme").
/// What the app calls the device it runs on, in text that names it.
@MainActor enum ThisDevice {
    /// "phone" or "iPad", in a sentence.
    static let word = UIDevice.current.userInterfaceIdiom == .pad ? "iPad" : "phone"
    /// "Phone" or "iPad", in a title.
    static var title: String { word == "iPad" ? "iPad" : "Phone" }
}

enum KitUI {
    private typealias L = Tokens.Theme.Light
    private typealias D = Tokens.Theme.Dark
    /// The window's ground (a tablet's sidebar and title row), a row on it
    /// while pressed, and what is set into it (the search field, a
    /// computer with no picture), whose words are never the faint text.
    static let ground = pair(L.ground, D.ground)
    static let groundHover = pair(L.groundHover, D.groundHover)
    static let groundQuiet = pair(L.groundQuiet, D.groundQuiet)
    /// The page.
    static let background = pair(L.background, D.background)
    /// The strip's tab in front: the page's color, and in the dark theme,
    /// where the page is hardly told from the ground, the quiet ground.
    static let tab = pair(L.background, D.groundQuiet)
    static let surface = pair(L.surface, D.surface)
    static let sunken = pair(L.surfaceSunken, D.surfaceSunken)
    static let surfaceHover = pair(L.surfaceHover, D.surfaceHover)
    static let border = pair(L.border, D.border)
    static let borderStrong = pair(L.borderStrong, D.borderStrong)
    static let text = pair(L.text, D.text)
    static let muted = pair(L.textMuted, D.textMuted)
    static let faint = pair(L.textFaint, D.textFaint)
    static let live = pair(L.live, D.live)
    static let liveText = pair(L.liveText, D.liveText)
    static let liveSoft = pair(L.liveSoft, D.liveSoft)
    static let warning = pair(L.warning, D.warning)
    static let warningText = pair(L.warningText, D.warningText)
    static let warningSoft = pair(L.warningSoft, D.warningSoft)
    static let danger = pair(L.danger, D.danger)
    static let dangerText = pair(L.dangerText, D.dangerText)
    static let dangerSoft = pair(L.dangerSoft, D.dangerSoft)
    static let dangerHover = pair(L.dangerHover, D.dangerHover)
    static let onDanger = pair(L.onDanger, D.onDanger)
    static let rowHover = pair(L.rowHover, D.rowHover)
    /// What floats over a page (a notice, a menu): the popover's fill and
    /// the float border, the border in the light theme and the strong one
    /// in the dark (tokens.json "elevation").
    static let popover = pair(L.popover, D.popover)
    static let floatBorder = pair(L.border, D.borderStrong)
    /// The 1-point line inside a picture's edge.
    static let pictureEdge = UIColor {
        $0.userInterfaceStyle == .dark
            ? hex(D.PictureEdge.color, D.PictureEdge.alpha) : hex(L.PictureEdge.color, L.PictureEdge.alpha)
    }
    /// The light theme's shadow under what floats.
    static let shadow = hex(L.Shadow.color, L.Shadow.alpha)
    /// A Quiet button's fill at rest under a finger, and pressed.
    static let quiet = pair(L.quiet, D.quiet)
    static let quietPressed = pair(L.quietPress, D.quietPress)
    /// A QR code's squares and its panel, the same in both themes so any
    /// camera reads it (tokens.json "qr").
    static let qrInk = hex(Tokens.Qr.ink)
    static let qrPanel = hex(Tokens.Qr.panel)
    /// A switch's thumb while off, in both themes (tokens.json "switch").
    static let switchThumb = hex(Tokens.Switch.thumb)
    /// The camera's viewfinder: the dimmed picture, the corners and
    /// their shadow (tokens.json "scan").
    static let scanScrim = hex(Tokens.Scan.Scrim.color, Tokens.Scan.Scrim.alpha)
    static let scanReticle = hex(Tokens.Scan.reticle)
    static let scanReticleShadow = hex(Tokens.Scan.ReticleShadow.color, Tokens.Scan.ReticleShadow.alpha)
    /// A terminal's ground until its first screen comes with the core's, and
    /// beside its grid where the screen's own edges are.
    static let terminalGround = pair(Tokens.Terminal.Light.background, Tokens.Terminal.Dark.background)
    static let backdrop = UIColor {
        $0.userInterfaceStyle == .dark
            ? hex(D.Backdrop.color, D.Backdrop.alpha) : hex(L.Backdrop.color, L.Backdrop.alpha)
    }
    /// The ground around a computer's picture, in either theme: graphite
    /// 950, like a monitor's bezel (brand/tokens.json, "picture").
    static let pictureGround = hex(Tokens.Picture.ground)
    /// The panel behind the folded and unfolded session bar: the surface,
    /// opaque, so a terminal's text never shows through it
    /// (brand/README.md, "Session Bar").
    static let bar = surface

    /// The chosen accent's roles; read when a color is drawn, so a change
    /// in Appearance reaches UIKit views at their next redraw.
    static let accent = UIColor { Appearance.accentNow.colors($0).accent }
    static let accentHover = UIColor { Appearance.accentNow.colors($0).hover }
    static let onAccent = UIColor { Appearance.accentNow.colors($0).onAccent }
    static let accentSoft = UIColor { Appearance.accentNow.colors($0).soft }
    static let accentText = UIColor { Appearance.accentNow.colors($0).text }
}

extension CoastFill {
    /// Its gray (tokens.json "coast").
    func color(dark: Bool) -> Color {
        typealias L = Tokens.Coast.Light
        typealias D = Tokens.Coast.Dark
        let value: UInt32
        switch self {
        case .sky: value = dark ? D.sky : L.sky
        case .sun: value = dark ? D.sun : L.sun
        case .far: value = dark ? D.far : L.far
        case .middle: value = dark ? D.middle : L.middle
        case .sea: value = dark ? D.sea : L.sea
        case .glint: value = dark ? D.glint : L.glint
        case .headland: value = dark ? D.headland : L.headland
        case .near: value = dark ? D.near : L.near
        }
        return Color(uiColor: hex(value))
    }
}

extension View {
    /// What stands over a computer's picture (the Session Bar, its pill,
    /// panel and menus, a notice, a panel): dark in both themes, as the
    /// picture's room is (brand/README.md, "Session Bar").
    func overPicture(_ on: Bool = true) -> some View {
        transformEnvironment(\.colorScheme) { if on { $0 = .dark } }
    }
}

/// The theme's roles as SwiftUI colors.
enum Kit {
    static let ground = Color(uiColor: KitUI.ground)
    static let groundHover = Color(uiColor: KitUI.groundHover)
    static let groundQuiet = Color(uiColor: KitUI.groundQuiet)
    static let background = Color(uiColor: KitUI.background)
    static let tab = Color(uiColor: KitUI.tab)
    static let surface = Color(uiColor: KitUI.surface)
    static let sunken = Color(uiColor: KitUI.sunken)
    static let pictureGround = Color(uiColor: KitUI.pictureGround)
    static let pictureEdge = Color(uiColor: KitUI.pictureEdge)
    static let surfaceHover = Color(uiColor: KitUI.surfaceHover)
    static let border = Color(uiColor: KitUI.border)
    static let borderStrong = Color(uiColor: KitUI.borderStrong)
    static let text = Color(uiColor: KitUI.text)
    static let muted = Color(uiColor: KitUI.muted)
    static let faint = Color(uiColor: KitUI.faint)
    static let live = Color(uiColor: KitUI.live)
    static let liveText = Color(uiColor: KitUI.liveText)
    static let liveSoft = Color(uiColor: KitUI.liveSoft)
    static let warning = Color(uiColor: KitUI.warning)
    static let warningText = Color(uiColor: KitUI.warningText)
    static let warningSoft = Color(uiColor: KitUI.warningSoft)
    static let danger = Color(uiColor: KitUI.danger)
    static let dangerText = Color(uiColor: KitUI.dangerText)
    static let dangerSoft = Color(uiColor: KitUI.dangerSoft)
    static let dangerHover = Color(uiColor: KitUI.dangerHover)
    static let onDanger = Color(uiColor: KitUI.onDanger)
    static let rowHover = Color(uiColor: KitUI.rowHover)
    static let quiet = Color(uiColor: KitUI.quiet)
    static let popover = Color(uiColor: KitUI.popover)
    static let floatBorder = Color(uiColor: KitUI.floatBorder)
    static let quietPressed = Color(uiColor: KitUI.quietPressed)
    static let backdrop = Color(uiColor: KitUI.backdrop)
    static let terminalGround = Color(uiColor: KitUI.terminalGround)
    static let qrPanel = Color(uiColor: KitUI.qrPanel)
    static let switchThumb = Color(uiColor: KitUI.switchThumb)
    static let scanScrim = Color(uiColor: KitUI.scanScrim)
    static let scanReticle = Color(uiColor: KitUI.scanReticle)
    static let scanReticleShadow = Color(uiColor: KitUI.scanReticleShadow)
    static let bar = Color(uiColor: KitUI.bar)
    /// The lamp of something idle: graphite, at the faint text's step so
    /// it keeps 3:1 against the surface in both themes.
    static let idle = Color(uiColor: KitUI.faint)

    // MARK: Space, Corners, Sizes (tokens.json "space", "radius", "size",
    // "density.touch")

    static let s2 = Tokens.Space.s0_5
    static let s4 = Tokens.Space.s1
    static let s8 = Tokens.Space.s2
    static let s12 = Tokens.Space.s3
    static let s16 = Tokens.Space.s4
    static let s20 = Tokens.Space.s5
    static let s24 = Tokens.Space.s6
    static let s32 = Tokens.Space.s8
    static let s40 = Tokens.Space.s10

    static let radiusKey = Tokens.Radius.key
    static let radiusControl = Tokens.Radius.control
    /// A sidebar's computer row.
    static let radiusRow = Tokens.Radius.row
    /// What floats or sits in a page and is no card: a menu, a notice, a
    /// banner, a code block.
    static let radiusPanel = Tokens.Radius.panel
    /// The page's sheet on the window's ground.
    static let radiusPage = Tokens.Radius.page
    static let radiusBar = Tokens.Radius.bar
    /// A button inside the Session Bar.
    static let radiusBarButton = concentric(radiusBar, Tokens.Bar.padding)
    static let radiusCard = Tokens.Radius.card
    static let radiusLead = Tokens.Radius.lead
    static let radiusSheet = Tokens.Radius.sheet
    static let radiusDock = Tokens.Radius.dock
    /// The corner of a computer's picture in a row, inside the row's.
    static let radiusThumb = concentric(radiusRow, Tokens.Sidebar.computerInset)
    /// A computer's picture in a row.
    static let thumb = CGSize(width: Tokens.Sidebar.thumb[0], height: Tokens.Sidebar.thumb[1])

    /// A control under a finger.
    static let control = Tokens.Density.Touch.control
    /// The least width of a button, so a short label ("Done", "Copy")
    /// is never stubby beside a longer one (brand/README.md, "Button
    /// Groups and Choice Rows").
    static let buttonMin = Tokens.Size.buttonMin
    /// The least height of a choice row.
    static let choiceRowMin = Tokens.Size.choiceRowMin
    /// The small button inside a field or a code block.
    static let controlInline = Tokens.Size.controlInline
    static let cardPadding = Tokens.Density.Touch.cardPadding
    static let lamp = Tokens.Size.lamp
    static let icon = Tokens.Size.icon
    /// An icon in a 44-point button under a finger: the kit's 16 in 32,
    /// grown with the button (brand/README.md, "On Each Platform").
    static let iconTouch = Tokens.Size.iconTouch
    static let glyph = Tokens.Size.glyph
    /// A chip's pill (the lock chip), inside a finger's target.
    static let chip = Tokens.Size.chip
    static let border1 = Tokens.Size.border
    /// The ring around what is chosen or focused, as wide as it is far.
    static let focusRing = Tokens.Size.focusRing
    static let pageMax = Tokens.Size.pageMax
    /// The content of Home and Fleet, which hold cards side by side.
    static let pageWide = Tokens.Size.pageWide
    static let dialog = Tokens.Size.dialog
    /// How far a finger swipes a notice toward its edge to put it away.
    static let noticeSwipe = Tokens.Notice.swipe
    /// Disabled controls (brand/README.md, "Button").
    static let disabledOpacity = Double(Tokens.Opacity.disabled)

    // MARK: Screens (tokens.json "layout")

    /// A page's margins on a phone and on a tablet; safe areas are added.
    static let pagePhone = EdgeInsets(
        top: Tokens.Layout.PagePhone.top, leading: Tokens.Layout.PagePhone.sides,
        bottom: Tokens.Layout.PagePhone.bottom, trailing: Tokens.Layout.PagePhone.sides)
    static let pageTablet = EdgeInsets(
        top: Tokens.Layout.PageTablet.top, leading: Tokens.Layout.PageTablet.sides,
        bottom: Tokens.Layout.PageTablet.bottom, trailing: Tokens.Layout.PageTablet.sides)
    /// How far above the screen's foot a page behind the dock ends.
    static let dockClearance = Tokens.Layout.dockClearance
    /// A sheet on a phone, and on a tablet, where it is a dialog.
    static let sheetPhone = EdgeInsets(
        top: Tokens.Layout.SheetPhone.top, leading: Tokens.Layout.SheetPhone.sides,
        bottom: Tokens.Layout.SheetPhone.bottom, trailing: Tokens.Layout.SheetPhone.sides)
    static let sheetTablet = EdgeInsets(
        top: Tokens.Layout.Dialog.padding, leading: Tokens.Layout.Dialog.padding,
        bottom: Tokens.Layout.Dialog.padding, trailing: Tokens.Layout.Dialog.padding)
    /// Around a terminal's grid or a computer's file list.
    static let tabBody = Tokens.Layout.tabBody
    /// Around a terminal's grid: 4 on a phone, where every column counts, and
    /// the tab's 12 where the view is tablet-wide.
    static func terminalBody(width: CGFloat) -> CGFloat { width < 600 ? s4 : tabBody }

    /// The app draws its own opaque bars instead of the system's glass
    /// (brand/README.md, "Native Manners"). `UIDesignRequiresCompatibility`
    /// in project.yml asks the same of iOS 26; iOS 27 ignores that key, so
    /// this is what holds there. To adopt the system's bars, set this to
    /// false and remove the key.
    static let opaqueBars = true

    // MARK: Corners (brand/README.md, "Concentric Corners")

    /// A corner inside another: its parent's less the padding between
    /// them, and never under a key cap's 4.
    static func concentric(_ parent: CGFloat, _ inset: CGFloat) -> CGFloat {
        max(parent - inset, radiusKey)
    }

    /// The kit's rounded rectangle: the system's continuous curve from 8
    /// up, and a plain circular corner on a key cap's 4.
    static func continuous(_ radius: CGFloat) -> RoundedRectangle {
        RoundedRectangle(cornerRadius: radius, style: radius >= radiusControl ? .continuous : .circular)
    }

    /// The screen's corner where the system publishes none (iOS 17 to 25,
    /// tokens.json "screen-corner"): a Face ID iPhone's, an iPad's with
    /// round corners, and 0 with a Home button or in a window that does
    /// not fill the screen. A home indicator's inset tells them apart.
    @MainActor static func screenCorner(of window: UIWindow?) -> CGFloat {
        guard let window, let screen = window.windowScene?.screen,
            window.bounds.size == screen.bounds.size, window.safeAreaInsets.bottom > 0
        else { return 0 }
        return UIDevice.current.userInterfaceIdiom == .pad
            ? Tokens.ScreenCorner.ipadRound : Tokens.ScreenCorner.iosFaceId
    }

    /// Each corner of `frame` (in window coordinates): concentric with the
    /// screen's where it lies inside that corner's curve, else `radius`.
    /// What `ConcentricRectangle` does on iOS 26 and later.
    @MainActor static func edgeCorners(of frame: CGRect, radius: CGFloat) -> RectangleCornerRadii {
        let window = UIApplication.shared.connectedScenes
            .compactMap { ($0 as? UIWindowScene)?.keyWindow }.first
        let corner = screenCorner(of: window)
        let bounds = window?.bounds ?? .zero
        let most = min(frame.width, frame.height) / 2
        func at(_ dx: CGFloat, _ dy: CGFloat) -> CGFloat {
            let inset = max(dx, dy)
            return min(inset < corner ? max(concentric(corner, inset), radius) : radius, most)
        }
        let (left, top) = (frame.minX - bounds.minX, frame.minY - bounds.minY)
        let (right, bottom) = (bounds.maxX - frame.maxX, bounds.maxY - frame.maxY)
        return RectangleCornerRadii(
            topLeading: at(left, top), bottomLeading: at(left, bottom),
            bottomTrailing: at(right, bottom), topTrailing: at(right, top))
    }
}

/// One accent's roles, resolved for a theme.
struct AccentColors {
    let accent: UIColor
    let hover: UIColor
    let onAccent: UIColor
    let soft: UIColor
    let text: UIColor
}

/// The kit's accent: Ink.
enum AccentChoice {
    case ink

    func colors(_ traits: UITraitCollection) -> AccentColors {
        let dark = traits.userInterfaceStyle == .dark
        // accent, hover, on-accent, soft, text (tokens.json "accent").
        typealias D = Tokens.Accent.Ink.Dark
        typealias L = Tokens.Accent.Ink.Light
        let v: [UInt32] = dark
            ? [D.accent, D.accentHover, D.onAccent, D.accentSoft, D.accentText]
            : [L.accent, L.accentHover, L.onAccent, L.accentSoft, L.accentText]
        return AccentColors(accent: hex(v[0]), hover: hex(v[1]), onAccent: hex(v[2]), soft: hex(v[3]), text: hex(v[4]))
    }
}

/// The accent's roles for SwiftUI, from the environment, so a change in
/// Appearance redraws every view that uses them.
struct AccentEnvironment {
    var choice: AccentChoice = .ink
    var accent: Color { Color(uiColor: UIColor { choice.colors($0).accent }) }
    var hover: Color { Color(uiColor: UIColor { choice.colors($0).hover }) }
    var onAccent: Color { Color(uiColor: UIColor { choice.colors($0).onAccent }) }
    var soft: Color { Color(uiColor: UIColor { choice.colors($0).soft }) }
    var text: Color { Color(uiColor: UIColor { choice.colors($0).text }) }
}

private struct AccentKey: EnvironmentKey {
    static let defaultValue = AccentEnvironment()
}

private struct DockInsetKey: EnvironmentKey {
    static let defaultValue: CGFloat = 0
}

extension EnvironmentValues {
    var accent: AccentEnvironment {
        get { self[AccentKey.self] }
        set { self[AccentKey.self] = newValue }
    }

    /// Extra room at the foot of a page behind the dock (`WindowRoot`).
    var dockInset: CGFloat {
        get { self[DockInsetKey.self] }
        set { self[DockInsetKey.self] = newValue }
    }
}

// MARK: Motion (tokens.json "motion")

/// The kinds of change (brand/README.md, "Motion").
enum MotionKind {
    /// A state: a press let go, a lamp, a word changing in place.
    case state
    /// Something going to a new place: a thumb, rows making room, the bar
    /// folding.
    case move
    /// Something arriving: a notice, a panel, a row.
    case enter
    /// Something floating leaving: a fade.
    case leave

    var seconds: Double {
        switch self {
        case .state: return Motion.stateMs / 1000
        case .move: return Motion.moveMs / 1000
        case .enter: return Motion.enterMs / 1000
        case .leave: return Motion.leaveMs / 1000
        }
    }
}

/// The app's one helper for movement: every animation takes its time and
/// curve from here, and no view writes a duration of its own.
/// `scripts/check-docs.py` holds these to tokens.json.
enum Motion {
    // tokens.json "motion": milliseconds and points.
    static let stateMs = Tokens.Motion.Duration.state
    static let moveMs = Tokens.Motion.Duration.move
    static let enterMs = Tokens.Motion.Duration.enter
    static let leaveMs = Tokens.Motion.Duration.leave
    static let reducedMs = Tokens.Motion.Duration.reduced
    static let risePoints = Tokens.Motion.Enter.rise
    static let sinkPoints = Tokens.Motion.Press.sink
    static let spinnerTurnMs = Tokens.Motion.Spinner.turn
    static let spinnerReducedMs = Tokens.Motion.Spinner.reduced
    static let copiedMs = Tokens.Motion.copied
    /// The one curve.
    static let curve: (CGFloat, CGFloat, CGFloat, CGFloat) = (
        Tokens.Motion.easing[0], Tokens.Motion.easing[1], Tokens.Motion.easing[2], Tokens.Motion.easing[3])

    /// The kit's one curve, or a 100 ms fade with the system's Reduce
    /// Motion on.
    static func animation(_ kind: MotionKind) -> Animation {
        if Appearance.reducedNow { return .timingCurve(curve.0, curve.1, curve.2, curve.3, duration: reducedMs / 1000) }
        return .timingCurve(curve.0, curve.1, curve.2, curve.3, duration: kind.seconds)
    }

    /// A press: drawn at once, eased back in a state's time when let go.
    static func press(_ pressed: Bool) -> Animation? {
        pressed ? nil : animation(.state)
    }

    /// How far a thing rises as it arrives; nothing moves with reduced
    /// motion on.
    static var rise: CGFloat { Appearance.reducedNow ? 0 : risePoints }

    /// How far a pressed control of `size` scales on a touch device: its
    /// longer side comes in 1 point at each end. 1 with reduced motion on.
    static func sink(_ size: CGSize) -> CGFloat {
        let longest = max(size.width, size.height)
        guard !Appearance.reducedNow, longest > sinkPoints * 4 else { return 1 }
        return 1 - sinkPoints * 2 / longest
    }

    /// Arriving from below: fades in while rising 4 points; leaving: a
    /// fade.
    static var arrive: AnyTransition { arrive(from: .bottom) }

    /// Arriving from `edge`, the way it opens: a notice down from a
    /// phone's top, a panel up from the pill below it. It fades in while
    /// traveling its last 4 points, and leaves with a fade in place.
    static func arrive(from edge: Edge) -> AnyTransition {
        let r = rise
        let offset: CGSize
        switch edge {
        case .top: offset = CGSize(width: 0, height: -r)
        case .bottom: offset = CGSize(width: 0, height: r)
        case .leading: offset = CGSize(width: -r, height: 0)
        case .trailing: offset = CGSize(width: r, height: 0)
        }
        return .asymmetric(
            insertion: .opacity.combined(with: .offset(offset)).animation(animation(.enter)),
            removal: .opacity.animation(animation(.leave)))
    }

    /// Something in a page (a row, a card, a tab) arriving: a fade at its
    /// place while the others make room; leaving: gone at once while they
    /// close over it.
    static var row: AnyTransition {
        .asymmetric(insertion: .opacity.animation(animation(.enter)), removal: .identity)
    }

    /// One turn of the spinner, in seconds.
    static var spinnerTurn: Double {
        (Appearance.reducedNow ? spinnerReducedMs : spinnerTurnMs) / 1000
    }

    // MARK: UIKit

    /// The curve for UIKit and Core Animation.
    static var timing: CAMediaTimingFunction {
        CAMediaTimingFunction(controlPoints: Float(curve.0), Float(curve.1), Float(curve.2), Float(curve.3))
    }

    /// A UIKit control's press (a key of the key row): `restyle` draws it
    /// pressed or not; the press shows at once and sinks, and a release
    /// eases back in a state's time.
    @MainActor
    static func press(_ view: UIView, _ pressed: Bool, restyle: @escaping () -> Void) {
        let scale = pressed ? sink(view.bounds.size) : 1
        if pressed {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            restyle()
            view.transform = CGAffineTransform(scaleX: scale, y: scale)
            CATransaction.commit()
            return
        }
        let seconds = Appearance.reducedNow ? reducedMs / 1000 : MotionKind.state.seconds
        let timing = UICubicTimingParameters(
            controlPoint1: CGPoint(x: curve.0, y: curve.1), controlPoint2: CGPoint(x: curve.2, y: curve.3))
        let animator = UIViewPropertyAnimator(duration: seconds, timingParameters: timing)
        animator.addAnimations {
            CATransaction.begin()
            CATransaction.setAnimationDuration(seconds)
            CATransaction.setAnimationTimingFunction(Motion.timing)
            restyle()
            CATransaction.commit()
            view.transform = .identity
        }
        animator.startAnimation()
    }
}

/// A SwiftUI control's press: at once, and on a touch device it sinks;
/// a release eases back.
struct KitPress: ViewModifier {
    let pressed: Bool

    func body(content: Content) -> some View {
        content
            .visualEffect { view, proxy in
                let scale = pressed ? Motion.sink(proxy.size) : 1
                return view.scaleEffect(scale)
            }
            .animation(Motion.press(pressed), value: pressed)
    }
}

extension View {
    /// The kit's press (brand/README.md, "Motion").
    func kitPress(_ pressed: Bool) -> some View { modifier(KitPress(pressed: pressed)) }
}


// MARK: Appearance

/// What a person can change (brand/README.md, "Appearance"), remembered on
/// this device. There is no density on touch: a finger needs 44 points.
@MainActor
final class Appearance: ObservableObject {
    enum Theme: String, CaseIterable, Identifiable {
        case system, light, dark
        var id: String { rawValue }
        var name: String { rawValue.capitalized }
    }

    enum TextSize: String, CaseIterable, Identifiable {
        case system, small, standard, large, larger
        var id: String { rawValue }
        var name: String {
            switch self {
            case .system: return "System"
            case .small: return "Small"
            case .standard: return "Default"
            case .large: return "Large"
            case .larger: return "Larger"
            }
        }

        /// The Dynamic Type size nearest the kit's scale (0.9, 1, 1.1,
        /// 1.2); nil follows the system's setting.
        var dynamicType: DynamicTypeSize? {
            switch self {
            case .system: return nil
            case .small: return .small
            case .standard: return .large
            case .large: return .xLarge
            case .larger: return .xxLarge
            }
        }
    }

    static let shared = Appearance()

    /// For UIKit colors and animations, read as they draw.
    nonisolated(unsafe) static var accentNow = AccentChoice.ink
    nonisolated(unsafe) static var reducedNow = false

    @Published var theme: Theme { didSet { save() } }
    @Published var textSize: TextSize { didSet { save() } }

    private let defaults = UserDefaults.standard

    private init() {
        theme = Theme(rawValue: defaults.string(forKey: "appearance.theme") ?? "") ?? .system
        textSize = TextSize(rawValue: defaults.string(forKey: "appearance.textSize") ?? "") ?? .system
        apply()
        NotificationCenter.default.addObserver(
            forName: UIAccessibility.reduceMotionStatusDidChangeNotification, object: nil, queue: .main
        ) { _ in Task { @MainActor in Appearance.shared.apply() } }
    }

    private func save() {
        defaults.set(theme.rawValue, forKey: "appearance.theme")
        defaults.set(textSize.rawValue, forKey: "appearance.textSize")
        apply()
    }

    var colorScheme: ColorScheme? {
        switch theme {
        case .system: return nil
        case .light: return .light
        case .dark: return .dark
        }
    }

    private var interfaceStyle: UIUserInterfaceStyle {
        switch theme {
        case .system: return .unspecified
        case .light: return .light
        case .dark: return .dark
        }
    }

    /// Pushes the choices to UIKit: every window's theme (sheets, the
    /// keyboard's key row and the stream view follow it), and the system's
    /// Reduce Motion.
    func apply() {
        Appearance.reducedNow = UIAccessibility.isReduceMotionEnabled
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            for window in scene.windows {
                window.overrideUserInterfaceStyle = interfaceStyle
                window.tintColor = KitUI.accent
            }
        }
        styleBars()
    }

    /// Navigation bars: an opaque surface with a border, titles in the
    /// kit's faces (brand/README.md, "On Each Platform").
    func styleBars() {
        let bar = UINavigationBarAppearance()
        bar.configureWithOpaqueBackground()
        bar.backgroundColor = KitUI.surface
        bar.shadowColor = KitUI.border
        bar.titleTextAttributes = [
            .font: TypeStyle.title.uiFont(), .foregroundColor: KitUI.text, .kern: TypeStyle.title.tracking,
        ]
        let button = UIBarButtonItemAppearance()
        button.normal.titleTextAttributes = [.font: TypeStyle.label.uiFont()]
        bar.buttonAppearance = button
        bar.doneButtonAppearance = button
        let proxy = UINavigationBar.appearance()
        proxy.standardAppearance = bar
        proxy.scrollEdgeAppearance = bar
        proxy.compactAppearance = bar
        proxy.tintColor = KitUI.text
    }
}

/// Puts the appearance on a root view: theme, accent, text size.
struct AppearanceRoot: ViewModifier {
    @ObservedObject var appearance: Appearance

    func body(content: Content) -> some View {
        content
            .environment(\.accent, AccentEnvironment())
            .tint(AccentEnvironment().accent)
            // The theme is set on the windows (`Appearance.apply`), which
            // sheets follow too; SwiftUI's preferred color scheme does not
            // let go of a sheet once it was set.
            .transformEnvironment(\.dynamicTypeSize) { size in
                if let chosen = appearance.textSize.dynamicType { size = chosen }
            }
    }
}
