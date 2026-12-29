import GameController
import UIKit
import UniformTypeIdentifiers

/// USB HID usages from the keyboard page, as `InputEvent::Key` carries them.
enum HID {
    static let enter: UInt16 = 0x28
    static let escape: UInt16 = 0x29
    static let tab: UInt16 = 0x2B
    static let home: UInt16 = 0x4A
    static let end: UInt16 = 0x4D
    static let right: UInt16 = 0x4F
    static let left: UInt16 = 0x50
    static let down: UInt16 = 0x51
    static let up: UInt16 = 0x52
    static let control: UInt16 = 0xE0
    static let shift: UInt16 = 0xE1
    static let alt: UInt16 = 0xE2
    static let command: UInt16 = 0xE3
}

/// Whether the on-screen keyboard types for a terminal: remembered for
/// each computer, off until turned on.
enum TerminalKeyboard {
    static func isOn(for host: String) -> Bool {
        UserDefaults.standard.bool(forKey: "terminalKeyboard.\(host)")
    }

    static func set(_ on: Bool, for host: String) {
        UserDefaults.standard.set(on, forKey: "terminalKeyboard.\(host)")
    }
}

/// Whether the on-screen keyboard follows the computer's text fields: on
/// until turned off.
@MainActor
final class KeyboardFollowsFields: ObservableObject {
    static let shared = KeyboardFollowsFields()

    @Published var on: Bool {
        didSet { UserDefaults.standard.set(on, forKey: "keyboard.followsFields") }
    }

    private init() {
        on = UserDefaults.standard.object(forKey: "keyboard.followsFields") as? Bool ?? true
    }

    /// A hardware keyboard is attached. The simulator always reports its
    /// Mac's, so there it does not count.
    static var hardwareKeyboard: Bool {
        #if targetEnvironment(simulator)
            false
        #else
            GCKeyboard.coalesced != nil
        #endif
    }
}

/// What Paste presses on a computer once its clipboard holds the text:
/// remembered for each computer. Automatic is Cmd+V on a Mac, Ctrl+Shift+V
/// on Linux while the Terminal Keyboard is on, Ctrl+V otherwise.
enum PasteKey: String, CaseIterable, Identifiable {
    case automatic, ctrlV, ctrlShiftV, shiftInsert
    var id: String { rawValue }

    var name: String {
        switch self {
        case .automatic: return "Automatic"
        case .ctrlV: return "Ctrl+V"
        case .ctrlShiftV: return "Ctrl+Shift+V"
        case .shiftInsert: return "Shift+Insert"
        }
    }

    var keys: PasteKeys {
        switch self {
        case .automatic: return .automatic
        case .ctrlV: return .ctrlV
        case .ctrlShiftV: return .ctrlShiftV
        case .shiftInsert: return .shiftInsert
        }
    }

    static func chosen(for host: String) -> PasteKey {
        PasteKey(rawValue: UserDefaults.standard.string(forKey: "pasteKey.\(host)") ?? "") ?? .automatic
    }

    func remember(for host: String) {
        UserDefaults.standard.set(rawValue, forKey: "pasteKey.\(host)")
    }
}

/// The on-screen keyboard's text field: the typing preview a session shows
/// over the key row (`TypingBar`), or out of sight in a terminal.
///
/// The system types into it, so autocorrect, dictation and input methods
/// all work, and it is a text field like any other under a finger: tap or
/// drag the caret, the space bar as a trackpad, select, replace. The Rust
/// core (`pace_client::typing`, shared with the Android app) says what each
/// change of its text or selection means for the computer: arrows to where
/// it changed, backspaces for what went, then the new text. The Terminal
/// Keyboard, latched keys and the preview's words are decided there too.
///
/// What is here is the hookup: the field and its traits, the key row, and
/// hardware keyboards, which send physical keys.
final class KeyboardField: UITextView, UITextViewDelegate {
    /// iOS's three-finger undo, redo, cut, copy and paste would take the
    /// three-finger tap and drag from the picture while typing.
    override var editingInteractionConfiguration: UIEditingInteractionConfiguration { .none }

    /// Where keys and text go: a session's computer, or a terminal.
    var sink: () -> KeySink? = { nil }
    /// The typing preview above the key row. A terminal shows the line
    /// being typed itself, so it has none.
    var showsPreview = true
    /// Called with every key or text sent, so the session can say when it
    /// went nowhere (while reconnecting).
    var onTyped: (() -> Void)?
    /// Called when the keyboard goes away by itself.
    var onHide: (() -> Void)?
    /// The typing preview this field is drawn in, when it is seen.
    weak var bar: TypingBar?
    /// Drawn in a typing preview that shows now (a session's, with the
    /// on-screen keyboard up), rather than out of sight: its text, caret
    /// and selection show, and it takes a finger.
    var seen = false {
        didSet { applyLook() }
    }

    /// What each keyboard event comes to (`pace_client::typing`).
    private let typing = Typing()
    /// The preview as it stands, for the key row before anything is typed.
    var typingPreview: TypingPreview { typing.preview() }

    /// Every keystroke goes at once, with nothing between it and the host.
    var terminal = false {
        didSet {
            guard terminal != oldValue else { return }
            applyTraits()
            apply(typing.setTerminal(on: terminal))
            traitsChanged()
        }
    }

    /// The typing preview's text is hidden (for a password): suggestions,
    /// autocorrection and predictions go off with it, so the suggestion
    /// bar shows nothing of what is typed. For this session; starts shown.
    var previewHidden = false {
        didSet {
            guard previewHidden != oldValue else { return }
            applyTraits()
            apply(typing.setHidden(hidden: previewHidden))
            traitsChanged()
        }
    }

    /// The focused field on the computer hides what is typed (a focus
    /// hint said so): typing is hidden for as long as it has the focus,
    /// and goes back to how the person had it after.
    var fieldIsPassword = false {
        didSet {
            guard fieldIsPassword != oldValue else { return }
            if fieldIsPassword {
                hiddenBefore = previewHidden
                previewHidden = true
            } else {
                previewHidden = hiddenBefore
            }
        }
    }
    private var hiddenBefore = false

    /// The computer's system, for the name on the system key (Cmd, Win,
    /// Super).
    var hostOS = "" {
        didSet {
            if hostOS != oldValue { accessory.fillStrip(hostOS: hostOS) }
        }
    }

    private(set) var latched: Set<UInt16> = []
    private let accessory = KeyRow()

    /// The typing preview over the key row carries the row's top edge
    /// while it shows.
    func accessoryBorder(hidden: Bool) {
        accessory.border(hidden: hidden)
    }

    /// The folded Session Bar while the key row is up (`pillPlace`): a tab
    /// at the row's start with the lamp (`live`) and the picture state's
    /// mark (`marked`), named `label`. A tap does `onSessionBar`.
    func sessionTab(live: Bool, marked: Bool, label: String) {
        accessory.showTab(live: live, marked: marked, label: label)
    }

