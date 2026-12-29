package com.paceremote.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.Settings
import android.util.Size
import androidx.activity.compose.PredictiveBackHandler
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.Camera
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.lerp
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.FlowRowScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.delay
import uniffi.pace_client.ActivityRow
import uniffi.pace_client.Block
import uniffi.pace_client.Screen
import uniffi.pace_client.ButtonRole
import uniffi.pace_client.CodeLook
import uniffi.pace_client.Device
import uniffi.pace_client.FieldKind
import uniffi.pace_client.ActionsLook
import uniffi.pace_client.LargeCode
import uniffi.pace_client.Flow
import uniffi.pace_client.FlowButton
import uniffi.pace_client.FlowKind
import uniffi.pace_client.FlowListener
import uniffi.pace_client.LampKind
import uniffi.pace_client.Scan
import uniffi.pace_client.ToggleLook
import uniffi.pace_client.Tone
import uniffi.pace_client.scanReads
import zxingcpp.BarcodeReader
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.Executors
import kotlin.coroutines.cancellation.CancellationException
import uniffi.pace_client.TextStyle as FlowTextStyle

// Drawing a flow (`pace_client::flow`): the one place this app turns a
// flow's screen into Compose, and does what a flow asks of it.
//
// A flow is a walk a person takes through a change to their fleet
// (creating it, adding a machine, using the recovery code…). Its steps,
// its words and its work are in the Rust core, shared with the desktop and
// iPhone apps; here each kind of block is drawn once with the kit, as a
// sheet or as part of a page. Nothing in this file knows which flow it
// draws.

/** One flow the app is walking: the flow, and its screen as last read. */
class Walk(device: Device, kind: FlowKind, private val model: AppModel) {
    val flow: Flow = device.startFlow(kind)
    /** Invite a Guest's computer: a new sheet for it takes over from this one, kept listening. */
    val inviteFor: String? = (kind as? FlowKind.InviteGuest)?.computer
    /** Join as a Guest: on a device in no fleet, the only thing on screen. */
    val joins: Boolean = kind is FlowKind.JoinAsGuest
    /** Kept, its sheet closed, to say what it hears (`Flow.listens`). */
    var listening = false
    var screen by mutableStateOf(flow.screen())
        private set
    private var closed = false
    /**
     * The answers its banners offer ("Let In"), and those new since the
     * last screen: a request that just came, or a confirmation a press
     * raised, scrolls into view where it is. Nothing moves as it opens.
     */
    private var asks = asksOf(screen)
    var fresh by mutableStateOf(emptySet<String>())
        private set

    init {
        // Heard on one of the core's threads: hop to the main one.
        flow.watch(object : FlowListener {
            override fun changed() {
                mainHandler.post { if (!closed) refresh() }
            }
        })
    }

    /** Does what the flow asked since the last look, then reads its screen again. */
    fun refresh() {
        for (effect in flow.takeEffects()) model.perform(effect, this)
        model.followListening()
        if (listening && !flow.listens()) {
            model.stopListening(this)
            return
        }
        val now = flow.screen()
        if (now != screen) {
            val next = asksOf(now)
            fresh = next - asks
            asks = next
            screen = now
        }
        if (now.finished) model.finished(this)
    }

    private fun asksOf(screen: Screen): Set<String> =
        screen.blocks.filterIsInstance<Block.Banner>().mapNotNull { it.buttons.firstOrNull()?.id }.toSet()

    fun setText(id: String, text: String) {
        flow.setText(id, text)
        refresh()
    }

    fun setOn(id: String, on: Boolean) {
        flow.setOn(id, on)
        refresh()
    }

    fun press(id: String) {
        flow.press(id)
        refresh()
    }

    /**
     * The step's main button, for Done on the keyboard in a field: the first
     * enabled Primary button, or the sole enabled Primary choice when the
     * screen has no footer Primary button (such as Setup Step 1).
     */
    fun submit() {
        val main = screen.buttons.firstOrNull { it.role == ButtonRole.PRIMARY && it.enabled && it.busy == null }
        if (main != null) {
            press(main.id)
            return
        }
        val choices = screen.blocks.filterIsInstance<Block.Actions>().flatMap { it.actions }.map { it.button }
            .filter { it.role == ButtonRole.PRIMARY && it.enabled && it.busy == null }
            .map { it.id }
        if (choices.size == 1) press(choices.first())
    }

    fun close() {
        closed = true
        flow.end()
    }

    /** Its sheet closed: let go, unless it still listens for something the person must answer. */
    fun letGo() {
        if (flow.listens()) model.keepListening(this) else close()
    }

    /** Whether the screen shows a clock, which runs: it is read again each second. */
    val ticks: Boolean
        get() = screen.blocks.any {
            (it is Block.Working && it.clock != null) || (it is Block.QrPair && it.clock != null)
        }
}

/**
 * A flow as a sheet: its title in the bar with the button that leaves it,
 * its blocks, and its other buttons filling the width under them.
 */
@Composable
fun FlowSheet(walk: Walk, onClosed: () -> Unit) {
    val screen = walk.screen
    val focus = LocalFocusManager.current
    LaunchedEffect(screen.finished) { if (screen.finished) onClosed() }
    LaunchedEffect(walk) {
        while (true) {
            delay(1000)
            if (walk.ticks) walk.refresh()
        }
    }
    DisposableEffect(walk) { onDispose { walk.letGo() } }
    // Cancel at the bar's left, Done at its right: the flow's role says
    // which. Back, or a tap outside, presses whichever the sheet has.
    val leave = screen.buttons.firstOrNull { it.role == ButtonRole.CLOSE }
    val done = screen.buttons.firstOrNull { it.role == ButtonRole.DONE }
    val actions = screen.buttons.filter { it.role != ButtonRole.CLOSE && it.role != ButtonRole.DONE }
    val away = leave ?: done
    // Held sideways a phone's sheet is short: the step's one action goes
    // to the bar's right, where Done would be, so it is never below the
    // fold (Join as a Guest's Join). So is one above a laptop pose's crease.
    val short = LocalConfiguration.current.screenHeightDp < 480 ||
        Posture.fold?.let { it.halfOpen && it.width >= it.height } == true
    val barAction = actions.singleOrNull()
        ?.takeIf { short && done == null && it.role == ButtonRole.PRIMARY && it.busy == null }
    val right = done ?: barAction
    KitSheet(
        title = screen.title,
        subtitle = screen.subtitle,
        leave = leave?.label,
        leaveEnabled = away?.enabled ?: !screen.busy,
        onLeave = {
            focus.clearFocus()
            if (away != null) walk.press(away.id) else if (!screen.busy) onClosed()
        },
        action = right?.label,
        actionEnabled = right?.enabled ?: true,
        onAction = {
            focus.clearFocus()
            right?.let { walk.press(it.id) }
        },
        // A recovery code, or a passphrase being typed, stays out of
        // screenshots and the Recents thumbnail.
        secure = screen.blocks.any {
            (it is Block.Code && it.look == CodeLook.SECRET) ||
                (it is Block.Field && it.kind == FieldKind.SECRET && it.value.isNotEmpty())
        },
        // While the flow works ("Asking the computer…"), the sheet keeps
        // its height instead of shrinking and jumping back.
        holdHeight = screen.busy,
        // The step's buttons stay in the sheet's foot, where a thumb is,
        // while what is above them scrolls.
        footer = if (actions.isEmpty() || barAction != null) null else ({ for (button in actions) FlowButtonView(walk, button, fill = true) }),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
            FlowBlocks(walk, screen.blocks)
            // Why the action in the bar can't be pressed yet.
            if (barAction != null && !barAction.enabled && barAction.why.isNotEmpty()) {
                KitText(barAction.why, Type.small, color = Kit.colors.muted)
            }
        }
    }
}

