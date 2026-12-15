package com.paceremote.app.session

import android.content.Context
import android.text.Editable
import android.text.InputType
import android.text.Selection
import android.text.SpannableStringBuilder
import android.text.TextUtils
import android.util.Log
import android.view.KeyEvent
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputConnectionWrapper
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.pace_client.DeckAction
import uniffi.pace_client.Session
import uniffi.pace_client.TerminalSession
import uniffi.pace_client.Typed
import uniffi.pace_client.Typing
import uniffi.pace_client.TypingPreview
import uniffi.pace_client.TypingStep

/** USB HID usages from the keyboard page, as the wire carries keys. */
object HID {
    const val ENTER = 0x28
    const val ESCAPE = 0x29
    const val BACKSPACE = 0x2A
    const val TAB = 0x2B
    const val CONTROL = 0xE0

    /** An Android key code as the usage of the key in that place, or null for one that is not a key of a keyboard. */
    fun usage(keyCode: Int): Int? = when (keyCode) {
        in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z -> 0x04 + (keyCode - KeyEvent.KEYCODE_A)
        in KeyEvent.KEYCODE_1..KeyEvent.KEYCODE_9 -> 0x1E + (keyCode - KeyEvent.KEYCODE_1)
        KeyEvent.KEYCODE_0 -> 0x27
        KeyEvent.KEYCODE_ENTER -> ENTER
        KeyEvent.KEYCODE_ESCAPE -> ESCAPE
        KeyEvent.KEYCODE_DEL -> BACKSPACE
        KeyEvent.KEYCODE_TAB -> TAB
        KeyEvent.KEYCODE_SPACE -> 0x2C
        KeyEvent.KEYCODE_MINUS -> 0x2D
        KeyEvent.KEYCODE_EQUALS -> 0x2E
        KeyEvent.KEYCODE_LEFT_BRACKET -> 0x2F
        KeyEvent.KEYCODE_RIGHT_BRACKET -> 0x30
        KeyEvent.KEYCODE_BACKSLASH -> 0x31
        KeyEvent.KEYCODE_SEMICOLON -> 0x33
        KeyEvent.KEYCODE_APOSTROPHE -> 0x34
        KeyEvent.KEYCODE_GRAVE -> 0x35
        KeyEvent.KEYCODE_COMMA -> 0x36
        KeyEvent.KEYCODE_PERIOD -> 0x37
        KeyEvent.KEYCODE_SLASH -> 0x38
        KeyEvent.KEYCODE_CAPS_LOCK -> 0x39
        in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> 0x3A + (keyCode - KeyEvent.KEYCODE_F1)
        KeyEvent.KEYCODE_SYSRQ -> 0x46
        KeyEvent.KEYCODE_SCROLL_LOCK -> 0x47
        KeyEvent.KEYCODE_BREAK -> 0x48
        KeyEvent.KEYCODE_INSERT -> 0x49
        KeyEvent.KEYCODE_MOVE_HOME -> 0x4A
        KeyEvent.KEYCODE_PAGE_UP -> 0x4B
        KeyEvent.KEYCODE_FORWARD_DEL -> 0x4C
        KeyEvent.KEYCODE_MOVE_END -> 0x4D
        KeyEvent.KEYCODE_PAGE_DOWN -> 0x4E
        KeyEvent.KEYCODE_DPAD_RIGHT -> 0x4F
        KeyEvent.KEYCODE_DPAD_LEFT -> 0x50
        KeyEvent.KEYCODE_DPAD_DOWN -> 0x51
        KeyEvent.KEYCODE_DPAD_UP -> 0x52
        KeyEvent.KEYCODE_NUM_LOCK -> 0x53
        KeyEvent.KEYCODE_NUMPAD_DIVIDE -> 0x54
        KeyEvent.KEYCODE_NUMPAD_MULTIPLY -> 0x55
        KeyEvent.KEYCODE_NUMPAD_SUBTRACT -> 0x56
        KeyEvent.KEYCODE_NUMPAD_ADD -> 0x57
        KeyEvent.KEYCODE_NUMPAD_ENTER -> 0x58
        in KeyEvent.KEYCODE_NUMPAD_1..KeyEvent.KEYCODE_NUMPAD_9 -> 0x59 + (keyCode - KeyEvent.KEYCODE_NUMPAD_1)
        KeyEvent.KEYCODE_NUMPAD_0 -> 0x62
        KeyEvent.KEYCODE_NUMPAD_DOT -> 0x63
        KeyEvent.KEYCODE_MENU -> 0x65
        KeyEvent.KEYCODE_NUMPAD_EQUALS -> 0x67
        KeyEvent.KEYCODE_NUMPAD_COMMA -> 0x85
        KeyEvent.KEYCODE_RO -> 0x87
        KeyEvent.KEYCODE_KATAKANA_HIRAGANA -> 0x88
        KeyEvent.KEYCODE_YEN -> 0x89
        KeyEvent.KEYCODE_HENKAN -> 0x8A
        KeyEvent.KEYCODE_MUHENKAN -> 0x8B
        KeyEvent.KEYCODE_KANA -> 0x90
        KeyEvent.KEYCODE_EISU -> 0x91
        KeyEvent.KEYCODE_CTRL_LEFT -> 0xE0
        KeyEvent.KEYCODE_SHIFT_LEFT -> 0xE1
        KeyEvent.KEYCODE_ALT_LEFT -> 0xE2
        KeyEvent.KEYCODE_META_LEFT -> 0xE3
        KeyEvent.KEYCODE_CTRL_RIGHT -> 0xE4
        KeyEvent.KEYCODE_SHIFT_RIGHT -> 0xE5
        KeyEvent.KEYCODE_ALT_RIGHT -> 0xE6
        KeyEvent.KEYCODE_META_RIGHT -> 0xE7
        else -> null
    }