    var onSessionBar: (() -> Void)? {
        get { accessory.onTab }
        set { accessory.onTab = newValue }
    }

    override init(frame: CGRect, textContainer: NSTextContainer?) {
        super.init(frame: frame, textContainer: textContainer)
        delegate = self
        backgroundColor = .clear
        font = KeyRow.font(.body)
        textContainer?.lineFragmentPadding = 0
        textContainerInset = UIEdgeInsets(top: 6, left: 0, bottom: 6, right: 0)
        applyLook()
        applyTraits()
        accessory.field = self
        inputAccessoryView = accessory
        // What the key row's paste control takes from the pasteboard.
        pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: [
            UTType.utf8PlainText.identifier, UTType.plainText.identifier, UTType.png.identifier,
            UTType.image.identifier,
        ])
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    private func applyTraits() {
        smartQuotesType = .no
        smartDashesType = .no
        smartInsertDeleteType = .no
        // Never offered to Writing Tools or other apps' services.
        if #available(iOS 18.0, *) { writingToolsBehavior = .none }
        // Hidden typing is most often a password, and the Terminal
        // Keyboard sends every key as it goes: both arrive exactly as
        // pressed, with no capital the keyboard chose. Hidden typing is
        // secure entry too: only that stops the keyboard's "." after two
        // spaces, and its learning what was typed.
        isSecureTextEntry = previewHidden && !terminal
        if terminal || previewHidden {
            autocorrectionType = .no
            autocapitalizationType = .none
            spellCheckingType = .no
            inlinePredictionType = .no
            keyboardType = terminal ? .asciiCapable : .default
        } else {
            autocorrectionType = .default
            autocapitalizationType = .sentences
            spellCheckingType = .default
            inlinePredictionType = .default
            keyboardType = .default
        }
    }

    /// The keyboard that is up takes the new traits. Its Shift was set
    /// for the old ones (a capital to start a sentence), and stays until
    /// it reads the field again: told the text changed, it does, so a
    /// password typed after Hide starts with the letter pressed.
    private func traitsChanged() {
        guard isFirstResponder else { return }
        reloadInputViews()
        inputDelegate?.textWillChange(self)
        inputDelegate?.textDidChange(self)
    }

    /// How the field is drawn: seen and editable, its text, caret and
    /// selection in the kit's colors; otherwise none of them, and no
    /// touches (`TypingBar` draws the preview's words in its place).
    private func applyLook() {
        let editable = seen && typing.preview().editable
        textColor = editable ? KitUI.text : .clear
        tintColor = editable ? KitUI.accent : .clear
    }