/**
 * A sheet from the bottom: the background color, opaque, with the strong
 * border and a 16 corner; its bar is its own ground with the border under
 * it, so the sheet is one piece.
 */
@Composable
fun KitSheet(
    title: String,
    leave: String?,
    onLeave: () -> Unit,
    leaveEnabled: Boolean = true,
    action: String? = null,
    actionEnabled: Boolean = true,
    onAction: () -> Unit = {},
    scrolls: Boolean = true,
    /** What it shows is secret: kept out of screenshots, screen recordings and Recents. */
    secure: Boolean = false,
    /** Keep the height it reached, while what it shows is briefly shorter. */
    holdHeight: Boolean = false,
    /** Fixed under what scrolls, above the safe area and the keyboard. */
    footer: (@Composable ColumnScope.() -> Unit)? = null,
    /** Whose it is, under the title in the bar ("studio"): one header
     * on every sheet. */
    subtitle: String = "",
    content: @Composable () -> Unit,
) {
    val kit = Kit.colors
    val wide = Kit.wide
    // A short window (a phone held sideways, or the half above a laptop
    // pose's crease): the sheet takes nearly all of its height, and the
    // footer scrolls with the rest, so a field and the buttons under it
    // can both be reached.
    val short = LocalConfiguration.current.screenHeightDp < 480 ||
        Posture.fold?.let { it.halfOpen && it.width >= it.height } == true
    val density = LocalDensity.current
    var reached by remember { mutableStateOf(0.dp) }
    if (!holdHeight && !scrolls) reached = 0.dp
    Dialog(
        onDismissRequest = { if (leaveEnabled) onLeave() },
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        DialogDim()
        SecureWindow(secure)
        val back = predictiveBack(leaveEnabled, onLeave)
        // A sheet from the bottom on a phone; a dialog at the kit's width,
        // 32 from the window, where there is room.
        val shape = if (wide) Kit.continuous(Kit.radiusSheet) else Kit.continuous(Kit.radiusSheet, Kit.radiusSheet, 0.dp, 0.dp)
        val bottom = WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)
        // On a half-open fold the sheet keeps to one side of the crease:
        // above it stood up like a laptop, with the keyboard below.
        val creased = Posture.fold?.let { it.halfOpen && it.width >= it.height } == true
        Box(
            Modifier
                .fillMaxSize()
                .pointerInput(leaveEnabled) { if (leaveEnabled) detectTapGestures { onLeave() } }
                .padding(dialogRoomPadding(typing = true))
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                .then(
                    when {
                        creased -> Modifier.padding(horizontal = Kit.s32, vertical = Kit.s8)
                        wide && short -> Modifier.windowInsetsPadding(bottom).padding(horizontal = Kit.s32, vertical = Kit.s8)
                        wide -> Modifier.windowInsetsPadding(bottom).padding(Kit.s32)
                        else -> Modifier.padding(top = Kit.s32)
                    },
                ),
            contentAlignment = if (wide) Alignment.Center else Alignment.BottomCenter,
        ) {
            Column(
                Modifier
                    .backGesture(back)
                    .widthIn(max = Kit.dialogWide)
                    .then(if (scrolls) Modifier.fillMaxWidth() else Modifier.fillMaxSize())
                    .heightIn(min = if (holdHeight) reached else 0.dp)
                    .onSizeChanged {
                        val now = with(density) { it.height.toDp() }
                        if (now > reached || !holdHeight) reached = now
                    }
                    .then(if (kit.dark) Modifier else Modifier.shadow(16.dp, shape))
                    .clip(shape)
                    .background(kit.background)
                    .border(Kit.border1, if (kit.dark) kit.borderStrong else kit.border, shape)
                    .pointerInput(Unit) { detectTapGestures { } }
                    .then(if (wide) Modifier else Modifier.windowInsetsPadding(bottom)),
            ) {
                if (!wide) {
                    Box(
                        Modifier
                            .fillMaxWidth()
                            .padding(top = Kit.s8),
                        contentAlignment = Alignment.Center,
                    ) {
                        Box(
                            Modifier
                                .size(width = 36.dp, height = 4.dp)
                                .clip(CircleShape)
                                .background(kit.borderStrong),
                        )
                    }
                }
                // At the largest text sizes the buttons take a line of
                // their own over the title, so neither is cut to "C…".
                if (density.fontScale >= 1.5f) {
                    Column(Modifier.fillMaxWidth().padding(horizontal = Kit.s8)) {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 52.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (leave != null) {
                                KitButton(leave, onLeave, kind = ButtonKind.QUIET, enabled = leaveEnabled, bar = true)
                            }
                            Spacer(Modifier.weight(1f))
                            if (action != null) {
                                KitButton(action, onAction, kind = ButtonKind.QUIET, enabled = actionEnabled, bar = true)
                            }
                        }
                        Column(
                            Modifier
                                .fillMaxWidth()
                                .padding(bottom = Kit.s8)
                                .semantics(mergeDescendants = true) { heading() },
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            KitText(title, Type.heading, align = TextAlign.Center)
                            if (subtitle.isNotEmpty()) {
                                KitText(subtitle, Type.small, color = kit.muted, align = TextAlign.Center)
                            }
                        }
                    }
                } else {
                    // Cancel, the title and Done in a row: the title keeps the
                    // middle between two sides of one width, and wraps rather
                    // than run into a button at a large text size.
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = 52.dp)
                            .padding(horizontal = Kit.s8),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                            if (leave != null) {
                                KitButton(leave, onLeave, kind = ButtonKind.QUIET, enabled = leaveEnabled, bar = true)
                            }
                        }
                        Column(
                            Modifier
                                .weight(2f)
                                .padding(vertical = Kit.s8)
                                .semantics(mergeDescendants = true) { heading() },
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            KitText(title, Type.heading, maxLines = 3, align = TextAlign.Center)
                            if (subtitle.isNotEmpty()) {
                                KitText(subtitle, Type.small, color = kit.muted, maxLines = 1, align = TextAlign.Center)
                            }
                        }
                        Box(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
                            if (action != null) {
                                KitButton(action, onAction, kind = ButtonKind.QUIET, enabled = actionEnabled, bar = true)
                            }
                        }
                    }
                }
                Divider()
                val footerScrolls = short && scrolls && footer != null
                Box(
                    Modifier
                        .weight(1f, fill = !scrolls)
                        .fillMaxWidth()
                        .then(if (scrolls) Modifier.verticalScroll(rememberScrollState()).padding(if (wide) Kit.s24 else Kit.s16) else Modifier),
                ) {
                    if (footerScrolls) {
                        Column(verticalArrangement = Arrangement.spacedBy(Kit.s16)) {
                            content()
                            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8), content = footer!!)
                        }
                    } else {
                        content()
                    }
                }
                if (footer != null && !footerScrolls) {
                    Divider()
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .padding(if (wide) Kit.s24 else Kit.s16),
                        verticalArrangement = Arrangement.spacedBy(Kit.s8),
                        content = footer,
                    )
                }
            }
        }
    }
}