    /**
     * A media or volume key, when it is on a real keyboard. The phone's own
     * volume buttons and a headset's play button are the phone's.
     */
    fun mediaUsage(event: KeyEvent): Int? {
        val device = event.device ?: return null
        if (device.isVirtual || device.keyboardType != android.view.InputDevice.KEYBOARD_TYPE_ALPHABETIC) return null
        return when (event.keyCode) {
            KeyEvent.KEYCODE_VOLUME_MUTE -> 0x7F
            KeyEvent.KEYCODE_VOLUME_UP -> 0x80
            KeyEvent.KEYCODE_VOLUME_DOWN -> 0x81
            KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE, KeyEvent.KEYCODE_MEDIA_PLAY, KeyEvent.KEYCODE_MEDIA_PAUSE -> 0xE8
            KeyEvent.KEYCODE_MEDIA_STOP -> 0xE9
            KeyEvent.KEYCODE_MEDIA_PREVIOUS -> 0xEA
            KeyEvent.KEYCODE_MEDIA_NEXT -> 0xEB
            else -> null
        }
    }
}

/**
 * Where a keyboard's keys and text go: a session's computer (as keys and
 * text the computer types) or a terminal (as the bytes a terminal sends).
 */
interface KeySink {
    fun text(text: String)
    fun tapKey(usage: Int)
    fun key(usage: Int, down: Boolean)

    /** A hardware keyboard's key, as Android reports it. */
    fun hardware(usage: Int, event: KeyEvent, down: Boolean)
}

class SessionSink(private val session: Session) : KeySink {
    override fun text(text: String) = session.text(text)
    override fun tapKey(usage: Int) = session.tapKey(usage.toUShort())
    override fun key(usage: Int, down: Boolean) = session.key(usage.toUShort(), down)
    override fun hardware(usage: Int, event: KeyEvent, down: Boolean) = session.hardwareKey(usage.toUShort(), down)
}