    // Touches pass through a field that shows nothing of its own. Not by
    // `isUserInteractionEnabled`, which takes the keyboard away with it.
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        guard seen, typing.preview().editable else { return nil }
        return super.hitTest(point, with: event)
    }

    // MARK: Text

    /// Set while the core's step is applied: the changes it makes to the
    /// field are not news to the core.
    private var applying = false

    /// Does what the core said: sends, empties the field or moves its
    /// caret, shows the latched keys and the preview.
    private func apply(_ step: TypingStep) {
        for item in step.send {
            switch item {
            case let .text(text):
                sink()?.text(text: text)
                onTyped?()
            case let .tap(usage):
                sink()?.tapKey(usage: usage)
                onTyped?()
            case let .key(usage, down):
                sink()?.key(usage: usage, down: down)
            }
        }
        applying = true
        if step.clearField, !(text ?? "").isEmpty { text = "" }
        if let caret = step.caret { selectedRange = NSRange(location: Int(caret), length: 0) }
        applying = false
        latched = Set(step.latched)
        accessory.show(latched: latched)
        applyLook()
        bar?.show(step.preview)
    }

    /// Tells the core the field's whole text and selection (UTF-16, as
    /// `NSRange` counts), unless an input method is still composing:
    /// that waits for it to commit.
    private func fieldChanged() {
        guard !applying, markedTextRange == nil else { return }
        let range = selectedRange
        apply(typing.fieldChanged(
            now: text ?? "", selectionStart: UInt32(range.location),
            selectionEnd: UInt32(range.location + range.length)))
        bar?.fit()
    }

    func textViewDidChange(_ textView: UITextView) { fieldChanged() }

    /// A tap, a drag, the space bar's trackpad or a selection moved the
    /// caret: the computer's follows.
    func textViewDidChangeSelection(_ textView: UITextView) { fieldChanged() }

    /// The computer's focus moved (a focus hint): another field than
    /// before empties this one.
    func focusMoved(to field: UInt32) {
        apply(typing.focus(field: field))
    }

    /// Empties the preview, and what the field holds: past this point the
    /// phone no longer knows what the computer's field holds (a tap on the
    /// picture, another monitor, a reconnect, a paste).
    func resetPreview() {
        apply(typing.reset(fieldEmpty: (text ?? "").isEmpty))
    }

    override func insertText(_ text: String) {
        let step = typing.insert(text: text)
        apply(step)
        if step.toField { super.insertText(text) }
    }

    override func deleteBackward() {
        // Nothing before the caret: the computer deletes what comes before
        // the typed text, and the field keeps what it holds.
        let atStart = markedTextRange == nil && selectedRange == NSRange(location: 0, length: 0)
        let step = typing.deleteBackward(atStart: atStart)
        apply(step)
        if step.toField { super.deleteBackward() }
    }

    // MARK: Keys

    /// The latched keys held around one key, then released. A key held
    /// down on the key row repeats with the keys that were latched when it
    /// went down (`holding`), so Ctrl+→ held moves word by word.
    func combo(_ usage: UInt16, holding: Set<UInt16>? = nil) {
        guard sink() != nil else { return }
        apply(typing.key(usage: usage, holding: holding.map(Array.init)))
    }

    /// A character from the key row: typed as text, or with latched keys,
    /// as the key that types it.
    func symbol(_ text: String) {
        // Through the field, so the preview (and a correction) holds it.
        insertText(text)
    }

    func toggle(_ modifier: UInt16) {
        apply(typing.toggle(modifier: modifier))
    }

    /// A key of the laptop deck. `holding`: the keys latched when a
    /// repeating key went down.
    func deckPress(_ action: DeckAction, holding: Set<UInt16>? = nil) {
        apply(typing.deckPress(action: action, holding: holding.map(Array.init)))
    }

    /// Hardware keys the host has been told are down.
    private var held: Set<UInt16> = []
    /// Keys a key command sent (`StreamView.keyCommands`), and when: a
    /// press of the same key that UIKit also delivers is not sent twice.
    private var commanded: [UInt16: CFTimeInterval] = [:]
    private var swallowedUp: Set<UInt16> = []

    /// Hardware keyboard presses, as HID usages. Returns whether any were
    /// sent; the text system never sees them, so nothing is typed twice.
    @discardableResult
    func sendPresses(_ presses: Set<UIPress>, down: Bool) -> Bool {
        var handled = false
        for press in presses {
            guard let key = press.key, let session = sink() else { continue }
            let usage = UInt16(key.keyCode.rawValue)
            handled = true
            // Its keys move the computer's caret where the field cannot
            // follow: what the field holds no longer stands for its text.
            if down, !(text ?? "").isEmpty { resetPreview() }
            if down, let at = commanded[usage], CACurrentMediaTime() - at < 0.1 {
                swallowedUp.insert(usage)
                continue
            }
            if !down, swallowedUp.remove(usage) != nil { continue }
            if down { held.insert(usage) } else { held.remove(usage) }
            session.hardware(key, down: down)
            if down { onTyped?() }
        }
        return handled
    }

    /// A key a key command caught before the system could: pressed and
    /// released on the host, with whatever modifiers are already down
    /// there.
    func commandKey(_ usage: UInt16) {
        // UIKit delivered the press itself already: it went as a press.
        guard let session = sink(), !held.contains(usage) else { return }
        commanded[usage] = CACurrentMediaTime()
        session.hardwareUsage(usage, down: true)
        session.hardwareUsage(usage, down: false)
        onTyped?()
    }

    /// Lets go of every hardware key the host holds: the app is leaving
    /// the front (a system shortcut such as Cmd+Tab took the keyboard
    /// before the key went up), or what Cmd means changed.
    func releaseHeldKeys() {
        guard !held.isEmpty else { return }
        if let session = sink() {
            for usage in held.sorted().reversed() { session.hardwareUsage(usage, down: false) }
        }
        NSLog("keyboard: let go of %d held keys", held.count)
        held.removeAll()
        swallowedUp.removeAll()
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !sendPresses(presses, down: true) { super.pressesBegan(presses, with: event) }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !sendPresses(presses, down: false) { super.pressesEnded(presses, with: event) }
    }

    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !sendPresses(presses, down: false) { super.pressesCancelled(presses, with: event) }
    }

    @discardableResult
    override func becomeFirstResponder() -> Bool {
        let done = super.becomeFirstResponder()
        if done { bar?.refresh() }
        return done
    }

    override func resignFirstResponder() -> Bool {
        let done = super.resignFirstResponder()
        if done {
            apply(typing.reset(fieldEmpty: false))
            bar?.refresh()
            onHide?()
        }
        return done
    }

    // MARK: Paste

    /// What the paste control hands over: to the session, which sends it
    /// to the host's clipboard, presses the host's paste key and says
    /// which (`SessionModel.paste`).
    var onPaste: ((String?, Data?) -> Void)?
    /// Asked first: true when Paste cannot send now, having said why. The
    /// pasteboard is then not read.
    var pasteRefused: (() -> Bool)?

    /// The paste control was tapped: the system hands over what is on the
    /// pasteboard without asking the user, since they asked by tapping.
    /// It goes to the host's clipboard and is pasted there.
    override func paste(itemProviders: [NSItemProvider]) {
        if pasteRefused?() == true { return }
        // What lands on the computer is no longer what the phone typed.
        resetPreview()
        guard let provider = itemProviders.first else { return }
        let send: (String?, Data?) -> Void = { [weak self] text, png in
            DispatchQueue.main.async { self?.onPaste?(text, png) }
        }
        if provider.canLoadObject(ofClass: NSString.self) {
            _ = provider.loadObject(ofClass: NSString.self) { object, _ in
                send(object as? String, nil)
            }
        } else if provider.canLoadObject(ofClass: UIImage.self) {
            _ = provider.loadObject(ofClass: UIImage.self) { object, _ in
                send(nil, (object as? UIImage)?.pngData())
            }
        }
    }

    override func canPaste(_ itemProviders: [NSItemProvider]) -> Bool { true }

    /// Paste from the field's own menu: the same as the key row's, onto
    /// the computer's clipboard and pasted there. The system's menu hands
    /// over the pasteboard without asking, as the paste control does.
    override func paste(_ sender: Any?) {
        if pasteRefused?() == true { return }
        resetPreview()
        let board = UIPasteboard.general
        if let text = board.string {
            onPaste?(text, nil)
        } else if let image = board.image {
            onPaste?(nil, image.pngData())
        }
    }

    // Never a focus item. Presenting a menu (the Session Bar's, the
    // computer switcher) turns UIKit's focus system on, which moves focus
    // to the first focusable item it finds, this field, and a focused text
    // view brings up the keyboard behind the menu. The field is made first
    // responder only by the Keyboard button; it needs no focus for that.
    override var canBecomeFocused: Bool { false }

    // Out of sight, no caret or edit menu. Seen, a text field's: its
    // menu edits what was typed (Cut, Copy, Paste, Select, Delete, a
    // spelling's replacement), and nothing that styles, shares or looks
    // things up.
    override func caretRect(for position: UITextPosition) -> CGRect {
        seen ? super.caretRect(for: position) : .zero
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        guard seen, typing.preview().editable else { return false }
        let edits: Set<Selector> = [
            #selector(cut(_:)), #selector(copy(_:)), #selector(paste(_:)), #selector(select(_:)),
            #selector(selectAll(_:)), #selector(delete(_:)),
        ]
        if edits.contains(action) || NSStringFromSelector(action).lowercased().contains("replace") {
            return super.canPerformAction(action, withSender: sender)
        }
        return false
    }
}

/// Where a keyboard's keys and text go: a session's computer (as keys
/// and text the computer types) or a terminal (as the bytes a terminal
/// sends).
protocol KeySink: AnyObject {
    func text(text: String)
    func tapKey(usage: UInt16)
    func key(usage: UInt16, down: Bool)
    /// A hardware keyboard's key, as UIKit reports it.
    func hardware(_ key: UIKey, down: Bool)
    /// A hardware key by its usage alone (a key command caught it, or it
    /// is being let go).
    func hardwareUsage(_ usage: UInt16, down: Bool)
}

extension Session: KeySink {
    func hardware(_ key: UIKey, down: Bool) {
        hardwareKey(usage: UInt16(key.keyCode.rawValue), down: down)
    }

    func hardwareUsage(_ usage: UInt16, down: Bool) {
        hardwareKey(usage: usage, down: down)
    }
}

extension TerminalSession: KeySink {
    func hardware(_ key: UIKey, down: Bool) {
        guard down, !key.modifierFlags.contains(.command) else { return }
        press(
            usage: UInt16(key.keyCode.rawValue), characters: key.characters,
            unmodified: key.charactersIgnoringModifiers,
            ctrl: key.modifierFlags.contains(.control), alt: key.modifierFlags.contains(.alternate),
            shift: key.modifierFlags.contains(.shift))
    }