/**
 * A question or a short message (brand/README.md, "Dialog and Sheet"):
 * from the bottom on a phone, centered at 520 where there is room. The
 * title and the buttons stay while what is between them scrolls.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun KitDialog(
    title: String,
    onDismiss: () -> Unit,
    dismissable: Boolean = true,
    buttons: @Composable () -> Unit,
    content: @Composable ColumnScope.() -> Unit,
) {
    val kit = Kit.colors
    val wide = Kit.wide
    Dialog(
        onDismissRequest = { if (dismissable) onDismiss() },
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        DialogDim()
        val back = predictiveBack(dismissable, onDismiss)
        val shape = if (wide) Kit.continuous(Kit.radiusSheet) else Kit.continuous(Kit.radiusSheet, Kit.radiusSheet, 0.dp, 0.dp)
        val bottom = WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)
        // On a half-open fold the dialog keeps to one side of the crease:
        // below it stood up like a laptop, under the fingers, as iOS puts
        // an alert.
        val creased = Posture.fold?.let { it.halfOpen && it.width >= it.height } == true
        Box(
            Modifier
                .fillMaxSize()
                .pointerInput(dismissable) { if (dismissable) detectTapGestures { onDismiss() } }
                .padding(dialogRoomPadding(typing = false))
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                .then(
                    when {
                        creased -> Modifier.padding(horizontal = Kit.s32, vertical = Kit.s8)
                        wide && LocalConfiguration.current.screenHeightDp < 480 ->
                            Modifier.windowInsetsPadding(bottom).padding(horizontal = Kit.s32, vertical = Kit.s8)
                        wide -> Modifier.windowInsetsPadding(bottom).padding(Kit.s32)
                        else -> Modifier.padding(top = Kit.s32)
                    },
                ),
            contentAlignment = if (wide) Alignment.Center else Alignment.BottomCenter,
        ) {
            Column(
                Modifier
                    .backGesture(back)
                    .widthIn(max = Kit.dialog)
                    .fillMaxWidth()
                    .then(if (kit.dark) Modifier else Modifier.shadow(16.dp, shape))
                    .clip(shape)
                    .background(kit.surface)
                    .border(Kit.border1, if (kit.dark) kit.borderStrong else kit.border, shape)
                    .pointerInput(Unit) { detectTapGestures { } }
                    .then(if (wide) Modifier else Modifier.windowInsetsPadding(bottom))
                    .padding(if (wide) Kit.s24 else Kit.s16),
                verticalArrangement = Arrangement.spacedBy(Kit.s16),
            ) {
                KitText(title, Type.title, Modifier.semantics { heading() })
                Column(
                    Modifier
                        .weight(1f, fill = false)
                        .verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(Kit.s12),
                    content = content,
                )
                // One height, equal widths across the dialog (stacked when a
                // label would not fit), Cancel first and the action last.
                ButtonRow(content = buttons)
            }
        }
    }
}

/**
 * While `on`, this window (a dialog's own, and the activity's under it) is
 * kept out of screenshots, screen recordings and the Recents thumbnail;
 * cleared again when it goes.
 */
@Composable
fun SecureWindow(on: Boolean) {
    val view = LocalView.current
    val context = LocalContext.current
    DisposableEffect(on) {
        val windows = listOfNotNull((view.parent as? DialogWindowProvider)?.window, context.findActivity()?.window)
        val flag = android.view.WindowManager.LayoutParams.FLAG_SECURE
        val secure = on && !Launch.allowShots
        if (secure) windows.forEach { it.addFlags(flag) }
        onDispose { if (secure) windows.forEach { it.clearFlags(flag) } }
    }
}

/** The activity a context belongs to, through its wrappers. */
tailrec fun Context.findActivity(): android.app.Activity? = when (this) {
    is android.app.Activity -> this
    is android.content.ContextWrapper -> baseContext.findActivity()
    else -> null
}

/** The kit's backdrop behind a dialog (tokens.json "backdrop"): the window's dim at the theme's alpha. */
@Composable
private fun DialogDim() {
    val view = LocalView.current
    val dark = Kit.colors.dark
    val alpha = if (dark) Tokens.Theme.Dark.Backdrop.alpha else Tokens.Theme.Light.Backdrop.alpha
    SideEffect { (view.parent as? DialogWindowProvider)?.window?.setDimAmount(alpha) }
}

/**
 * Android's predictive Back: how far the gesture has come, from 0 to 1,
 * and `onBack` when it is let go past the point of no return.
 */
@Composable
fun predictiveBack(enabled: Boolean, onBack: () -> Unit): State<Float> {
    val progress = remember { mutableFloatStateOf(0f) }
    PredictiveBackHandler(enabled) { events ->
        try {
            events.collect { progress.floatValue = it.progress }
            onBack()
            progress.floatValue = 0f
        } catch (e: CancellationException) {
            progress.floatValue = 0f
            throw e
        }
    }
    return progress
}

/** What a Back gesture moves: it draws back from the edge as the finger comes in. */
fun Modifier.backGesture(progress: State<Float>): Modifier = graphicsLayer {
    val p = progress.value
    val shrink = 1f - 0.05f * p
    scaleX = shrink
    scaleY = shrink
    translationY = p * Kit.s24.toPx()
}

/** A flow as part of a page: its title and the line under it, its blocks, its buttons. */
@Composable
fun FlowPage(walk: Walk) {
    val screen = walk.screen
    // A screen can follow what the flow does not hear of (Tailscale
    // coming on): read again each second while it shows.
    LaunchedEffect(walk) {
        while (true) {
            delay(1000)
            walk.refresh()
        }
    }
    // Android's Back steps back where the flow says (`Screen.back`), as
    // Escape does on a desktop, before it leaves the app.
    val back = screen.back
    BackHandler(back != null) { back?.let { walk.press(it) } }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(Kit.s24)) {
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s4)) {
            KitText(screen.title, Type.display, Modifier.semantics { heading() })
            if (screen.subtitle.isNotEmpty()) Sentence(screen.subtitle, Type.body)
        }
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s16)) {
            FlowBlocks(walk, screen.blocks)
            // Stacked buttons share one width: the content column's.
            for (button in screen.buttons) FlowButtonView(walk, button, fill = true)
        }
    }
}

/**
 * One of a flow's buttons, in its role's look. Standing alone in a flow, a
 * Quiet button wears the Secondary's outline, as on every platform: bare
 * words read as text (brand/README.md, "Button").
 */
@Composable
fun FlowButtonView(walk: Walk, button: FlowButton, fill: Boolean = false, modifier: Modifier = Modifier, buttonModifier: Modifier = Modifier) {
    val focus = LocalFocusManager.current
    val kind = when (button.role) {
        ButtonRole.PRIMARY -> ButtonKind.PRIMARY
        ButtonRole.SECONDARY, ButtonRole.CLOSE, ButtonRole.DONE, ButtonRole.DESTRUCTIVE, ButtonRole.QUIET -> ButtonKind.SECONDARY
        ButtonRole.DANGER -> ButtonKind.DANGER
    }
    Column(modifier, verticalArrangement = Arrangement.spacedBy(Kit.s4)) {
        KitButton(
            button.busy ?: button.label,
            modifier = buttonModifier,
            onClick = {
                // The keyboard goes away, so what a step says below it shows.
                focus.clearFocus()
                walk.press(button.id)
            },
            // Busy, it keeps its full color and takes no press: the
            // spinner says it is working, not that it is unavailable.
            kind = kind, fill = fill, busy = button.busy != null,
            enabled = button.enabled,
            destructive = button.role == ButtonRole.DESTRUCTIVE,
        )
        if (!button.enabled && button.why.isNotEmpty()) Sentence(button.why, Type.small)
    }
}

/**
 * A flow's blocks, top to bottom. A step's heading takes the blocks after
 * it as its content, up to the next step.
 */
@Composable
fun FlowBlocks(walk: Walk, blocks: List<Block>) {
    // The field the flow says the person types in now takes the keyboard,
    // unless the camera is the first way in on a phone (`focus`, `scan`).
    val focusField = blocks.filterIsInstance<Block.Field>()
        .firstOrNull { it.focus && it.enabled && it.scan == null }?.id
    CompositionLocalProvider(LocalFocusField provides focusField) { FlowBlocksIn(walk, blocks) }
}