class TerminalSink(private val session: TerminalSession) : KeySink {
    override fun text(text: String) = session.text(text)
    override fun tapKey(usage: Int) = session.tapKey(usage.toUShort())
    override fun key(usage: Int, down: Boolean) = session.key(usage.toUShort(), down)
    override fun hardware(usage: Int, event: KeyEvent, down: Boolean) {
        if (!down || event.isMetaPressed) return
        val typed = event.unicodeChar.takeIf { it > 0 }?.let { String(Character.toChars(it)) } ?: ""
        val plain = event.getUnicodeChar(0).takeIf { it > 0 }?.let { String(Character.toChars(it)) } ?: ""
        session.press(usage.toUShort(), typed, plain, event.isCtrlPressed, event.isAltPressed, event.isShiftPressed)
    }
}

/**
 * The on-screen keyboard's typing, between Android's input method and the
 * Rust core.
 *
 * Android types into a real text field (`KeyboardView`): the typing
 * preview over a session's key row, or out of sight in a terminal. So
 * autocorrection, suggestions, voice typing and input methods all work,
 * and a finger in it does what it does in any text field: place or drag
 * the caret, select, replace. The core (`pace_client::typing`, shared
 * with the iPhone app) says what each change of its text or selection
 * means for the computer: arrows to where it changed, backspaces for what
 * went, then the new text. The Terminal Keyboard, latched keys and the
 * preview's words are decided there too.
 *
 * What is here is the hookup: the field's text, the input method's calls,
 * hardware keyboards.
 */
class Keyboard {
    /** Where keys and text go: a session's computer, or a terminal. */
    var sink: () -> KeySink? = { null }

    /** Called with every key or text sent, so the session can say when it went nowhere. */
    var onTyped: (() -> Unit)? = null

    /** The field's traits changed: the input method is told to start over. */
    var onTraits: (() -> Unit)? = null

    private val typing = Typing()

    /** The field this keyboard types into. */
    internal var view: KeyboardView? = null

    /** Stands in for the field's text before there is a field. */
    private val spare: Editable = SpannableStringBuilder()

    /** What the field holds, as the input method sees it. */
    val content: Editable get() = view?.text ?: spare

    /** Paste from the field's own menu: the same as the key row's Paste. */
    var onPaste: (() -> Unit)? = null

    /** Set while the core's step is applied: what it does to the field is not news to the core. */
    private var applying = false

    /** The keys latched now, by HID usage. */
    var latched by mutableStateOf(setOf<Int>())
        private set
    var preview by mutableStateOf<TypingPreview>(typing.preview())
        private set

    /** Every keystroke goes at once, with nothing between it and the host. */
    var terminal = false
        set(value) {
            if (field == value) return
            field = value
            apply(typing.setTerminal(value))
            onTraits?.invoke()
        }

    /** The typing preview's text is hidden (for a password): suggestions go off with it. */
    var previewHidden by mutableStateOf(false)
        private set

    fun hidePreview(hidden: Boolean) {
        if (previewHidden == hidden) return
        previewHidden = hidden
        apply(typing.setHidden(hidden))
        onTraits?.invoke()
    }

    private var hiddenBefore = false

    /**
     * The focused field on the computer hides what is typed (a focus hint
     * said so): typing is hidden for as long as it has the focus, and goes
     * back to how the person had it after.
     */
    var fieldIsPassword = false
        set(value) {
            if (field == value) return
            field = value
            if (value) {
                hiddenBefore = previewHidden
                hidePreview(true)
            } else {
                hidePreview(hiddenBefore)
            }
        }