    func hardwareUsage(_ usage: UInt16, down: Bool) {
        if down { tapKey(usage: usage) }
    }
}

/// The typing preview (brand/README.md, On Each Platform, "The typing
/// preview"): one line over the key row, the kit's Field on the key row's
/// ground, holding the keyboard's own field (`KeyboardField`), so it is a
/// text field under a finger: a caret to tap or drag, text to select and
/// replace, and the computer's field follows. It grows to three lines and
/// then scrolls. Before anything is typed it says what it is for, in two
/// lines where one won't hold it; hidden (a password) it says so in place
/// of the text. Hide or Show at its right end, the key that puts the
/// keyboard away beside it, and a mark at its left naming latched keys the
/// key row has scrolled out of view. Not shown with a hardware keyboard.
///
/// It sits in the session's view on the keyboard (`keyboardLayoutGuide`),
/// not in the key row: the field the keyboard types into cannot be inside
/// that keyboard's own accessory.
final class TypingBar: UIView {
    let field: KeyboardField

    /// Shown: the field has the keyboard, the on-screen one is up, and the
    /// field shows a preview.
    private(set) var shown = false
    /// Told when the bar shows, hides or changes its height.
    var onChange: (() -> Void)?

    private let row = UIStackView()
    private let marks = UILabel()
    private let box = UIView()
    /// The preview's words where the field shows no text of its own.
    private let words = UILabel()
    /// Holds the line's height at what the placeholder needs, unseen.
    private let sizer = UILabel()
    /// Hide and Show, a password field's words at the line's end.
    private let eye = UIButton(type: .system)
    /// Puts the keyboard away, beside the line and over Paste.
    private let hideKeyboard = UIButton(type: .system)
    private let topBorder = UIView()
    private var fieldHeight: NSLayoutConstraint!
    private var preview: TypingPreview
    /// The on-screen keyboard is up, not only the key row (a hardware
    /// keyboard shows the row alone).
    private var ownKeyboard = false
    private static let maxLines: CGFloat = 3
    private static let placeholder = Typing().preview().shown