/** The field a sheet puts the cursor in when it opens, by its id. */
private val LocalFocusField = staticCompositionLocalOf<String?> { null }

@Composable
private fun FlowBlocksIn(walk: Walk, blocks: List<Block>) {
    // The blocks in runs: a step with its content, or one block alone.
    val runs = mutableListOf<Pair<Block.Step?, MutableList<Block>>>()
    for (block in blocks) {
        if (block is Block.Step) {
            runs.add(block to mutableListOf())
        } else if (runs.isNotEmpty()) {
            // A step's content, or the blocks before the first step, together.
            runs.last().second.add(block)
        } else {
            runs.add(null to mutableListOf(block))
        }
    }
    for ((step, inside) in runs) {
        if (step != null) {
            // A step's way back (Edit Name, Change) rides on its line.
            val beside = inside.filter { it.isBeside }
            Step(
                step.number.toInt(), step.title, step.state,
                trailing = if (beside.isEmpty()) null else ({ for (b in beside) BesideActions(walk, b as Block.Actions) }),
            ) {
                BlockRun(walk, inside.filterNot { it.isBeside })
            }
        } else {
            BlockRun(walk, inside)
        }
    }
}

/** A Quiet action the flow puts on the line of the heading or step above it. */
private val Block.isBeside: Boolean
    get() = this is Block.Actions && look == ActionsLook.BESIDE

/** A Quiet action on the line of a heading or a finished step. */
@Composable
private fun BesideActions(walk: Walk, block: Block.Actions) {
    val focus = LocalFocusManager.current
    Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8)) {
        for (action in block.actions) {
            val b = action.button
            // One width for every way back down the column (Edit Name,
            // Change), so their edges line up.
            KitButton(
                b.busy ?: b.label,
                {
                    focus.clearFocus()
                    walk.press(b.id)
                },
                Modifier.widthIn(min = Kit.buttonMin),
                kind = ButtonKind.QUIET, busy = b.busy != null, enabled = b.enabled && b.busy == null,
            )
        }
    }
}

/**
 * Blocks in order; a heading with a Quiet action beside it shares its
 * line.
 */
@Composable
private fun BlockRun(walk: Walk, blocks: List<Block>) {
    var i = 0
    while (i < blocks.size) {
        val block = blocks[i]
        val next = blocks.getOrNull(i + 1)
        if (block is Block.Heading && next != null && next.isBeside) {
            Row(Modifier.fillMaxWidth().padding(top = Kit.s4), verticalAlignment = Alignment.CenterVertically) {
                Heading(block.text, Modifier.weight(1f))
                BesideActions(walk, next as Block.Actions)
            }
            i += 2
        } else {
            FlowBlock(walk, block)
            i++
        }
    }
}

/**
 * A group of actions as the flow says to draw it (brand/README.md, "Button
 * Groups and Choice Rows"): alternatives as choice rows of one width, or
 * buttons stacked at the column's width, each with its sentence under it.
 */
@Composable
private fun ActionsBlock(walk: Walk, block: Block.Actions) {
    when (block.look) {
        ActionsLook.CHOICES -> Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
            for (action in block.actions) {
                val b = action.button
                ChoiceRow(b.label, action.text, b.role, b.busy, b.enabled, b.why) { walk.press(b.id) }
            }
        }
        // On a phone what fixes a status is a stack too.
        ActionsLook.STACK, ActionsLook.FIX -> Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
            for (action in block.actions) {
                FlowButtonView(walk, action.button, fill = true)
                if (action.text.isNotEmpty()) Sentence(action.text, Type.small)
            }
        }
        ActionsLook.BESIDE -> Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) { BesideActions(walk, block) }
    }
}

/**
 * One choice among others: a single tappable surface the column's width,
 * its Title Case label with the sentence under it and a chevron at its
 * end; the step's one Primary choice in the accent's fill, the others the
 * Secondary's surface and strong border, the control's 8 corner.
 */
@Composable
fun ChoiceRow(
    label: String,
    text: String,
    role: ButtonRole = ButtonRole.SECONDARY,
    busy: String? = null,
    enabled: Boolean = true,
    why: String = "",
    onPress: () -> Unit,
) {
    val kit = Kit.colors
    val focus = LocalFocusManager.current
    val source = remember { MutableInteractionSource() }
    val press = Kit.press(source)
    val primary = role == ButtonRole.PRIMARY
    val danger = role == ButtonRole.DESTRUCTIVE || role == ButtonRole.DANGER
    val active = enabled && busy == null
    val shape = Kit.continuous(Kit.radiusControl)
    val fg = when {
        primary -> kit.onAccent
        danger -> kit.dangerText
        else -> kit.text
    }
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s4)) {
        Row(
            Modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = Kit.choiceRowMin)
                .focusRing(source, Kit.radiusControl)
                .alpha(if (enabled) 1f else Kit.disabledAlpha)
                .sink(press)
                .clip(shape)
                .background(if (primary) lerp(kit.accent, kit.accentHover, press) else lerp(kit.surface, kit.rowHover, press))
                .then(if (primary) Modifier else Modifier.border(Kit.border1, kit.borderStrong, shape))
                .clickable(source, indication = null, enabled = active, role = Role.Button) {
                    focus.clearFocus()
                    onPress()
                }
                .padding(horizontal = Kit.s16, vertical = Kit.s12),
            horizontalArrangement = Arrangement.spacedBy(Kit.s12),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                KitText(busy ?: label, Type.label, color = fg)
                if (text.isNotEmpty()) Sentence(text, Type.small, color = if (primary) kit.onAccent.copy(alpha = Tokens.Opacity.onAccentDetail) else kit.muted)
            }
            if (busy != null) Spinner(color = fg) else KitIcon(Icon.CHEVRON_RIGHT, size = Kit.icon, color = if (primary) fg else kit.muted)
        }
        if (!enabled && why.isNotEmpty()) Sentence(why, Type.small)
    }
}

@Composable
private fun FlowBlock(walk: Walk, block: Block) {
    val kit = Kit.colors
    when (block) {
        is Block.Text -> Sentence(
            block.text,
            if (block.style == FlowTextStyle.BODY) Type.body else Type.small,
            color = when (block.style) {
                FlowTextStyle.WARNING -> kit.warningText
                FlowTextStyle.DANGER -> kit.dangerText
                else -> kit.muted
            },
        )
        is Block.Heading -> Heading(block.text, Modifier.padding(top = Kit.s4))
        // Drawn by `FlowBlocks`, with its content.
        is Block.Step -> {}
        is Block.Field -> FieldBlock(walk, block)
        is Block.Toggle -> ToggleBlock(
            walk, block, detail = if (block.enabled || block.why.isEmpty()) block.detail else block.why,
        )
        is Block.Code -> CodeView(block, walk.screen.subtitle)
        is Block.Banner -> {
            // A question new since the last screen comes into view.
            val ask = block.buttons.firstOrNull()?.id
            val into = remember { BringIntoViewRequester() }
            LaunchedEffect(ask, walk.fresh) { if (ask != null && ask in walk.fresh) into.bringIntoView() }
            Box(Modifier.bringIntoViewRequester(into)) {
                FlowBanner(
                    tone = block.tone,
                    title = block.title,
                    text = block.text,
                    // One button that fixes it, or an answer and its other way:
                    // side by side, the main one last, as in a dialog.
                    button = if (block.buttons.isEmpty()) null else ({
                        ButtonRow { for (b in block.buttons.reversed()) FlowButtonView(walk, b, fill = true) }
                    }),
                )
            }
        }
        else -> FlowBlockRest(walk, block)
    }
}