    /** Does what the core said: sends, empties the field, shows the latched keys and the preview. */
    private fun apply(step: TypingStep) {
        val sink = sink()
        for (item in step.send) {
            when (item) {
                is Typed.Text -> {
                    sink?.text(item.text)
                    onTyped?.invoke()
                }
                is Typed.Tap -> {
                    sink?.tapKey(item.usage.toInt())
                    onTyped?.invoke()
                }
                is Typed.Key -> sink?.key(item.usage.toInt(), item.down)
            }
        }
        applying = true
        if (step.clearField && content.isNotEmpty()) {
            content.clear()
            // The input method holds its own copy of the field: start it over.
            onTraits?.invoke()
        }
        step.caret?.let { caret ->
            val at = caret.toInt().coerceIn(0, content.length)
            Selection.setSelection(content, at)
        }
        applying = false
        latched = step.latched.map { it.toInt() }.toSet()
        preview = step.preview
    }

    // MARK: From the Input Method

    /**
     * The field's text or selection changed (typed, composed, corrected, a
     * finger moved the caret): its whole text and selection now, as UTF-16
     * offsets, which is what Android counts in.
     */
    fun fieldChanged() {
        if (applying) return
        val field = content
        val start = Selection.getSelectionStart(field).coerceAtLeast(0)
        val end = Selection.getSelectionEnd(field).coerceAtLeast(0)
        apply(typing.fieldChanged(field.toString(), start.toUInt(), end.toUInt()))
    }

    /** Nothing comes before the field's caret: it is empty, or the caret is at its start with nothing selected. */
    private fun atStart(): Boolean {
        val field = content
        return field.isEmpty() || (Selection.getSelectionStart(field) <= 0 && Selection.getSelectionEnd(field) <= 0)
    }

    /** The computer's focus moved (a focus hint): another field than before empties this one. */
    fun focusMoved(field: UInt) {
        apply(typing.focus(field))
    }

    /**
     * Text the input method commits, or a key of the key row types.
     * Returns whether the field takes it (its change then comes back
     * through `fieldChanged`).
     */
    fun insert(text: String): Boolean {
        val step = typing.insert(text)
        apply(step)
        return step.toField
    }

    /**
     * The keyboard's delete key. Returns whether the field deletes (see
     * `insert`). With nothing before the caret the computer deletes what
     * comes before the typed text, and the field keeps what it holds.
     */
    fun deleteBackward(): Boolean {
        val step = typing.deleteBackward(atStart())
        apply(step)
        return step.toField
    }

    /**
     * Empties the preview, and what the field holds: past this point the
     * device no longer knows what the computer's field holds (a tap on the
     * picture, another monitor, a reconnect, a paste).
     */
    fun resetPreview() {
        apply(typing.reset(content.isEmpty()))
    }

    /** The keyboard went away: what was typed is no longer followed. */
    fun keyboardHidden() {
        apply(typing.reset(false))
    }

    // MARK: Keys

    /**
     * The latched keys held around one key, then released. A key held down
     * on the key row repeats with the keys that were latched when it went
     * down (`holding`), so Ctrl+→ held moves word by word.
     */
    fun combo(usage: Int, holding: Set<Int>? = null) {
        if (sink() == null) return
        apply(typing.key(usage.toUShort(), holding?.map { it.toUShort() }))
    }

    /** A character from the key row: typed as text, or with latched keys, as the key that types it. */
    fun symbol(text: String) {
        // Through the field, at its caret, so the preview (and a
        // correction) holds it.
        if (insert(text)) {
            val field = content
            val start = Selection.getSelectionStart(field).coerceIn(0, field.length)
            val end = Selection.getSelectionEnd(field).coerceIn(start, field.length)
            field.replace(start, end, text)
            Selection.setSelection(field, start + text.length)
            fieldChanged()
            onTraits?.invoke()
        }
    }

    fun toggle(modifier: Int) {
        apply(typing.toggle(modifier.toUShort()))
    }

    /** A key of the laptop deck. `holding`: the keys latched when a repeating key went down. */
    fun deckPress(action: DeckAction, holding: Set<Int>? = null) {
        apply(typing.deckPress(action, holding?.map { it.toUShort() }))
    }

    // MARK: Hardware Keyboard