    init(field: KeyboardField) {
        self.field = field
        preview = field.typingPreview
        super.init(frame: .zero)
        field.bar = self
        build()
        refresh()
        // The keyboard's own height, less the key row's: a hardware
        // keyboard shows the row alone, and then no preview (the
        // simulator reports the Mac's keyboard as connected even while it
        // shows its own, so it is the height that is checked).
        NotificationCenter.default.addObserver(
            forName: UIResponder.keyboardWillChangeFrameNotification, object: nil, queue: .main
        ) { [weak self] note in
            guard let end = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else { return }
            MainActor.assumeIsolated {
                guard let self, let screen = self.window?.windowScene?.screen else { return }
                let height = end.intersection(screen.bounds).height
                let row = self.field.inputAccessoryView?.bounds.height ?? 0
                self.ownKeyboard = height - row >= 120
                self.refresh()
            }
        }
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (self: TypingBar, _) in self.restyle() }
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    private func build() {
        backgroundColor = KitUI.background
        topBorder.backgroundColor = KitUI.border
        topBorder.translatesAutoresizingMaskIntoConstraints = false
        addSubview(topBorder)
        row.axis = .horizontal
        row.spacing = Kit.s8
        row.alignment = .center
        row.translatesAutoresizingMaskIntoConstraints = false
        addSubview(row)
        marks.font = TypeStyle.codeMedium.uiFont()
        marks.isHidden = true
        marks.setContentHuggingPriority(.required, for: .horizontal)
        marks.setContentCompressionResistancePriority(.required, for: .horizontal)
        box.layer.cornerRadius = Kit.radiusControl
        box.layer.cornerCurve = .continuous
        box.layer.borderWidth = Kit.border1
        box.translatesAutoresizingMaskIntoConstraints = false
        let font = KeyRow.font(.body)
        words.font = font
        words.isAccessibilityElement = false
        words.translatesAutoresizingMaskIntoConstraints = false
        // Unseen, the placeholder in two lines at most: the line's least
        // height, typed or not, so it never jumps.
        sizer.font = font
        sizer.text = Self.placeholder
        sizer.numberOfLines = 2
        sizer.alpha = 0
        sizer.isAccessibilityElement = false
        sizer.translatesAutoresizingMaskIntoConstraints = false
        field.font = font
        field.translatesAutoresizingMaskIntoConstraints = false
        eye.translatesAutoresizingMaskIntoConstraints = false
        var config = UIButton.Configuration.plain()
        config.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: Kit.s12, bottom: 0, trailing: Kit.s12)
        let label = KeyRow.font(.label)
        config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attributes in
            var attributes = attributes
            attributes.font = label
            return attributes
        }
        eye.configuration = config
        eye.setContentHuggingPriority(.required, for: .horizontal)
        eye.setContentCompressionResistancePriority(.required, for: .horizontal)
        eye.addAction(UIAction { [weak self] _ in self?.field.previewHidden.toggle() }, for: .touchUpInside)
        hideKeyboard.translatesAutoresizingMaskIntoConstraints = false
        hideKeyboard.setImage(
            UIImage(systemName: "keyboard.chevron.compact.down", withConfiguration: UIImage.SymbolConfiguration(pointSize: 17)),
            for: .normal)
        hideKeyboard.accessibilityLabel = "Hide Keyboard"
        hideKeyboard.addAction(UIAction { [weak self] _ in _ = self?.field.resignFirstResponder() }, for: .touchUpInside)
        box.addSubview(sizer)
        box.addSubview(words)
        box.addSubview(eye)
        row.addArrangedSubview(marks)
        row.addArrangedSubview(box)
        row.addArrangedSubview(hideKeyboard)
        // Over the box, not in it: out of sight the rest of the bar goes,
        // and the field stays as the keyboard's, unseen.
        addSubview(field)
        let side = Kit.control
        let least = Kit.controlInline + 12
        let low = box.heightAnchor.constraint(equalToConstant: least)
        low.priority = .defaultLow
        fieldHeight = field.heightAnchor.constraint(equalToConstant: least)
        NSLayoutConstraint.activate([
            topBorder.leadingAnchor.constraint(equalTo: leadingAnchor),
            topBorder.trailingAnchor.constraint(equalTo: trailingAnchor),
            topBorder.topAnchor.constraint(equalTo: topAnchor),
            topBorder.heightAnchor.constraint(equalToConstant: 1),
            // 4 around, as the key row under it; the row's own 4 at its
            // top is the gap between them.
            row.leadingAnchor.constraint(equalTo: safeAreaLayoutGuide.leadingAnchor, constant: 4),
            row.trailingAnchor.constraint(equalTo: safeAreaLayoutGuide.trailingAnchor, constant: -4),
            row.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            row.bottomAnchor.constraint(equalTo: bottomAnchor),
            row.heightAnchor.constraint(greaterThanOrEqualToConstant: side),
            box.heightAnchor.constraint(greaterThanOrEqualToConstant: least),
            low,
            sizer.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: Kit.s12),
            sizer.trailingAnchor.constraint(equalTo: eye.leadingAnchor),
            sizer.topAnchor.constraint(greaterThanOrEqualTo: box.topAnchor, constant: 6),
            sizer.bottomAnchor.constraint(lessThanOrEqualTo: box.bottomAnchor, constant: -6),
            sizer.centerYAnchor.constraint(equalTo: box.centerYAnchor),
            words.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: Kit.s12),
            words.centerYAnchor.constraint(equalTo: box.centerYAnchor),
            words.trailingAnchor.constraint(equalTo: eye.leadingAnchor),
            // The field fills the line between its left edge and Hide,
            // as tall as its text up to three lines.
            field.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: Kit.s12),
            field.trailingAnchor.constraint(equalTo: eye.leadingAnchor),
            field.centerYAnchor.constraint(equalTo: box.centerYAnchor),
            field.topAnchor.constraint(greaterThanOrEqualTo: box.topAnchor),
            field.bottomAnchor.constraint(lessThanOrEqualTo: box.bottomAnchor),
            fieldHeight,
            // Hide or Show at the field's right end, at least a finger's 44.
            eye.trailingAnchor.constraint(equalTo: box.trailingAnchor),
            eye.topAnchor.constraint(equalTo: box.topAnchor),
            eye.bottomAnchor.constraint(equalTo: box.bottomAnchor),
            eye.widthAnchor.constraint(greaterThanOrEqualToConstant: side),
            // Over Paste, the same size.
            hideKeyboard.widthAnchor.constraint(equalToConstant: side),
            hideKeyboard.heightAnchor.constraint(equalToConstant: side),
        ])
        restyle()
    }

    /// The preview, as the core has it now.
    func show(_ preview: TypingPreview) {
        self.preview = preview
        restyle()
        fit()
    }

    /// Shows the bar or puts it out of sight, as the keyboard stands. Out
    /// of sight the field stays where it is, drawing nothing, nearly clear
    /// (as the field always was before it was seen), and takes no touch.
    func refresh() {
        let now = field.isFirstResponder && field.showsPreview && ownKeyboard
        field.accessoryBorder(hidden: now)
        row.alpha = now ? 1 : 0
        topBorder.isHidden = !now
        backgroundColor = now ? KitUI.background : .clear
        field.seen = now
        field.alpha = now ? 1 : 0.02
        guard now != shown else { return }
        shown = now
        onChange?()
    }

    /// The field as tall as its text, up to three lines; past that it
    /// scrolls, keeping the caret in view.
    func fit() {
        let width = field.bounds.width
        guard width > 0, let font = field.font else { return }
        let line = font.lineHeight
        let inset = field.textContainerInset.top + field.textContainerInset.bottom
        let most = ceil(line * Self.maxLines + inset)
        let needed = ceil(field.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height)
        let height = min(max(needed, ceil(line + inset)), most)
        if abs(fieldHeight.constant - height) > 0.5 {
            fieldHeight.constant = height
            // After this layout pass: the session's view lays out again.
            if shown { DispatchQueue.main.async { [weak self] in self?.onChange?() } }
        }
        field.isScrollEnabled = needed > most
        if needed > most { field.scrollRangeToVisible(field.selectedRange) }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        fit()
    }

    // Out of sight it takes no touch: the picture under it has them. Not
    // by `isUserInteractionEnabled`, which would take the keyboard away
    // from the field in it.
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        shown ? super.hitTest(point, with: event) : nil
    }

    /// Latched keys the key row has scrolled out of view, named at the
    /// preview's left, so a latch is never invisible.
    func showMarks(_ names: [String]) {
        marks.text = names.joined(separator: " ")
        marks.isHidden = names.isEmpty
        marks.accessibilityLabel = names.isEmpty ? nil : "Latched: \(names.joined(separator: ", "))"
    }

    private func restyle() {
        let t = traitCollection
        box.backgroundColor = KitUI.surface.resolvedColor(with: t)
        box.layer.borderColor = KitUI.borderStrong.resolvedColor(with: t).cgColor
        backgroundColor = shown ? KitUI.background : .clear
        topBorder.backgroundColor = KitUI.border
        // The words stand in where the field shows nothing of its own:
        // nothing typed yet, hidden, or the Terminal Keyboard's line.
        let fieldShows = preview.editable && !preview.muted
        words.isHidden = fieldShows
        words.text = preview.shown
        words.textColor = (preview.muted ? KitUI.muted : KitUI.text).resolvedColor(with: t)
        // What it says in place of the text wraps, never cut; a terminal's
        // line keeps to one, cut at its start so the newest stays in view.
        words.numberOfLines = preview.muted ? 2 : 1
        words.lineBreakMode = preview.muted ? .byWordWrapping : .byTruncatingHead
        field.accessibilityLabel = preview.label
        field.accessibilityValue = preview.hidden ? preview.value : nil
        eye.configuration?.title = preview.toggle
        eye.tintColor = KitUI.accentText.resolvedColor(with: t)
        eye.accessibilityLabel = preview.eye
        // A key cap as Paste is under it, the same size.
        hideKeyboard.tintColor = KitUI.text.resolvedColor(with: t)
        hideKeyboard.backgroundColor = KitUI.surface.resolvedColor(with: t)
        hideKeyboard.layer.cornerRadius = Kit.radiusKey
        hideKeyboard.layer.borderWidth = Kit.border1
        hideKeyboard.layer.borderColor = KitUI.borderStrong.resolvedColor(with: t).cgColor
        marks.textColor = KitUI.accentText.resolvedColor(with: t)
    }
}

/// The row above the keyboard: the keys a phone keyboard lacks, in one
/// strip with Paste at the right. Which keys, in what order and under
/// what name (Cmd, Win or Super, by the computer) is the core's
/// (`keyRow`), so every phone has the same row. The typing preview sits
/// over it (`TypingBar`).
///
/// Every key is 44 points square (a finger's target), 2 apart, with a
/// wider gap between groups. On a 390-point phone the first seven show
/// without scrolling: Esc, Tab, Ctrl and the four arrows, which are what
/// tmux, vim and a shell reach for. Each edge the strip goes on past fades
/// under a chevron that scrolls it that way, as the Session Bar's row
/// does, so a strip cut cleanly between two keys still says it goes on.
/// Its words grow with the system's text up to the largest standard size
/// and stop, so a small phone keeps its keys and its preview whole.
///
/// Ctrl, Alt, Cmd and Shift latch for the next key, from the row or the
/// keyboard. The arrows, Del and Page Up and Down repeat while held; once
/// a key repeats, the strip stops scrolling until the finger lifts, so a
/// finger that drifts does not end the repeat.
private final class KeyRow: UIInputView, UIScrollViewDelegate {
    weak var field: KeyboardField? {
        didSet { pasteControl.target = field }
    }