/**
 * An invite link to hand over (brand/README.md, "Invite Link"): its QR code,
 * which a tap shows large, and Copy Link and Share… side by side. The link
 * itself is never shown: a key to hand over, not words to read.
 */
@Composable
fun InviteLink(link: String, large: LargeCode?, computer: String = "") {
    val context = LocalContext.current
    val kit = Kit.colors
    var copied by remember { mutableStateOf(false) }
    var showing by remember { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(Kit.copiedFor.toLong())
            copied = false
        }
    }
    if (showing && large != null) LargeCodeSheet(large) { showing = false }
    Column(
        Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(Kit.s16),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(Modifier.clickable(enabled = large != null, role = Role.Button, onClickLabel = "View Larger") { showing = true }) {
            QRPanel(link, name = "QR Code of the Invite Link")
        }
        ButtonRow {
            KitButton(
                if (copied) "Copied" else "Copy Link",
                {
                    copyToClipboard(context, link)
                    copied = true
                },
                icon = if (copied) Icon.CHECK else Icon.COPY,
            )
            KitButton("Share…", { shareText(context, uniffi.pace_client.inviteShareText(link, computer), "Share Invite Link") }, icon = Icon.SHARE)
        }
    }
}

/** The system's share sheet, for words to send: a message, an email, a password manager. */
fun shareText(context: Context, text: String, title: String) {
    val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
    context.startActivity(Intent.createChooser(send, title).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
}

/** A code a flow shows, and its large-print view (the core's `LargeCode`), which a tap opens. */
@Composable
private fun CodeView(block: Block.Code, computer: String = "") {
    val kit = Kit.colors
    var showing by remember { mutableStateOf(false) }
    val large = block.large
    if (showing && large != null) LargeCodeSheet(large) { showing = false }
    when (block.look) {
        CodeLook.JOIN -> Column(
            Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(Kit.s16),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            SelectionContainer {
                // One line at any width: it is read across a desk and
                // typed. A tap shows it larger still.
                BasicText(
                    block.text,
                    Modifier
                        .fillMaxWidth()
                        .clickable(enabled = large != null, role = Role.Button) { showing = true }
                        .semantics { contentDescription = "Join Code: ${block.text}" },
                    style = Type.joinCode.copy(color = kit.text, textAlign = TextAlign.Center),
                    maxLines = 1,
                    autoSize = TextAutoSize.StepBased(minFontSize = 14.sp, maxFontSize = Type.joinCode.fontSize),
                )
            }
            Box(Modifier.clickable(enabled = large != null, role = Role.Button, onClickLabel = "View Larger") { showing = true }) {
                QRPanel(block.text)
            }
        }
        CodeLook.LINK -> InviteLink(block.text, large, computer)
        CodeLook.SECRET -> CodeBlock(block.text, groups = true, onExpand = if (large != null) ({ showing = true }) else null)
        CodeLook.COMMAND, CodeLook.FINGERPRINT -> CodeBlock(block.text)
    }
}

@Composable
private fun FlowBlockRest(walk: Walk, block: Block) {
    val kit = Kit.colors
    when (block) {
        // One status row on every platform: the name at the left, its lamp
        // (or the spinner) and word at the right, what it means under them.
        is Block.Status -> StatusBlock(block)
        is Block.Working -> Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.Top) {
            Box(Modifier.padding(top = 3.dp)) { Spinner(12.dp) }
            androidx.compose.material3.Text(
                buildAnnotatedString {
                    append(sentence(block.text))
                    block.clock?.let { withStyle(SpanStyle(fontFamily = Face.mono, fontSize = Type.code.fontSize)) { append(" $it") } }
                },
                style = Type.small, color = kit.muted,
            )
        }
        is Block.Actions -> ActionsBlock(walk, block)
        is Block.Change -> Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.CenterVertically) {
            KitText(block.label, Type.small, color = kit.muted)
            KitText(block.was, Type.code, color = kit.muted)
            KitText("→", Type.small, color = kit.muted)
            KitText(block.now, Type.code)
        }
        is Block.Activity -> ActivityRowView(block.row)
        is Block.RadioGroup -> RadioGroupBlock(walk, block)
        is Block.Segmented -> SegmentedBlock(walk, block)
        is Block.QrPair -> QrPairBlock(block)
        is Block.Disclosure -> DisclosureBlock(walk, block)
        is Block.Permission -> PermissionBlock(walk, block)
        is Block.Divider -> Divider()
        // Drawn by `FlowBlock`.
        else -> {}
    }
}

@Composable
private fun FieldBlock(walk: Walk, block: Block.Field) {
    var scanning by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val scan = block.scan
    val focus = remember { FocusRequester() }
    val autofocus = LocalFocusField.current == block.id
    LaunchedEffect(autofocus) { if (autofocus) runCatching { focus.requestFocus() } }
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
        if (scan != null) {
            val available = canScan(context)
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s4)) {
                KitButton(scan.label, { scanning = true }, fill = true, enabled = block.enabled && available)
                if (!available) {
                    KitText("Camera scanning isn't available on this device.", Type.small, color = Kit.colors.muted)
                }
            }
            if (scanning) {
                ScanCodeSheet(scan, onCancel = { scanning = false }) { found ->
                    scanning = false
                    walk.setText(block.id, found)
                    walk.press("scanned")
                }
            }
        }
        Field(
            label = block.label,
            text = block.value,
            onChange = { walk.setText(block.id, it) },
            prompt = block.placeholder,
            hint = block.hint.ifEmpty { null },
            error = block.error,
            // Its keyboard and face are its kind's (`FieldKind`); the flow
            // keeps a code in capitals.
            mono = block.kind != FieldKind.NAME,
            url = block.kind == FieldKind.ADDRESS,
            secure = block.kind == FieldKind.SECRET,
            capitals = block.kind == FieldKind.CODE,
            words = block.kind == FieldKind.NAME,
            enabled = block.enabled,
            onSubmit = { walk.submit() },
            focusRequester = focus,
        )
    }
}


@Composable
private fun ToggleBlock(walk: Walk, block: Block.Toggle, detail: String) {
    val kit = Kit.colors
    val enabled = block.enabled && !block.pending
    val words: @Composable (Modifier) -> Unit = { modifier ->
        Column(modifier, verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
            LabelWithBadge(block.label, if (block.look == ToggleLook.SWITCH) "" else block.badge, if (enabled || block.badge.isNotEmpty()) kit.text else kit.muted)
            if (detail.isNotEmpty()) Sentence(detail, Type.small)
        }
    }
    if (block.look == ToggleLook.SWITCH) {
        Row(
            Modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = Kit.control),
            horizontalArrangement = Arrangement.spacedBy(Kit.s12),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            words(Modifier.weight(1f))
            KitSwitch(block.on, { walk.setOn(block.id, it) }, block.label, block.enabled, busy = block.pending)
        }
    } else {
        // A row with a check box: a whole-row target, the kit's way of
        // choosing more than one.
        Row(
            Modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = Kit.control)
                .clickable(enabled = enabled, role = Role.Checkbox) { walk.setOn(block.id, !block.on) }
                .semantics { selected = block.on },
            horizontalArrangement = Arrangement.spacedBy(Kit.s12),
            verticalAlignment = Alignment.Top,
        ) {
            val box = Kit.continuous(Kit.radiusKey)
            Box(
                Modifier
                    .padding(top = Kit.s2)
                    .size(Kit.icon)
                    .background(if (block.on) kit.accent else kit.surface, box)
                    .border(Kit.border1, if (block.on) kit.accent else kit.borderStrong, box),
                contentAlignment = Alignment.Center,
            ) {
                if (block.on) KitIcon(Icon.CHECK, size = Kit.s12, color = kit.onAccent)
            }
            words(Modifier.weight(1f))
        }
    }
}