    /** Hardware keys the host has been told are down. */
    private val held = mutableSetOf<Int>()

    /**
     * A hardware keyboard's key, as its HID usage. Returns whether it was
     * sent; the text system never sees it, so nothing is typed twice.
     */
    fun hardwareKey(event: KeyEvent): Boolean {
        // The input method's own key events come through its connection.
        if (event.flags and KeyEvent.FLAG_SOFT_KEYBOARD != 0) return false
        val usage = HID.usage(event.keyCode) ?: HID.mediaUsage(event) ?: return false
        val sink = sink() ?: return false
        when (event.action) {
            KeyEvent.ACTION_DOWN -> {
                // Its keys move the computer's caret where the field cannot
                // follow: what the field holds no longer stands for its text.
                if (content.isNotEmpty()) resetPreview()
                // The system repeats a held key: the host repeats it itself.
                if (event.repeatCount > 0 && usage in held) return true
                held.add(usage)
                sink.hardware(usage, event, true)
                onTyped?.invoke()
            }
            KeyEvent.ACTION_UP -> {
                if (!held.remove(usage)) return true
                sink.hardware(usage, event, false)
            }
            else -> return false
        }
        return true
    }

    /**
     * Lets go of every hardware key the host holds: the app is leaving the
     * front (a system shortcut took the keyboard before the key went up),
     * or what Meta means changed.
     */
    fun releaseHeldKeys() {
        if (held.isEmpty()) return
        sink()?.let { sink -> for (usage in held.sortedDescending()) sink.key(usage, false) }
        Log.i("pace", "keyboard: let go of ${held.size} held keys")
        held.clear()
    }
}

/**
 * The text field Android's input method types into: the typing preview a
 * session's key row holds (`KeyRow`), or out of sight in a terminal, a
 * view one pixel across that takes the keyboard's focus.
 *
 * It is a real text field, so a finger does what it does in any: tap or
 * drag to place the caret (or swipe the keyboard's space bar), touch and
 * hold to select, the handles and the magnifier. Every change of its text
 * or selection goes to the core (`Keyboard.fieldChanged`) once the input
 * method's batch of edits is done. Its menu edits what was typed; Paste
 * there is the key row's Paste.
 *
 * A session's key row comes and goes with the keyboard, and the field with
 * it: put in the row, it takes the focus and the input method if the
 * keyboard is wanted up.
 */
class KeyboardView(context: Context) : EditText(context) {
    var keyboard: Keyboard? = null
        set(value) {
            field?.onTraits = null
            field?.view = null
            field = value
            value?.onTraits = { restart() }
            value?.view = this
        }

    /** A key the view's owner takes first (Back, while something is open over the picture). */
    var onHardwareKey: ((KeyEvent) -> Boolean)? = null

    private val manager get() = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager

    /** The keyboard is wanted up: a field put back in a window raises it again. */
    private var wanted = false