    /// A key's side, and the gap between keys (brand/README.md, "Key Cap").
    private static let side = Kit.control
    private static let gap = Kit.s2
    private static let groupGap = Kit.s12
    /// Where the strip goes on past an edge: clear under the chevron there, so
    /// no key shows through it, and then the fade.
    private static let clearWidth = Kit.s20
    private static let fadeWidth = Kit.s16

    /// A style's font at the system's text size, up to the largest
    /// standard size.
    static func font(_ style: TypeStyle) -> UIFont {
        let now = UIApplication.shared.preferredContentSizeCategory
        let capped: UIContentSizeCategory = now > .extraExtraExtraLarge ? .extraExtraExtraLarge : now
        return style.uiFont(UITraitCollection(preferredContentSizeCategory: capped))
    }

    /// UIKit's paste control: pastes without the permission prompt, because
    /// the user tapped it. UIKit draws it out of process from colors it
    /// resolves once, so a dynamic color stays whatever the style was then:
    /// the control is made again, with the colors resolved, when the style
    /// changes (`restylePaste`).
    private var pasteControl = KeyRow.makePasteControl(UITraitCollection(userInterfaceStyle: .light))
    private var pasteStyle: UIUserInterfaceStyle = .light
    private var row: UIStackView!

    private static func makePasteControl(_ traits: UITraitCollection) -> UIPasteControl {
        let config = UIPasteControl.Configuration()
        config.displayMode = .iconOnly
        config.cornerStyle = .fixed
        config.baseBackgroundColor = KitUI.surface.resolvedColor(with: traits)
        config.baseForegroundColor = KitUI.text.resolvedColor(with: traits)
        let control = UIPasteControl(configuration: config)
        control.accessibilityLabel = "Paste on the Computer"
        control.layer.cornerRadius = Kit.radiusKey
        control.layer.borderWidth = Kit.border1
        control.layer.borderColor = KitUI.borderStrong.resolvedColor(with: traits).cgColor
        control.clipsToBounds = true
        control.widthAnchor.constraint(equalToConstant: side).isActive = true
        return control
    }

    /// Puts in a paste control drawn in the row's current style, if the
    /// one there was drawn in another.
    private func restylePaste() {
        let style = traitCollection.userInterfaceStyle == .dark ? UIUserInterfaceStyle.dark : .light
        guard style != pasteStyle, let row else { return }
        pasteStyle = style
        let fresh = Self.makePasteControl(traitCollection)
        fresh.target = field
        row.removeArrangedSubview(pasteControl)
        pasteControl.removeFromSuperview()
        row.addArrangedSubview(fresh)
        pasteControl = fresh
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        restylePaste()
    }

    private let scroll = KeyStrip()
    private let strip = UIStackView()

    /// The chevrons over the strip's cut edges.
    private let moreLeft = UIButton(type: .system)
    private let moreRight = UIButton(type: .system)
    private var latchedNow: Set<UInt16> = []
    private let fade = CAGradientLayer()
    private var modifierButtons: [UInt16: KeyCapButton] = [:]
    /// The modifiers' names on their caps, for the marks.
    private var modifierNames: [UInt16: String] = [:]
    /// Its top edge, which the typing preview carries while it shows.
    private let topBorder = UIView()
    /// The folded Session Bar at the row's start (`pillPlace`): the lamp,
    /// and the picture state's mark while there is one.
    private let tab = UIControl()
    private let tabLamp = UIView()
    private let tabMark = UIImageView(
        image: UIImage(
            systemName: "gauge.with.dots.needle.33percent",
            withConfiguration: UIImage.SymbolConfiguration(pointSize: 14, weight: .semibold)))
    var onTab: (() -> Void)?