/**
 * A choice's label with its badge ("Recommended") right after it on the
 * same line, so the description under them keeps the row's full width.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LabelWithBadge(label: String, badge: String, color: Color) {
    val kit = Kit.colors
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(Kit.s8),
        verticalArrangement = Arrangement.spacedBy(Kit.s4),
        itemVerticalAlignment = Alignment.CenterVertically,
    ) {
        KitText(label, Type.label, color = color)
        if (badge.isNotEmpty()) {
            val pill = Kit.continuous(Kit.radiusKey)
            Box(
                Modifier
                    .background(kit.sunken, pill)
                    .border(Kit.border1, kit.border, pill)
                    .padding(horizontal = Kit.s8, vertical = Kit.s2),
            ) {
                KitText(badge, Type.status, color = kit.muted, maxLines = 1)
            }
        }
    }
}

/**
 * What a flow says for as long as it is true: on the soft tint of its
 * tone, a title, what is wrong, and the one button that fixes it.
 */
@Composable
fun FlowBanner(
    tone: Tone,
    title: String,
    text: String,
    action: String? = null,
    dismiss: (() -> Unit)? = null,
    button: (@Composable () -> Unit)? = null,
    perform: () -> Unit = {},
) {
    val kit = Kit.colors
    val lamp = when (tone) {
        Tone.LIVE -> LampKind.LIVE
        Tone.GOOD -> LampKind.GOOD
        // While something runs: the spinner in the mark.
        Tone.WORKING -> null
        Tone.WARNING -> LampKind.WARNING
        Tone.DANGER -> LampKind.FAILED
    }
    // One the person may put away has the close mark at its corner,
    // named Dismiss, as on every platform.
    KitBanner(lamp, title, action, perform, button = button, dismiss = dismiss) {
        if (text.isNotEmpty()) SelectionContainer { Sentence(text, Type.small, color = kit.muted) }
    }
}

/** The kit's one clock: 24-hour on every platform. */
fun clock(millis: Long, seconds: Boolean = true): String =
    SimpleDateFormat(if (seconds) "HH:mm:ss" else "HH:mm", Locale.US).format(Date(millis))

/** "Nov 19, 14:02", as the desktop app writes it. */
fun dayAndClock(unixSeconds: Long): String {
    val date = Date(unixSeconds * 1000)
    return "${SimpleDateFormat("MMM d", Locale.US).format(date)}, ${clock(date.time, seconds = false)}"
}

/**
 * One logged action: which device did what, how it ended, from where and
 * when, and who else holds the entry. One row of a list, as on every
 * platform: no card of its own (a list is a list), Done as the quiet
 * passed mark.
 */
@Composable
fun ActivityRowView(row: ActivityRow) {
    val kit = Kit.colors
    val time = if (row.`when` > 0u) dayAndClock(row.`when`.toLong()) else row.time
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s4)) {
        Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8)) {
            KitText(row.title, Type.label, Modifier.weight(1f))
            Status(row.lamp ?: LampKind.GOOD, row.word)
        }
        KitText("${row.from}, $time.", Type.small, color = kit.muted)
        if (row.code.isNotEmpty()) KitText(row.code, Type.code)
        if (row.why.isNotEmpty()) {
            Sentence(row.why, Type.small, color = if (row.lamp == LampKind.FAILED) kit.dangerText else kit.warningText)
        }
        if (row.kept.isNotEmpty()) KitText(row.kept, Type.small, color = kit.muted)
        if (row.dispute.isNotEmpty()) Sentence(row.dispute, Type.small, color = kit.dangerText)
    }
}

// MARK: Scanning

/** Whether this device can scan at all: it has a camera. */
fun canScan(context: Context): Boolean =
    context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)

/**
 * The camera, reading QR codes until one is what the field takes. Nothing
 * is recorded or kept: each frame is read on the device and dropped.
 */