    /** The input method's edits not yet done: the core hears the field once they are. */
    private var batch = false
    private var changedInBatch = false

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        isSaveEnabled = false
        background = null
        setPadding(0, 0, 0, 0)
        // Its own type is plain text that wraps (a password's would draw
        // dots); what the input method is told is `onCreateInputConnection`'s.
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or
            InputType.TYPE_TEXT_FLAG_AUTO_CORRECT or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
        maxLines = 3
        isVerticalScrollBarEnabled = false
        importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO
        addTextChangedListener(object : android.text.TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
            override fun afterTextChanged(s: Editable?) = changed()
        })
        // Its menu: what edits the typed text, nothing that shares, looks
        // up or fills in.
        val edits = setOf(android.R.id.cut, android.R.id.copy, android.R.id.paste, android.R.id.pasteAsPlainText, android.R.id.selectAll)
        val trim = object : android.view.ActionMode.Callback {
            override fun onCreateActionMode(mode: android.view.ActionMode, menu: android.view.Menu) = true
            override fun onPrepareActionMode(mode: android.view.ActionMode, menu: android.view.Menu): Boolean {
                for (i in menu.size() - 1 downTo 0) {
                    val item = menu.getItem(i)
                    if (item.itemId !in edits) menu.removeItem(item.itemId)
                }
                return true
            }
            override fun onActionItemClicked(mode: android.view.ActionMode, item: android.view.MenuItem) = false
            override fun onDestroyActionMode(mode: android.view.ActionMode) {}
        }
        customSelectionActionModeCallback = trim
        customInsertionActionModeCallback = trim
    }

    /** The text, caret or selection changed: the core hears it now, or when the input method's batch is done. */
    private fun changed() {
        if (batch) {
            changedInBatch = true
        } else {
            keyboard?.fieldChanged()
        }
    }

    override fun onSelectionChanged(selStart: Int, selEnd: Int) {
        super.onSelectionChanged(selStart, selEnd)
        // Also called while the view is made, before there is a keyboard.
        if (keyboard != null) changed()
    }

    /** Takes a finger: off while the field shows nothing of its own (hidden, the Terminal Keyboard). */
    var touchable = true

    @android.annotation.SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: android.view.MotionEvent): Boolean = touchable && super.onTouchEvent(event)

    override fun onBeginBatchEdit() {
        super.onBeginBatchEdit()
        batch = true
    }

    override fun onEndBatchEdit() {
        super.onEndBatchEdit()
        batch = false
        if (changedInBatch) {
            changedInBatch = false
            keyboard?.fieldChanged()
        }
    }

    /** Paste from the field's menu goes the key row's way: onto the computer's clipboard, pasted there. */
    override fun onTextContextMenuItem(id: Int): Boolean {
        if (id == android.R.id.paste || id == android.R.id.pasteAsPlainText) {
            keyboard?.onPaste?.invoke()
            return true
        }
        return super.onTextContextMenuItem(id)
    }

    /** Tells the input method the field is not what it thinks: it reads it again. */
    fun restart() {
        if (hasFocus()) manager.restartInput(this)
    }

    fun show() {
        wanted = true
        if (!isAttachedToWindow) return
        requestFocus()
        post { manager.showSoftInput(this, 0) }
    }

    fun hide() {
        wanted = false
        manager.hideSoftInputFromWindow(windowToken, 0)
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        if (wanted) show()
    }

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(info: EditorInfo): InputConnection? {
        val keyboard = keyboard ?: return null
        val base = super.onCreateInputConnection(info) ?: return null
        info.inputType = when {
            // Every key as it is typed: nothing suggested, corrected or
            // learned, which is what a visible password field asks for.
            keyboard.terminal -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or
                InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            // Hidden typing (most often a password): no capital, correction
            // or suggestion, which a password field asks of every keyboard.
            keyboard.previewHidden -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD or
                InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            else -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_AUTO_CORRECT or
                InputType.TYPE_TEXT_FLAG_CAP_SENTENCES or InputType.TYPE_TEXT_FLAG_MULTI_LINE
        }
        info.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_ENTER_ACTION or
            if (keyboard.terminal || keyboard.previewHidden) EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING else 0
        info.initialCapsMode = TextUtils.getCapsMode(text, selectionStart.coerceAtLeast(0), info.inputType)
        return Connection(base, keyboard)
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean =
        onHardwareKey?.invoke(event) == true || keyboard?.hardwareKey(event) == true || super.onKeyDown(keyCode, event)

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean =
        onHardwareKey?.invoke(event) == true || keyboard?.hardwareKey(event) == true || super.onKeyUp(keyCode, event)

    /**
     * What the input method does to the field, before the field does it:
     * a latched key and the Terminal Keyboard take what is typed straight
     * to the computer, and a delete with nothing before the caret deletes
     * on the computer. Everything else edits the field, and its change
     * goes to the core: composing text included, so a word being typed
     * reaches the computer letter by letter, and when the input method
     * replaces it (a correction on the space bar, a suggestion tapped)
     * the difference goes out as arrows, backspaces and new text.
     */
    private class Connection(base: InputConnection, private val keyboard: Keyboard) : InputConnectionWrapper(base, true) {
        private val composing get() = BaseInputConnection.getComposingSpanStart(keyboard.content) >= 0

        override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
            // Text already being composed is replaced where it stands.
            if (!composing && !keyboard.insert(text.toString())) {
                // A latched combination, or the Terminal Keyboard: sent.
                return true
            }
            return super.commitText(text, newCursorPosition)
        }

        override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean {
            // The first letter after a latched key is the combination
            // (Ctrl, then c), not the start of a word.
            if (keyboard.latched.isNotEmpty() && text.length == 1 && !composing) {
                if (!keyboard.insert(text.toString())) {
                    finishComposingText()
                    return true
                }
            }
            return super.setComposingText(text, newCursorPosition)
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            if (beforeLength > 0 && nothingBefore()) {
                // Nothing here to delete: the computer deletes anyway.
                repeat(beforeLength) { keyboard.deleteBackward() }
                return true
            }
            if (beforeLength == 1 && afterLength == 0 && !keyboard.deleteBackward()) return true
            return super.deleteSurroundingText(beforeLength, afterLength)
        }

        override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int): Boolean {
            if (beforeLength > 0 && nothingBefore()) {
                repeat(beforeLength) { keyboard.deleteBackward() }
                return true
            }
            return super.deleteSurroundingTextInCodePoints(beforeLength, afterLength)
        }

        /** The caret at the field's start (or the field empty), nothing selected. */
        private fun nothingBefore(): Boolean {
            val field = keyboard.content
            return Selection.getSelectionStart(field) <= 0 && Selection.getSelectionEnd(field) <= 0
        }

        /** A key the input method presses itself: Delete and Enter, mostly, and arrows for a space bar that moves the caret. */
        override fun sendKeyEvent(event: KeyEvent): Boolean {
            if (event.action != KeyEvent.ACTION_DOWN) return true
            when (event.keyCode) {
                KeyEvent.KEYCODE_DEL -> {
                    val field = keyboard.content
                    if (Selection.getSelectionStart(field) == Selection.getSelectionEnd(field)) return deleteSurroundingText(1, 0)
                    // Text selected: it goes, as in any field.
                    if (!keyboard.deleteBackward()) return true
                    return super.commitText("", 1)
                }
                KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> return commitText("\n", 1)
            }
            val typed = event.unicodeChar
            if (typed > 0) return commitText(String(Character.toChars(typed)), 1)
            HID.usage(event.keyCode)?.let { keyboard.combo(it) }
            return true
        }

        override fun performEditorAction(actionCode: Int): Boolean = commitText("\n", 1)
    }
}

/**
 * Whether a keyboard with real keys is attached and open. The system's
 * own word for it (`hardKeyboardHidden`) is not enough: the emulator, and
 * some phones, count a built-in device with a few buttons as a keyboard.
 * So it is a keyboard with letters that came from outside: USB, Bluetooth
 * or a cover.
 */
fun hardwareKeyboard(context: android.content.Context, configuration: android.content.res.Configuration): Boolean {
    if (configuration.keyboard != android.content.res.Configuration.KEYBOARD_QWERTY ||
        configuration.hardKeyboardHidden != android.content.res.Configuration.HARDKEYBOARDHIDDEN_NO
    ) {
        return false
    }
    if (android.os.Build.VERSION.SDK_INT < 29) return true
    return android.view.InputDevice.getDeviceIds().any { id ->
        val device = android.view.InputDevice.getDevice(id) ?: return@any false
        !device.isVirtual && device.isExternal && device.keyboardType == android.view.InputDevice.KEYBOARD_TYPE_ALPHABETIC
    }
}