    init() {
        super.init(frame: CGRect(x: 0, y: 0, width: 320, height: Self.height), inputViewStyle: .default)
        allowsSelfSizing = true
        backgroundColor = KitUI.background
        topBorder.backgroundColor = KitUI.border
        topBorder.translatesAutoresizingMaskIntoConstraints = false
        addSubview(topBorder)

        scroll.showsHorizontalScrollIndicator = false
        scroll.alwaysBounceHorizontal = false
        // A key lights and starts its repeat the moment it is touched; a
        // finger that moves first scrolls instead (`KeyStrip`).
        scroll.delaysContentTouches = false
        scroll.delegate = self
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.layer.mask = fade
        fade.startPoint = CGPoint(x: 0, y: 0.5)
        fade.endPoint = CGPoint(x: 1, y: 0.5)

        strip.axis = .horizontal
        strip.spacing = Self.gap
        strip.translatesAutoresizingMaskIntoConstraints = false
        fillStrip(hostOS: "")
        scroll.addSubview(strip)

        buildTab()
        let row = UIStackView(arrangedSubviews: [tab, scroll, pasteControl])
        self.row = row
        row.axis = .horizontal
        row.spacing = Self.gap
        // The Session Bar's tab stands apart from the keys, as Paste does.
        row.setCustomSpacing(Kit.s8, after: tab)
        // Paste stands apart from the strip, so the key the strip shows
        // fading at its edge never reads as one under Paste.
        row.setCustomSpacing(Kit.s8, after: scroll)
        row.translatesAutoresizingMaskIntoConstraints = false
        addSubview(row)
        NSLayoutConstraint.activate([
            topBorder.leadingAnchor.constraint(equalTo: leadingAnchor),
            topBorder.trailingAnchor.constraint(equalTo: trailingAnchor),
            topBorder.topAnchor.constraint(equalTo: topAnchor),
            topBorder.heightAnchor.constraint(equalToConstant: 1),
            row.leadingAnchor.constraint(equalTo: safeAreaLayoutGuide.leadingAnchor, constant: 4),
            row.trailingAnchor.constraint(equalTo: safeAreaLayoutGuide.trailingAnchor, constant: -4),
            row.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            row.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -4),
            row.heightAnchor.constraint(equalToConstant: Self.side),
            strip.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
            strip.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
            strip.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            strip.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            strip.heightAnchor.constraint(equalTo: scroll.frameLayoutGuide.heightAnchor),
        ])
        buildChevrons()
        restyle()
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (self: KeyRow, _) in
            self.restylePaste()
            self.restyle()
        }
    }

    /// The keys, 4 around them.
    private static let height = 4 + side + 4

    override var intrinsicContentSize: CGSize {
        CGSize(width: UIView.noIntrinsicMetric, height: Self.height)
    }

    /// The keys for a computer on `hostOS`: only the system key's name
    /// differs, so the row is made again only when that changes.
    private var keysFor: String?

    func fillStrip(hostOS: String) {
        let keys = keyRow(hostOs: hostOS)
        let names = keys.map(\.title).joined()
        guard names != keysFor else { return }
        keysFor = names
        for old in strip.arrangedSubviews {
            strip.removeArrangedSubview(old)
            old.removeFromSuperview()
        }
        modifierButtons = [:]
        modifierNames = [:]
        var last: UIView?
        for key in keys {
            let cap = button(for: key)
            // At least a finger's 44; a word (Home, Shift, PgUp) grows to
            // keep 10 beside it (`KeyCapButton`).
            cap.widthAnchor.constraint(greaterThanOrEqualToConstant: Self.side).isActive = true
            cap.setContentHuggingPriority(.required, for: .horizontal)
            strip.addArrangedSubview(cap)
            if key.startsGroup, let last { strip.setCustomSpacing(Self.groupGap, after: last) }
            last = cap
        }
        show(latched: latchedNow)
    }

    /// The typing preview over the row carries its top edge while it shows.
    func border(hidden: Bool) {
        topBorder.isHidden = hidden
    }

    /// A chevron over each edge the strip goes on past: it scrolls the
    /// strip most of its width that way.
    private func buildChevrons() {
        for (button, symbol, way, name) in [
            (moreLeft, "chevron.left", -1.0, "Earlier Keys"), (moreRight, "chevron.right", 1.0, "More Keys"),
        ] {
            button.translatesAutoresizingMaskIntoConstraints = false
            button.setImage(
                UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 12, weight: .semibold)),
                for: .normal)
            button.accessibilityLabel = name
            button.isHidden = true
            button.addAction(UIAction { [weak self] _ in
                guard let self else { return }
                let width = self.scroll.bounds.width
                let most = max(0, self.scroll.contentSize.width - width)
                let x = min(max(self.scroll.contentOffset.x + way * width * 0.75, 0), most)
                self.scroll.setContentOffset(CGPoint(x: x, y: 0), animated: true)
            }, for: .touchUpInside)
            addSubview(button)
            NSLayoutConstraint.activate([
                button.widthAnchor.constraint(equalToConstant: Kit.s24),
                button.topAnchor.constraint(equalTo: scroll.topAnchor),
                button.bottomAnchor.constraint(equalTo: scroll.bottomAnchor),
            ])
        }
        NSLayoutConstraint.activate([
            moreLeft.leadingAnchor.constraint(equalTo: scroll.leadingAnchor),
            moreRight.trailingAnchor.constraint(equalTo: scroll.trailingAnchor),
        ])
    }

    private func restyle() {
        let t = traitCollection
        for chevron in [moreLeft, moreRight] { chevron.tintColor = KitUI.muted.resolvedColor(with: t) }
        tab.backgroundColor = KitUI.surface.resolvedColor(with: t)
        tab.layer.borderColor = KitUI.borderStrong.resolvedColor(with: t).cgColor
        tabMark.tintColor = KitUI.warning.resolvedColor(with: t)
    }

    /// The tab: a key cap's size and look, the lamp centered, the mark
    /// beside it while the picture has a state.
    private func buildTab() {
        tab.layer.cornerRadius = Kit.radiusKey
        tab.layer.borderWidth = Kit.border1
        tab.isHidden = true
        tab.isAccessibilityElement = true
        tab.accessibilityTraits = .button
        tab.accessibilityHint = "Puts the keyboard away and unfolds the session's controls"
        let inside = UIStackView(arrangedSubviews: [tabLamp, tabMark])
        inside.axis = .horizontal
        inside.spacing = Kit.s4
        inside.alignment = .center
        inside.isUserInteractionEnabled = false
        inside.translatesAutoresizingMaskIntoConstraints = false
        tab.addSubview(inside)
        tabLamp.layer.cornerRadius = Kit.lamp / 2
        tabMark.isHidden = true
        tabMark.setContentHuggingPriority(.required, for: .horizontal)
        // As narrow as it can be: the keys' strip takes the rest.
        let snug = tab.widthAnchor.constraint(equalTo: inside.widthAnchor, constant: Kit.s20)
        snug.priority = .required - 1
        tab.setContentHuggingPriority(.required, for: .horizontal)
        tab.setContentCompressionResistancePriority(.required, for: .horizontal)
        NSLayoutConstraint.activate([
            snug,
            tab.widthAnchor.constraint(greaterThanOrEqualToConstant: Self.side),
            tab.widthAnchor.constraint(greaterThanOrEqualTo: inside.widthAnchor, constant: Kit.s20),
            inside.centerXAnchor.constraint(equalTo: tab.centerXAnchor),
            inside.centerYAnchor.constraint(equalTo: tab.centerYAnchor),
            tabLamp.widthAnchor.constraint(equalToConstant: Kit.lamp),
            tabLamp.heightAnchor.constraint(equalToConstant: Kit.lamp),
        ])
        tab.addAction(UIAction { [weak self] _ in self?.onTab?() }, for: .touchUpInside)
    }

    /// Shows the tab, or updates it: the lamp green while the session is
    /// live and amber while it is not, the mark while `marked`.
    func showTab(live: Bool, marked: Bool, label: String) {
        tab.isHidden = false
        tabLamp.backgroundColor = live ? KitUI.live : KitUI.warning
        tabMark.isHidden = !marked
        tab.accessibilityLabel = label
    }

    /// A latched key the strip has scrolled out of view is named at the
    /// preview's left, so a latch is never invisible.
    private func updateMarks() {
        let visible = scroll.bounds
        let order = [HID.control, HID.alt, HID.shift, HID.command]
        let names = order.compactMap { usage in modifierNames[usage].map { (usage, $0) } }
        let out = names.filter { usage, _ in
            guard latchedNow.contains(usage), let button = modifierButtons[usage] else { return false }
            let frame = button.convert(button.bounds, to: scroll)
            return !visible.contains(frame)
        }.map(\.1)
        field?.bar?.showMarks(out)
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    override func layoutSubviews() {
        super.layoutSubviews()
        updateFade()
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        updateFade()
        updateMarks()
    }

    /// Fades an edge while the strip goes on past it.
    private func updateFade() {
        let width = scroll.bounds.width
        guard width > 0 else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        fade.frame = scroll.bounds
        let more = (
            left: scroll.contentOffset.x > 1,
            right: scroll.contentOffset.x + width < scroll.contentSize.width - 1
        )
        let from = Double(Self.clearWidth / width), to = Double((Self.clearWidth + Self.fadeWidth) / width)
        let opaque = UIColor.black.cgColor, clear = UIColor.clear.cgColor
        fade.colors = [more.left ? clear : opaque, opaque, opaque, more.right ? clear : opaque]
        fade.locations = [from, to, 1 - to, 1 - from].map { NSNumber(value: $0) }
        CATransaction.commit()
        moreLeft.isHidden = !more.left
        moreRight.isHidden = !more.right
    }

    private func button(for key: RowKey) -> KeyCapButton {
        switch key.action {
        case let .key(usage, repeats):
            let b = KeyCapButton(title: key.title)
            b.accessibilityLabel = key.spoken
            if repeats {
                b.onRepeat = { [weak self] held in
                    self?.field?.combo(usage, holding: held)
                    UIDevice.current.playInputClick()
                }
                b.latchedNow = { [weak self] in self?.field?.latched ?? [] }
                b.onRepeating = { [weak self] on in self?.scroll.held = on }
            } else {
                b.addAction(UIAction { [weak self] _ in self?.field?.combo(usage); UIDevice.current.playInputClick() }, for: .touchUpInside)
            }
            return b
        case let .modifier(usage):
            let b = KeyCapButton(title: key.title)
            b.accessibilityLabel = key.spoken
            b.addAction(UIAction { [weak self] _ in
                Haptic.selection()
                self?.field?.toggle(usage)
                UIDevice.current.playInputClick()
            }, for: .touchUpInside)
            modifierButtons[usage] = b
            modifierNames[usage] = key.title
            return b
        case let .symbol(text):
            let b = KeyCapButton(title: text, mono: true)
            b.accessibilityLabel = key.spoken
            b.addAction(UIAction { [weak self] _ in self?.field?.symbol(text); UIDevice.current.playInputClick() }, for: .touchUpInside)
            return b
        }
    }

    func show(latched: Set<UInt16>) {
        for (usage, button) in modifierButtons {
            button.latched = latched.contains(usage)
        }
        latchedNow = latched
        updateMarks()
    }
}