@Composable
fun ScanCodeSheet(words: Scan, onCancel: () -> Unit, found: (String) -> Unit) {
    val context = LocalContext.current
    val view = LocalView.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var allowed by remember {
        mutableStateOf(ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED)
    }
    var asked by remember { mutableStateOf(false) }
    var wrong by remember { mutableStateOf(false) }
    var wrongCount by remember { mutableStateOf(0) }
    var camera by remember { mutableStateOf<Camera?>(null) }
    var torchOn by remember { mutableStateOf(false) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        allowed = it
        asked = true
    }
    LaunchedEffect(Unit) {
        if (!allowed) {
            AppPermissions.noteAsked(context, Manifest.permission.CAMERA)
            ask.launch(Manifest.permission.CAMERA)
        }
    }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                allowed = ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    LaunchedEffect(wrongCount) {
        if (wrongCount > 0) {
            delay(3000)
            wrong = false
        }
    }
    val hasFlash = allowed && (camera?.cameraInfo?.hasFlashUnit() == true)
    KitSheet(
        title = words.label,
        leave = "Cancel",
        onLeave = {
            if (torchOn) camera?.cameraControl?.enableTorch(false)
            onCancel()
        },
        action = if (hasFlash) (if (torchOn) "Light Off" else "Light On") else null,
        // The camera fills the sheet; without it the sheet is as tall as what it says.
        scrolls = !allowed,
        onAction = {
            val next = !torchOn
            torchOn = next
            Haptics.selection(view)
            camera?.cameraControl?.enableTorch(next)
        },
    ) {
        Box(if (allowed) Modifier.fillMaxSize() else Modifier.fillMaxWidth()) {
            if (allowed) {
                Scanner(onCamera = { camera = it }) { payload ->
                    // What the field takes: a join code, or an invite.
                    val code = scanReads(words.takes, payload)
                    if (code != null) {
                        if (torchOn) camera?.cameraControl?.enableTorch(false)
                        Haptics.success(view)
                        found(code)
                    } else {
                        Haptics.error(view)
                        wrong = true
                        wrongCount += 1
                    }
                }
                ViewfinderReticle(Modifier.fillMaxSize())
                if (wrong) {
                    Notice(
                        NoticeWords(words.wrongTitle, words.wrongText, lamp = LampKind.WARNING),
                        Modifier
                            .align(Alignment.BottomCenter)
                            .padding(Kit.s16),
                    )
                }
            } else if (asked) {
                // The same words and order as on the iPhone: typing is the
                // way on now, Settings the way back to the camera.
                EmptyState(
                    "The Camera Is Off for Pace Remote",
                    "Allow the camera in the Settings app to scan a code, or type the code instead.",
                    glyph = Icon.QR,
                ) {
                    KitButton("Type the Code Instead", onCancel, kind = ButtonKind.PRIMARY, fill = true)
                    KitButton("Open Settings", {
                        context.startActivity(
                            Intent(
                                Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                Uri.fromParts("package", context.packageName, null),
                            ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                        )
                    }, fill = true)
                }
            }
        }
    }
}

/** Centered corner-bracket reticle over the live camera preview. */
@Composable
private fun ViewfinderReticle(modifier: Modifier = Modifier) {
    Canvas(modifier) {
        val box = 240.dp.toPx().coerceAtMost(minOf(size.width, size.height) * 0.72f)
        val left = (size.width - box) / 2f
        val top = (size.height - box) / 2f
        val right = left + box
        val bottom = top + box
        val radius = 18.dp.toPx()
        val arm = 28.dp.toPx()
        val strokeWidth = 3.5.dp.toPx()

        val scrim = Path().apply {
            fillType = PathFillType.EvenOdd
            addRect(Rect(0f, 0f, size.width, size.height))
            addRoundRect(RoundRect(left, top, right, bottom, CornerRadius(radius, radius)))
        }
        drawPath(scrim, color = Color(Tokens.Scan.Scrim.color).copy(alpha = Tokens.Scan.Scrim.alpha))

        val brackets = Path().apply {
            // Top-left
            moveTo(left, top + arm)
            lineTo(left, top + radius)
            quadraticTo(left, top, left + radius, top)
            lineTo(left + arm, top)
            // Top-right
            moveTo(right - arm, top)
            lineTo(right - radius, top)
            quadraticTo(right, top, right, top + radius)
            lineTo(right, top + arm)
            // Bottom-right
            moveTo(right, bottom - arm)
            lineTo(right, bottom - radius)
            quadraticTo(right, bottom, right - radius, bottom)
            lineTo(right - arm, bottom)
            // Bottom-left
            moveTo(left + arm, bottom)
            lineTo(left + radius, bottom)
            quadraticTo(left, bottom, left, bottom - radius)
            lineTo(left, bottom - arm)
        }
        // A shadow under the corners, as on the iPhone, so they read over
        // a light picture too.
        translate(top = 1.dp.toPx()) {
            drawPath(
                brackets,
                color = Color(Tokens.Scan.ReticleShadow.color).copy(alpha = Tokens.Scan.ReticleShadow.alpha),
                style = Stroke(width = strokeWidth + 2.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
            )
        }
        drawPath(
            brackets,
            color = Color(Tokens.Scan.reticle),
            style = Stroke(width = strokeWidth, cap = StrokeCap.Round, join = StrokeJoin.Round),
        )
    }
}

@Composable
private fun Scanner(onCamera: (Camera?) -> Unit, read: (String) -> Unit) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val executor = remember { Executors.newSingleThreadExecutor() }
    val reader = remember { BarcodeReader(BarcodeReader.Options(formats = setOf(BarcodeReader.Format.QR_CODE), tryRotate = true, tryInvert = true)) }
    var last by remember { mutableStateOf("") }
    DisposableEffect(Unit) {
        onDispose {
            onCamera(null)
            runCatching { ProcessCameraProvider.getInstance(context).get().unbindAll() }
            executor.shutdown()
        }
    }
    AndroidView(
        modifier = Modifier.fillMaxSize(),
        factory = { ctx ->
            val view = PreviewView(ctx)
            val future = ProcessCameraProvider.getInstance(ctx)
            future.addListener({
                val provider = future.get()
                val preview = Preview.Builder().build().also { it.surfaceProvider = view.surfaceProvider }
                val analysis = ImageAnalysis.Builder()
                    .setResolutionSelector(
                        ResolutionSelector.Builder()
                            .setResolutionStrategy(ResolutionStrategy(Size(1280, 720), ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER))
                            .build(),
                    )
                    .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                    .build()
                analysis.setAnalyzer(executor) { image ->
                    val text = image.use { runCatching { reader.read(it) }.getOrDefault(emptyList()) }
                        .firstNotNullOfOrNull { it.text }
                    if (text != null && text != last) {
                        last = text
                        mainHandler.post { read(text) }
                    }
                }
                runCatching {
                    provider.unbindAll()
                    val bound = provider.bindToLifecycle(owner, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis)
                    onCamera(bound)
                }
            }, ContextCompat.getMainExecutor(ctx))
            view
        },
    )
}

@Composable
private fun RadioGroupBlock(walk: Walk, block: Block.RadioGroup) {
    val kit = Kit.colors
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
        for (opt in block.options) {
            val chosen = opt.id == block.selected
            Row(
                Modifier
                    .fillMaxWidth()
                    .defaultMinSize(minHeight = Kit.control)
                    .clickable(enabled = opt.enabled, role = Role.RadioButton) {
                        if (!chosen) walk.press(opt.id)
                    }
                    .semantics { selected = chosen }
                    .padding(vertical = Kit.s4)
                    .graphicsLayer { alpha = if (opt.enabled) 1f else Kit.disabledAlpha },
                horizontalArrangement = Arrangement.spacedBy(Kit.s12),
                // A label alone sits in the middle of its row; with a line
                // under it, the dot stays on the label's line.
                verticalAlignment = if (opt.detail.isEmpty()) Alignment.CenterVertically else Alignment.Top,
            ) {
                Box(
                    Modifier
                        .padding(top = if (opt.detail.isEmpty()) 0.dp else 2.dp)
                        .size(18.dp)
                        .clip(CircleShape)
                        .background(if (chosen) kit.accent else kit.surface)
                        .border(1.5.dp, if (chosen) kit.accent else kit.borderStrong, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    if (chosen) {
                        Box(
                            Modifier
                                .size(7.dp)
                                .clip(CircleShape)
                                .background(kit.onAccent),
                        )
                    }
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                    LabelWithBadge(opt.label, opt.badge, if (opt.enabled) kit.text else kit.muted)
                    if (opt.detail.isNotEmpty()) Sentence(opt.detail, Type.small)
                }
            }
        }
    }
}

@Composable
private fun SegmentedBlock(walk: Walk, block: Block.Segmented) {
    val kit = Kit.colors
    val view = LocalView.current
    val outer = Kit.continuous(Kit.radiusControl)
    val inner = Kit.continuous(Kit.concentric(Kit.radiusControl, Kit.s4))
    Row(
        Modifier
            .fillMaxWidth()
            .clip(outer)
            .background(kit.sunken)
            .border(Kit.border1, kit.border, outer)
            .padding(Kit.s4),
        horizontalArrangement = Arrangement.spacedBy(Kit.s4),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        for (opt in block.options) {
            val chosen = opt.id == block.selected
            Box(
                Modifier
                    .weight(1f)
                    .defaultMinSize(minHeight = Kit.control)
                    .clip(inner)
                    // The chosen one takes the accent's fill, as a switch
                    // that is on does: never mistaken for focus.
                    .background(if (chosen) kit.accent else Color.Transparent)
                    .clickable(enabled = opt.enabled, role = Role.Tab) {
                        if (!chosen) {
                            Haptics.selection(view)
                            walk.press(opt.id)
                        }
                    }
                    .semantics { selected = chosen }
                    .padding(horizontal = Kit.s8, vertical = Kit.s4),
                contentAlignment = Alignment.Center,
            ) {
                // Two lines at a large text size, never cut short: the tabs
                // must stay told apart.
                KitText(
                    opt.label,
                    Type.label,
                    color = when {
                        chosen -> kit.onAccent
                        else -> kit.muted
                    },
                    maxLines = 2,
                    align = TextAlign.Center,
                )
            }
        }
    }
}

@Composable
private fun QrPairBlock(block: Block.QrPair) {
    val kit = Kit.colors
    var showing by remember { mutableStateOf(false) }
    val large = block.large
    if (showing && large != null) LargeCodeSheet(large) { showing = false }
    val stageShape = Kit.continuous(Kit.radiusPanel)
    val codeShape = Kit.continuous(Kit.radiusControl)
    val reach = (Kit.control - Kit.controlInline) / 2
    Column(
        Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(Kit.s12),
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .background(kit.sunken, stageShape)
                .border(Kit.border1, kit.border, stageShape)
                .padding(Kit.s20),
            verticalArrangement = Arrangement.spacedBy(Kit.s16),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (block.payload.isNotEmpty()) {
                Box(Modifier.clickable(enabled = large != null, role = Role.Button, onClickLabel = "View Larger") { showing = true }) {
                    QRPanel(block.payload)
                }
            }
            if (block.code.isNotEmpty()) {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .background(kit.surface, codeShape)
                        .border(Kit.border1, kit.border, codeShape)
                        .padding(
                            start = Kit.s16,
                            end = (Kit.s16 - reach).coerceAtLeast(0.dp),
                            top = (Kit.s12 - reach).coerceAtLeast(0.dp),
                            bottom = (Kit.s12 - reach).coerceAtLeast(0.dp),
                        ),
                    horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    // A tap on the code shows it in large print.
                    Row(
                        Modifier
                            .weight(1f)
                            .defaultMinSize(minHeight = Kit.control)
                            .clickable(enabled = large != null, role = Role.Button, onClickLabel = "View Larger") { showing = true },
                        horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        KitText(block.code, Type.code, Modifier.weight(1f), overflow = TextOverflow.Clip)
                        KitIcon(Icon.FULL_SCREEN, size = Kit.icon, color = kit.muted)
                    }
                    CopyButton(block.code)
                }
            }
            if (block.status.isNotEmpty() || block.clock != null) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Spinner(12.dp)
                    androidx.compose.material3.Text(
                        buildAnnotatedString {
                            append(sentence(block.status))
                            block.clock?.let {
                                withStyle(SpanStyle(fontFamily = Face.mono, fontSize = Type.code.fontSize)) {
                                    append(" $it")
                                }
                            }
                        },
                        style = Type.small,
                        color = kit.muted,
                    )
                }
            }
        }
        if (block.note.isNotEmpty()) {
            Box(Modifier.fillMaxWidth()) { Sentence(block.note, Type.small) }
        }
    }
}

/**
 * One status row on every platform (brand/README.md, "Parity", Status
 * Row): the name at the left, its lamp (or the spinner) and word at the
 * right, what it means under them.
 */
@Composable
fun StatusBlock(block: Block.Status) {
    Column(
        Modifier.semantics(mergeDescendants = true) {},
        verticalArrangement = Arrangement.spacedBy(Kit.s4),
    ) {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(Kit.s12),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (block.name.isNotEmpty()) KitText(block.name, Type.label, Modifier.weight(1f))
            Status(block.lamp, block.word, working = block.working)
        }
        if (block.text.isNotEmpty()) Sentence(block.text, Type.small)
    }
}

/**
 * One permission on every platform (brand/README.md, "Parity", Permission
 * Row): the status row, the program to add and a command each with Copy,
 * then what fixes it.
 */
@Composable
fun PermissionBlock(walk: Walk, block: Block.Permission) {
    val kit = Kit.colors
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
        Row(
            Modifier.fillMaxWidth().semantics(mergeDescendants = true) {},
            horizontalArrangement = Arrangement.spacedBy(Kit.s12),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.weight(1f)) { LabelWithBadge(block.name, block.holder, kit.text) }
            Status(block.lamp, block.word, working = block.working)
        }
        if (block.text.isNotEmpty()) Sentence(block.text, Type.small)
        if (block.path.isNotEmpty()) CodeBlock(block.path)
        if (block.command.isNotEmpty()) CodeBlock(block.command)
        if (block.buttons.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                for (button in block.buttons) FlowButtonView(walk, button, fill = true)
            }
        }
    }
}

@Composable
fun DisclosureBlock(walk: Walk, block: Block.Disclosure) {
    val kit = Kit.colors
    var expanded by rememberSaveable(block.id) { mutableStateOf(false) }
    val shape = Kit.continuous(Kit.radiusControl)
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
        Row(
            Modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = Kit.control)
                .clickable { expanded = !expanded }
                .padding(vertical = Kit.s4),
            horizontalArrangement = Arrangement.spacedBy(Kit.s8),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            KitIcon(
                if (expanded) Icon.CHEVRON_DOWN else Icon.CHEVRON_RIGHT,
                size = Kit.icon,
                color = kit.muted,
            )
            KitText(block.title, Type.label, Modifier.weight(1f))
            if (block.summary.isNotEmpty()) {
                KitText(block.summary, Type.small, color = kit.muted, maxLines = 1)
            }
        }
        if (expanded) {
            Column(
                Modifier
                    .fillMaxWidth()
                    .clip(shape)
                    .background(kit.sunken)
                    .border(Kit.border1, kit.border, shape)
                    .padding(Kit.s12),
                verticalArrangement = Arrangement.spacedBy(Kit.s8),
            ) {
                // Each fact as on every platform: what it is in the label
                // type, its value after it in the muted small type.
                for (line in block.lines) {
                    // A key's fingerprint is compared whole: its label above
                    // it, the value across the full width (brand/README.md,
                    // "Field"), never squeezed beside the label.
                    if (line.code && line.lamp == null && line.value.length > 24) {
                        Column(verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                            KitText(line.label, Type.label)
                            SelectionContainer {
                                KitText(line.value, Type.fingerprint, color = kit.muted)
                            }
                        }
                        continue
                    }
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                        verticalAlignment = Alignment.Top,
                    ) {
                        val lamp = line.lamp
                        if (lamp != null) {
                            Status(lamp, line.label)
                        } else if (line.label.isNotEmpty()) {
                            KitText(line.label, Type.label)
                        }
                        if (line.value.isNotEmpty()) {
                            SelectionContainer(Modifier.weight(1f)) {
                                KitText(line.value, if (line.code) Type.code else Type.small, color = kit.muted)
                            }
                        }
                    }
                }
                block.code?.let { CodeBlock(it) }
                block.button?.let { FlowButtonView(walk, it, fill = true) }
            }
        }
    }
}

/**
 * A code in large print (the Fleet ID, a join code, a recovery code, an
 * invite's QR code), to read across a desk or copy by hand, as the shared
 * core sets it (`LargeCode`): its lines of whole groups in the code face,
 * its QR code where something can scan it, and Copy (with Share for a
 * recovery code) under them.
 */
@Composable
fun LargeCodeSheet(code: LargeCode, onClose: () -> Unit) {
    val context = LocalContext.current
    val kit = Kit.colors
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(Kit.copiedFor.toLong())
            copied = false
        }
    }
    // Done at the bar's right, as every flow's Done; Back and a tap outside
    // close it too.
    KitSheet(title = code.title, leave = null, onLeave = onClose, action = "Done", onAction = onClose, secure = code.secret) {
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s20)) {
            if (code.intro.isNotEmpty()) Sentence(code.intro, Type.body)
            val panelShape = Kit.continuous(Kit.radiusPanel)
            Column(
                Modifier
                    .fillMaxWidth()
                    .background(kit.sunken, panelShape)
                    .border(Kit.border1, kit.border, panelShape)
                    .padding(horizontal = Kit.s16, vertical = Kit.s24)
                    .semantics(mergeDescendants = true) { contentDescription = "${code.title}: ${code.copy}" },
                verticalArrangement = Arrangement.spacedBy(Kit.s8),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                code.qr?.let { QRPanel(it, width = 260.dp) }
                // 16 between the QR code and the code under it.
                if (code.qr != null && code.lines.isNotEmpty()) Spacer(Modifier.height(Kit.s8))
                for (line in code.lines) {
                    BasicText(
                        line,
                        style = Type.joinCode.copy(color = kit.text, textAlign = TextAlign.Center),
                        maxLines = 1,
                        autoSize = TextAutoSize.StepBased(minFontSize = 14.sp, maxFontSize = Type.joinCode.fontSize),
                    )
                }
                // What holds for the code, as its card said.
                if (code.note.isNotEmpty()) KitText(code.note, Type.small, color = kit.muted, align = TextAlign.Center)
            }
            ButtonRow {
                KitButton(
                    if (copied) "Copied" else code.copyLabel,
                    {
                        copyToClipboard(context, code.copy)
                        copied = true
                    },
                    icon = if (copied) Icon.CHECK else Icon.COPY,
                )
            }
        }
    }
}