/// The key row's strip: a finger that moves before a key repeats scrolls
/// it, taking the touch from the key; once a key repeats (`held`), it
/// neither scrolls nor takes the touch.
private final class KeyStrip: UIScrollView {
    var held = false {
        didSet { isScrollEnabled = !held }
    }

    override func touchesShouldCancel(in view: UIView) -> Bool { !held }
}

/// A key cap under a finger (brand/README.md, "Key Cap"): the surface
/// inside one outline in the strong border color, 1 point at the top and
/// sides and 2 at the bottom, 4 corner, 44 tall; latched, the accent-soft
/// fill.
final class KeyCapButton: UIControl {
    private let label = UILabel()
    private let face = CALayer()
    private let mono: Bool

    /// Set for a key that repeats while held: called once for a tap (on
    /// release, as every key acts), or, held past `repeatDelay`, at once
    /// and then every `repeatInterval` until the finger lifts, wherever it
    /// has drifted. It is given the latched keys as they were when the
    /// finger came down.
    var onRepeat: ((Set<UInt16>) -> Void)? {
        didSet { if onRepeat != nil, oldValue == nil { installRepeat() } }
    }
    /// Told when repeating starts and when it stops.
    var onRepeating: ((Bool) -> Void)?
    var latchedNow: () -> Set<UInt16> = { [] }
    static let repeatDelay: TimeInterval = 0.4
    static let repeatInterval: TimeInterval = 0.05
    private var repeatTimer: Timer?
    private var repeated = false
    private var heldLatched: Set<UInt16> = []

    var latched = false {
        didSet { restyle() }
    }

    override var isHighlighted: Bool {
        // The kit's press: at once and sinking, eased back when let go.
        didSet {
            guard isHighlighted != oldValue else { return restyle() }
            Motion.press(self, isHighlighted) { [weak self] in self?.restyle() }
        }
    }

    init(title: String, mono: Bool = false) {
        self.mono = mono
        super.init(frame: .zero)
        layer.cornerRadius = Kit.radiusKey
        layer.masksToBounds = true
        face.cornerRadius = Kit.radiusKey - 1
        layer.addSublayer(face)
        label.textAlignment = .center
        label.adjustsFontForContentSizeCategory = false
        label.translatesAutoresizingMaskIntoConstraints = false
        addSubview(label)
        NSLayoutConstraint.activate([
            label.centerXAnchor.constraint(equalTo: centerXAnchor),
            label.centerYAnchor.constraint(equalTo: centerYAnchor, constant: -1),
            label.leadingAnchor.constraint(greaterThanOrEqualTo: leadingAnchor, constant: 10),
            label.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -10),
        ])
        isAccessibilityElement = true
        accessibilityTraits = .keyboardKey
        setTitle(title, latched: false)
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (self: KeyCapButton, _) in self.restyle() }
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    private func installRepeat() {
        addAction(UIAction { [weak self] _ in self?.pressStarted() }, for: .touchDown)
        addAction(UIAction { [weak self] _ in self?.pressEnded(send: true) }, for: .touchUpInside)
        // A finger that drifts off the key keeps the repeat going until it
        // lifts; only lifting (inside or out) or the strip taking the
        // touch, before the repeat began, ends it.
        for event in [UIControl.Event.touchUpOutside, .touchCancel] {
            addAction(UIAction { [weak self] _ in self?.pressEnded(send: false) }, for: event)
        }
    }

    private func pressStarted() {
        repeatTimer?.invalidate()
        repeated = false
        heldLatched = latchedNow()
        repeatTimer = Timer.scheduledTimer(withTimeInterval: Self.repeatDelay, repeats: false) { [weak self] _ in
            guard let self else { return }
            self.repeated = true
            self.onRepeating?(true)
            self.onRepeat?(self.heldLatched)
            self.repeatTimer = Timer.scheduledTimer(withTimeInterval: Self.repeatInterval, repeats: true) { [weak self] _ in
                guard let self else { return }
                self.onRepeat?(self.heldLatched)
            }
        }
    }

    /// The finger lifted: a tap sends its one key now; a held key has
    /// sent its keys already. A touch the strip's scrolling took sends
    /// none.
    private func pressEnded(send: Bool) {
        repeatTimer?.invalidate()
        repeatTimer = nil
        if send && !repeated { onRepeat?(heldLatched) }
        if repeated { onRepeating?(false) }
        repeated = false
    }

    func setTitle(_ title: String, latched: Bool) {
        label.text = title
        label.font = KeyRow.font(mono ? .codeMedium : .keyCap)
        self.latched = latched
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        // One outline, thicker at the bottom: the cap's own color is the
        // outline, and the face sits inside it.
        face.frame = CGRect(x: 1, y: 1, width: bounds.width - 2, height: bounds.height - 3)
        CATransaction.commit()
    }

    private func restyle() {
        let t = traitCollection
        let fill: UIColor = isHighlighted ? KitUI.rowHover : (latched ? KitUI.accentSoft : KitUI.surface)
        backgroundColor = KitUI.borderStrong.resolvedColor(with: t)
        face.backgroundColor = fill.resolvedColor(with: t).cgColor
        label.textColor = (latched ? KitUI.accentText : KitUI.text).resolvedColor(with: t)
        accessibilityValue = latched ? "Latched" : nil
    }
}
