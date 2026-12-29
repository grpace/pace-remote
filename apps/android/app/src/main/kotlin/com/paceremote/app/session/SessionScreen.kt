package com.paceremote.app.session

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.changedToUp
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import com.paceremote.app.NoticeWords
import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.pm.PackageManager
import android.graphics.RectF
import android.net.Uri
import android.provider.OpenableColumns
import android.view.DragEvent
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.draganddrop.dragAndDropTarget
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draganddrop.DragAndDropEvent
import androidx.compose.ui.draganddrop.DragAndDropTarget
import androidx.compose.ui.draganddrop.toAndroidDragEvent
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import com.paceremote.app.AppModel
import com.paceremote.app.Arriving
import com.paceremote.app.ButtonKind
import com.paceremote.app.ChangingText
import com.paceremote.app.CopyForAi
import com.paceremote.app.Edge
import com.paceremote.app.Face
import com.paceremote.app.Haptics
import com.paceremote.app.Icon
import com.paceremote.app.icon
import com.paceremote.app.places
import com.paceremote.app.IconButton
import com.paceremote.app.InKit
import com.paceremote.app.Kit
import com.paceremote.app.ToneMark
import com.paceremote.app.KitButton
import com.paceremote.app.KitIcon
import com.paceremote.app.KitMenu
import com.paceremote.app.KitSwitch
import com.paceremote.app.KitText
import com.paceremote.app.Lamp
import com.paceremote.app.LocalFramed
import com.paceremote.app.MenuRow
import com.paceremote.app.Meter
import com.paceremote.app.MotionKind
import com.paceremote.app.Notice
import com.paceremote.app.Posture
import com.paceremote.app.ScreenCorners
import com.paceremote.app.rememberScreenCorners
import com.paceremote.app.Select
import com.paceremote.app.OverPicture
import com.paceremote.app.Sentence
import com.paceremote.app.Settings
import com.paceremote.app.Spinner
import com.paceremote.app.ThisDevice
import com.paceremote.app.Tokens
import com.paceremote.app.Type
import com.paceremote.app.Workspace
import com.paceremote.app.sentence
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.pace_client.EndKind
import uniffi.pace_client.EndedPanel
import uniffi.pace_client.ReconnectingBanner
import uniffi.pace_client.SessionAct
import uniffi.pace_client.PadFold
import uniffi.pace_client.hereNowLabel
import uniffi.pace_client.SessionSwitch
import uniffi.pace_client.switchWords
import uniffi.pace_client.sessionWords
import uniffi.pace_client.hereButtonCount
import uniffi.pace_client.BarTool
import uniffi.pace_client.barRow
import uniffi.pace_client.sessionBar
import uniffi.pace_client.LampKind
import uniffi.pace_client.PillPlace
import uniffi.pace_client.pillPlace
import uniffi.pace_client.OpenKind
import uniffi.pace_client.PanelKind
import uniffi.pace_client.laptopSplit
import uniffi.pace_client.onExternalSays
import java.io.File
import java.util.UUID
import kotlin.math.roundToInt

/** A computer's terminal and files, from its session's bar. */
class ShellActions(
    val name: String,
    /** Why they cannot open, in words; null when they can. */
    val why: String?,
    val terminal: () -> Unit,
    val files: () -> Unit,
)

/**
 * A session: the remote desktop over all the room it is given, the
 * Session Bar folded to a small pill over it, and what went wrong if it
 * did.
 *
 * By posture (docs/architecture.md, "Client Apps and the Mobile
 * Experience"): a flat phone gives it the whole screen; a foldable stood
 * up like a laptop puts the picture above the crease and a keyboard deck
 * and a trackpad below it (`Deck`).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SessionScreen(
    model: SessionModel,
    workspace: Workspace,
    app: AppModel,
    item: ULong,
    /** One of several screens side by side: the picture under the tile's own header, with no Session Bar. */
    tile: Boolean = false,
    /** Under the strip of tabs, which keeps clear of the status bar itself. */
    framed: Boolean = false,
) {
    val context = LocalContext.current
    val density = LocalDensity.current
    val dismiss = { workspace.close(item) }
    LaunchedEffect(model.wantsDismiss) { if (model.wantsDismiss) dismiss() }
    // What the session says through the hand: it dropped, it came back, it ended badly.
    val haptic = LocalView.current
    var wasDropped by remember { mutableStateOf(false) }
    LaunchedEffect(model.phase::class) {
        when (val now = model.phase) {
            is Phase.Reconnecting -> {
                Haptics.warning(haptic)
                wasDropped = true
            }
            is Phase.Connected -> {
                if (wasDropped) Haptics.success(haptic)
                wasDropped = false
            }
            is Phase.Ended -> {
                if (now.kind !is EndKind.Closed) Haptics.error(haptic)
                wasDropped = false
            }
            else -> {}
        }
    }
    // Before a screen takes the panel from someone at the computer.
    model.askingMain?.let { question ->
        com.paceremote.app.Confirm(
            question.title, question.detail, question.confirm,
            onConfirm = { model.answerMain(true) }, onCancel = { model.answerMain(false) },
        )
    }

    // This computer's terminal and files, for one of the fleet's: beside
    // its screen where the window has the room, else in front of it.
    val shell = run {
        val (port, why) = app.shell(model.host)
        val name = model.host.name
        ShellActions(
            name, why,
            terminal = { if (workspace.view.canPanel) workspace.setPanel(PanelKind.TERMINAL) else workspace.showTerminal(name, port) },
            files = { if (workspace.view.canPanel) workspace.setPanel(PanelKind.FILES) else workspace.openFiles(name, port) },
        )
    }

    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) model.sendFiles(copies(context, uris))
    }
    val pickPhotos = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia()) { uris ->
        if (uris.isNotEmpty()) model.sendFiles(copies(context, uris))
    }

    // Files dragged here from another app, on a tablet's split screen or
    // a desktop mode: sent as Send Files sends them.
    var dropping by remember { mutableStateOf(false) }
    val dropTarget = remember(model) {
        object : DragAndDropTarget {
            override fun onEntered(event: DragAndDropEvent) {
                dropping = true
            }

            override fun onExited(event: DragAndDropEvent) {
                dropping = false
            }

            override fun onEnded(event: DragAndDropEvent) {
                dropping = false
            }

            override fun onDrop(event: DragAndDropEvent): Boolean {
                dropping = false
                return receiveDrop(context, app, model, event.toAndroidDragEvent())
            }
        }
    }

    // The picture's room is dark in both themes, with all that is said over
    // it. A keyboard under it, the deck's or the system's with our keys, is
    // no part of it and keeps the app's theme.
    val dark = Kit.colors.dark
    OverPicture {
        BoxWithConstraints(
            Modifier
                .fillMaxSize()
                .dragAndDropTarget(shouldStartDragAndDrop = { true }, target = dropTarget),
        ) {
            // The laptop pose's split, while the device is held that way.
            val fold = Posture.fold
            var top by remember { mutableStateOf(0f) }
            val heightDp = maxHeight.value.toDouble()
            val split = if (!tile && fold?.halfOpen == true) laptopSplit(fold, (top / density.density).toDouble(), heightDp) else null
            val onDeck = split != null
            LaunchedEffect(onDeck) {
                model.onDeck = onDeck
                if (onDeck) model.setKeyboard(false)
            }
            Box(
                Modifier
                    .fillMaxSize()
                    .onGloballyPositioned { top = it.positionInWindow().y },
            ) {
                if (split != null) {
                    // Stood up like a laptop: the picture above the crease,
                    // the keys and a trackpad below it.
                    Column(Modifier.fillMaxSize()) {
                        // With the touch controller up, it takes the deck's
                        // place, the Session Bar's pill with it: the picture has
                        // the top half to itself, as on a handheld console.
                        val pad = model.touchPad
                        Box(
                            Modifier
                                .fillMaxWidth()
                                .height(split.top.dp)
                                .clipToBounds(),
                        ) {
                            Picture(
                                dark, model, workspace, app, tile, framed, shell, onDeck = true, dismiss, { pickFiles.launch(arrayOf("*/*")) },
                                barHere = pad == null,
                            ) {
                                pickPhotos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                            }
                        }
                        Box(
                            Modifier
                                .fillMaxWidth()
                                .height(split.crease.dp)
                                .background(Color.Black),
                        )
                        if (pad != null) {
                            PadDeck(model, pad, workspace, app, shell, Modifier.fillMaxWidth().height(split.bottom.dp), { pickFiles.launch(arrayOf("*/*")) }) {
                                pickPhotos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                            }
                        } else {
                            InKit(dark) { Deck(model, Modifier.fillMaxWidth().height(split.bottom.dp)) }
                        }
                    }
                } else {
                    Picture(dark, model, workspace, app, tile, framed, shell, onDeck = false, dismiss, { pickFiles.launch(arrayOf("*/*")) }) {
                        pickPhotos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                    }
                }
            }
            if (dropping) {
                Box(
                    Modifier
                        .fillMaxSize()
                        .border(3.dp, Kit.colors.accent)
                        .semantics { contentDescription = "Drop to Send to ${model.shownName}" },
                )
            }
            model.dragChip?.let { chip ->
                DragChipView(
                    chip,
                    Modifier
                        .align(Alignment.BottomEnd)
                        .padding(16.dp),
                ) { model.dragChip = null }
            }
        }
    }
}

/**
 * Takes the files of a drop: read under the permission the drag carries,
 * off the main thread, and sent once they are copied. False when it holds
 * no files (dragged text).
 */
private fun receiveDrop(context: Context, app: AppModel, model: SessionModel, drag: DragEvent): Boolean {
    val clip = drag.clipData ?: return false
    val uris = (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
    if (uris.isEmpty()) return false
    val activity = generateSequence(context) { (it as? ContextWrapper)?.baseContext }
        .filterIsInstance<Activity>()
        .firstOrNull()
    val permission = activity?.requestDragAndDropPermissions(drag)
    app.scope.launch {
        val files = withContext(Dispatchers.IO) { copies(context.applicationContext, uris) }
        permission?.release()
        model.sendFiles(files)
    }
    return true
}

/**
 * The computer's picture and what floats over it. `onDeck`: under a
 * laptop's lid the pill stays away, and the deck's session key opens the
 * bar.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Picture(
    /** The app's theme, which the row of keys on the keyboard keeps. */
    keysDark: Boolean,
    model: SessionModel,
    workspace: Workspace,
    app: AppModel,
    tile: Boolean,
    framed: Boolean,
    shell: ShellActions,
    onDeck: Boolean,
    dismiss: () -> Unit,
    pickFiles: () -> Unit,
    /** The Session Bar is drawn here; under a laptop's lid with the touch controller up, it is in the deck's half. */
    barHere: Boolean = true,
    pickPhotos: () -> Unit,
) {
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    val phase = model.phase
    // The banner shows: reconnecting, or nothing heard for a while.
    val reconnecting = model.banner != null
    // The bar is there while there is a picture: connected, and while a
    // dropped session reconnects, the same bar.
    val showsBar = !tile && barHere && when (phase) {
        is Phase.Connected -> (model.noPicture == null)
        is Phase.Reconnecting -> true
        else -> false
    }
    var bannerHeight by remember { mutableStateOf(0) }
    var rowHeight by remember { mutableStateOf(0) }
    val imeVisible = WindowInsets.isImeVisible
    val imeBottom = WindowInsets.ime.getBottom(density)
    val safe = if (framed) WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom + if (LocalFramed.current) WindowInsetsSides.End else WindowInsetsSides.Horizontal) else WindowInsets.safeDrawing

    // The system put the keyboard away by itself (Back): the model follows.
    var seenUp by remember { mutableStateOf(false) }
    LaunchedEffect(model.keyboardUp, imeVisible) {
        if (!model.keyboardUp) {
            seenUp = false
        } else if (imeVisible) {
            seenUp = true
        } else if (seenUp) {
            model.keyboardWentAway()
        }
    }

    val keyRowUp = model.keyboardUp && model.isFront && !onDeck
    // The key row sits on the keyboard, or on the system's bar when a
    // hardware keyboard keeps the on-screen one away.
    val keysBottom = maxOf(imeBottom, safe.getBottom(density))
    val cover = if (keyRowUp) keysBottom + rowHeight else 0
    // What runs along the display's edge turns with its corners. A tab's
    // picture and a laptop's lid do not reach them.
    val display = rememberScreenCorners()
    val corners = if (framed || onDeck || tile) ScreenCorners() else display

    val kit = Kit.colors
    Box(
        Modifier
            .fillMaxSize()
            .background(Kit.pictureGround),
    ) {
        AndroidView(
            modifier = Modifier.fillMaxSize(),
            factory = { ctx -> FrameLayout(ctx) },
            update = { holder ->
                // The view is the session's own, one for its whole life:
                // this only holds it, so it keeps its zoom and pointer
                // when it moves between being shown alone and a tile.
                val view = model.stream()
                if (view.parent !== holder) {
                    (view.parent as? ViewGroup)?.removeView(view)
                    holder.removeAllViews()
                    holder.addView(view, FrameLayout.LayoutParams(-1, -1))
                }
                // The controller drawn over the picture, beside the stream
                // view so that the layout splits fingers between them.
                // Under a laptop's lid the controller has the deck's half.
                val pad = model.touchPad.takeUnless { tile || onDeck }
                (0 until holder.childCount).map(holder::getChildAt)
                    .filterIsInstance<TouchPadView>()
                    .filter { it !== pad }
                    .forEach { it.leave(holder) }
                pad?.fold = if (Posture.fold == null) PadFold.NONE else PadFold.FLAT
                pad?.backdrop = kit.backdrop.toArgb()
                pad?.holdIn(holder)
                // The picture between the controls where it loses nothing there.
                pad?.laidOut = { view.padChanged() }
                view.padRoom = pad?.roomFor
                view.insets = if (tile) {
                    RectF()
                } else if (onDeck) {
                    // A laptop's lid: the picture in a bezel, 8 from the
                    // display's sides and top (the system's bar where that
                    // is taller), resting on the hinge.
                    val bezel = with(density) { Kit.s8.toPx() }
                    RectF(bezel, maxOf(bezel, safe.getTop(density).toFloat()), bezel, 0f)
                } else {
                    // A screen in a tab sits 4 from the window at its sides and foot.
                    val edge = if (framed) with(density) { Kit.s4.toPx() } else 0f
                    RectF(
                        safe.getLeft(density, direction) + edge, safe.getTop(density).toFloat(),
                        safe.getRight(density, direction) + edge,
                        // The key row's own room is `keyboardCover`.
                        if (keyRowUp) 0f else safe.getBottom(density) + edge,
                    )
                }
                // Its top corners turn with the display's where they reach them.
                view.lidCorner = if (onDeck) with(density) { maxOf(display.topLeft, display.topRight).toPx() } else 0f
                // A tile and a laptop's lid have no pill to keep room for.
                if (tile || onDeck) view.pillReserve = 0f
                view.whole = tile
                view.keyboardCover = cover.toFloat()
                view.typing = keyRowUp
                view.mode = model.mode
                if (model.isFront && !model.keyboardUp && !view.hasFocus()) view.requestFocus()
            },
        )
        if (model.statisticsKept && model.heard && model.statistics.brief.isNotEmpty()) {
            KeptStatistics(model.statistics.brief, Modifier.align(Alignment.TopStart).windowInsetsPadding(safe))
        }
        // Touches pass through this to the trackpad under it.
        if (model.projected) OnExternalDisplay(model.shownName)
        // While the controller's layout is edited its own bar stands in.
        val editingPad = model.touchPad?.takeUnless { tile || onDeck }
        editingPad?.let { PadEditBar(it, safe) }
        if (showsBar && editingPad?.edit == null) {
            Box(
                Modifier
                    .fillMaxSize()
                    .padding(bottom = with(density) { cover.toDp() }),
            ) {
                SessionBar(
                    model, workspace, app, shell, pickFiles, pickPhotos,
                    topInset = if (reconnecting) with(density) { bannerHeight.toDp() } + Kit.s8 else 0.dp,
                    onDeck = onDeck, safe = if (onDeck) WindowInsets(0) else safe, corners = corners, cover = cover,
                    foot = if (framed && !onDeck) safe.getBottom(density) else 0,
                )
            }
        }
        model.banner?.let { banner ->
            // The last picture stays readable under a slim banner at the
            // top, clear of the bar, which keeps the switcher.
            Box(
                Modifier
                    .align(Alignment.TopCenter)
                    .padding(horizontal = Kit.s8)
                    .padding(top = Kit.s8 + with(density) { safe.getTop(density).toDp() })
                    .onSizeChanged { bannerHeight = it.height },
            ) {
                val top = Kit.s8 + with(density) { safe.getTop(density).toDp() }
                val side = Kit.s8 + with(density) { maxOf(safe.getLeft(density, direction), safe.getRight(density, direction)).toDp() }
                ReconnectingBannerView(
                    banner, model.bannerNext,
                    corners.shape(Kit.radiusPanel, side, top, side, top + Kit.s56),
                ) { model.act(it, dismiss) }
            }
        }
        when {
            phase is Phase.Connecting -> NotLivePanel(phase.title, phase.message, busy = true) {
                KitButton("Cancel", {
                    model.leave()
                    dismiss()
                })
            }
            phase is Phase.Connected && model.noPicture != null -> model.noPicture?.let { panel ->
                val w = sessionWords(model.shownName)
                NotLivePanel(panel.title, panel.body, forAi = panel.forAi.ifEmpty { null }) {
                    if (shell.why == null && model.guest == null) KitButton(w.openTerminal, shell.terminal)
                    if (panel.tryAgain) {
                        KitButton(w.disconnect, { model.leave() })
                        KitButton("Try Again", { model.tryAgain() }, kind = ButtonKind.PRIMARY)
                    } else {
                        KitButton(w.disconnect, { model.leave() }, kind = ButtonKind.PRIMARY)
                    }
                }
            }
            phase is Phase.Ended -> EndedView(
                phase.panel, model, dismiss,
                shell.terminal.takeIf { phase.panel.terminal && shell.why == null && model.guest == null },
            )
        }
        // A session's notices carry no mark: the bar's lamp already says
        // whether it is live.
        Arriving(
            model.notice,
            Edge.TOP,
            Modifier
                .align(Alignment.TopCenter)
                .padding(horizontal = Kit.s16)
                .padding(
                    top = Kit.s16 + with(density) { (safe.getTop(density) + if (reconnecting) bannerHeight else 0).toDp() },
                ),
        ) { notice ->
            PictureNotice(notice, model)
        }
        if (keyRowUp) {
            Box(
                Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = with(density) { keysBottom.toDp() })
                    .onSizeChanged { rowHeight = it.height },
            ) {
                InKit(keysDark) {
                    KeyRow(
                        model.stream().keyboard, model.hostOS, showPreview = imeVisible, onPaste = { model.pasteTapped() },
                        onHideKeyboard = { model.setKeyboard(false) }, field = model.stream().keyboardView,
                        sessionTab = if (pillPlace(model.keyboardUp) == PillPlace.KEY_ROW) ({ SessionTab(model) }) else null,
                    )
                }
            }
        }
    }
}

/**
 * What this device says while the picture is on a display plugged into it:
 * where it went and what the touch screen does now.
 */
@Composable
private fun OnExternalDisplay(name: String) {
    val says = onExternalSays(name, ThisDevice.word)
    val kit = Kit.colors
    Column(
        Modifier
            .fillMaxSize()
            .background(kit.background)
            .padding(Kit.s24),
        verticalArrangement = Arrangement.spacedBy(Kit.s8, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        KitIcon(Icon.TV, size = 28.dp, color = kit.muted)
        KitText(says.firstOrNull().orEmpty(), Type.heading, align = TextAlign.Center)
        KitText(says.drop(1).joinToString(" "), Type.body, Modifier.widthIn(max = Kit.dialog), color = kit.muted, align = TextAlign.Center)
    }
}

/**
 * The deck's half of a foldable stood up like a laptop, while the touch
 * controller is up: the controller on the picture's ground, and the Session
 * Bar's pill where its controls leave room.
 */
@Composable
private fun PadDeck(
    model: SessionModel,
    pad: TouchPadView,
    workspace: Workspace,
    app: AppModel,
    shell: ShellActions,
    modifier: Modifier,
    pickFiles: () -> Unit,
    pickPhotos: () -> Unit,
) {
    val showsBar = when (model.phase) {
        is Phase.Connected -> (model.noPicture == null)
        is Phase.Reconnecting -> true
        else -> false
    }
    Box(modifier.background(Kit.pictureGround)) {
        val kit = Kit.colors
        AndroidView(
            modifier = Modifier.fillMaxSize(),
            factory = { ctx -> FrameLayout(ctx) },
            update = { holder ->
                pad.fold = PadFold.DECK
                pad.backdrop = kit.backdrop.toArgb()
                pad.holdIn(holder)
            },
        )
        PadEditBar(pad, WindowInsets.navigationBars)
        if (showsBar && pad.edit == null) {
            SessionBar(
                model, workspace, app, shell, pickFiles, pickPhotos,
                topInset = 0.dp, onDeck = false, safe = WindowInsets.navigationBars, corners = ScreenCorners(), cover = 0,
            )
        }
    }
}

/**
 * The Session Bar on a phone (brand/README.md, "Session Bar"): folded to a
 * small pill (its lamp and Meter with the delay, and Keyboard), unfolded
 * by a tap into the computer's name, the switcher, the
 * Terminal Keyboard and one row of buttons.
 *
 * The pill starts at the bottom center, 8 from the screen's edge: a thumb
 * reaches it with either hand. The picture ends above the pill while it is
 * there (`StreamView.pillReserve`). Dragged, it stays where it was put, on
 * this device, and the picture takes the room back.
 */
@Composable
private fun SessionBar(
    model: SessionModel,
    workspace: Workspace,
    app: AppModel,
    shell: ShellActions,
    pickFiles: () -> Unit,
    pickPhotos: () -> Unit,
    topInset: androidx.compose.ui.unit.Dp,
    onDeck: Boolean,
    safe: WindowInsets,
    corners: ScreenCorners,
    /** The key row and the keyboard under the room this moves in, in pixels. */
    cover: Int,
    /** The system's bar at the foot, where it shows (under the strip), in pixels. */
    foot: Int = 0,
) {
    val context = LocalContext.current
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    // Where the pill's center sits along the room it can move in, as
    // fractions; null until it is dragged, which is the bottom center.
    var place by remember { mutableStateOf(Settings.pill(context)) }
    var drag by remember { mutableStateOf(androidx.compose.ui.geometry.Offset.Zero) }
    var pillSize by remember { mutableStateOf(IntSize(0, 0)) }
    var panelSize by remember { mutableStateOf(IntSize(0, 0)) }
    // The pill rests out of sight while the screen has the whole display
    // (a phone, or a tablet in full screen), the session is live, nothing
    // of the bar or the keyboard is up, and no screen reader is reading:
    // a few seconds after a touch, and a touch brings it back.
    val a11y = remember(context) {
        context.getSystemService(android.content.Context.ACCESSIBILITY_SERVICE) as android.view.accessibility.AccessibilityManager
    }
    // Followed as it changes: TalkBack turned on mid-session keeps the pill.
    var reading by remember { mutableStateOf(a11y.isTouchExplorationEnabled) }
    DisposableEffect(a11y) {
        val heard = android.view.accessibility.AccessibilityManager.TouchExplorationStateChangeListener { reading = it }
        a11y.addTouchExplorationStateChangeListener(heard)
        onDispose { a11y.removeTouchExplorationStateChangeListener(heard) }
    }
    // While a guest watches, its owner always sees so: the pill stays.
    val watched = model.guest == null && model.others.any { it.guest }
    val rests = (!workspace.room || workspace.view.fullScreen) && model.live && !model.barUnfolded &&
        !model.keyboardUp && !onDeck && !reading && !watched && !model.stateCued
    var resting by remember { mutableStateOf(false) }
    LaunchedEffect(model.touchedAt, rests) {
        resting = false
        if (rests) {
            delay(4000)
            resting = true
        }
    }
    val reduced = Kit.reducedMotion(context)
    // The pill leaves on the Leave fade as it rests and comes back as an
    // arrival (brand/README.md, "Motion").
    val pillAlpha by androidx.compose.animation.core.animateFloatAsState(
        if (resting) 0f else 1f,
        Kit.motion(if (resting) MotionKind.LEAVE else MotionKind.ENTER, reduced),
        label = "pill",
    )

    // While the touch controller is up, the pill sits where the pad's
    // controls leave room for it (the core says where), and the picture
    // takes the whole height: a game fills the room between the controls.
    val pad = model.touchPad.takeIf { !onDeck && !model.keyboardUp }
    val padSpot = pad?.let {
        it.layouts
        if (pillSize.width > 0) it.pillSpot(pillSize.width, pillSize.height) else null
    }
    val onPad = pad != null
    // At its home, the pill has the bottom to itself: the picture ends
    // above it, so it never covers the last line.
    val atBottom = !onDeck && !onPad && (place?.second ?: 1f) >= 0.98f
    // While the keyboard is up the folded bar is a tab in the key row
    // (`pillPlace`): nothing of it floats over the picture, where it
    // covered the field being typed into on a phone held sideways.
    val tucked = pillPlace(model.keyboardUp) == PillPlace.KEY_ROW
    val reserve = if (atBottom && !tucked && pillSize.height > 0) pillSize.height + with(density) { (Kit.s8 * 2).roundToPx() } else 0
    LaunchedEffect(reserve) { model.streamView?.pillReserve = reserve.toFloat() }

    // Where this sits in the window, which a half-open fold's crease is in.
    var origin by remember { mutableStateOf(androidx.compose.ui.geometry.Offset.Zero) }
    BoxWithConstraints(Modifier.fillMaxSize().onGloballyPositioned { origin = it.positionInWindow() }) {
        val w = constraints.maxWidth.toFloat()
        val h = constraints.maxHeight.toFloat()
        val s8 = with(density) { Kit.s8.toPx() }
        val left = s8 + safe.getLeft(density, direction)
        val right = w - s8 - safe.getRight(density, direction)
        val top = s8 + with(density) { topInset.toPx() } + safe.getTop(density)
        // The pill sits in the gesture bar's band, at the screen's edge,
        // where a screen has the whole display and the bar is away.
        val bottom = h - s8 - foot
        fun range(): RectF {
            val dx = minOf(pillSize.width / 2f, (right - left) / 2)
            val dy = minOf(pillSize.height / 2f, (bottom - top) / 2)
            return RectF(left + dx, top + dy, right - dx, bottom - dy)
        }

        // The pill and the panel keep off a half-open crease, wholly on
        // one side of it (`clear_of_crease`).
        val fold = com.paceremote.app.Posture.fold
        fun offCrease(r: RectF): RectF {
            if (fold?.halfOpen != true) return r
            val d = density.density
            fun place(q: RectF) = uniffi.pace_client.PlaceRect(
                ((q.left + origin.x) / d).toDouble(), ((q.top + origin.y) / d).toDouble(), (q.width() / d).toDouble(), (q.height() / d).toDouble(),
            )
            val c = uniffi.pace_client.clearOfCrease(fold, place(r), place(RectF(left, top, right, bottom)))
            val x = (c.x * d).toFloat() - origin.x
            val y = (c.y * d).toFloat() - origin.y
            return RectF(x, y, x + (c.width * d).toFloat(), y + (c.height * d).toFloat())
        }

        fun pillCenter(): androidx.compose.ui.geometry.Offset {
            padSpot?.let { return it + androidx.compose.ui.geometry.Offset(pillSize.width / 2f, pillSize.height / 2f) }
            val r = range()
            val at = place ?: (0.5f to 1f)
            val x = (r.left + at.first * r.width() + drag.x).coerceIn(r.left, maxOf(r.left, r.right))
            val y = (r.top + at.second * r.height() + drag.y).coerceIn(r.top, maxOf(r.top, r.bottom))
            val half = androidx.compose.ui.geometry.Offset(pillSize.width / 2f, pillSize.height / 2f)
            val clear = offCrease(RectF(x - half.x, y - half.y, x + half.x, y + half.y))
            return androidx.compose.ui.geometry.Offset(clear.centerX(), clear.centerY())
        }
        if (model.barUnfolded) {
            // A tap outside folds it again.
            Box(
                Modifier
                    .fillMaxSize()
                    .pointerInput(Unit) { detectTapGestures { model.barUnfolded = false } },
            )
        }
        // The panel arrives from the pill (down from one in the top half,
        // up from one below) and fades in place as it folds
        // (brand/README.md, "Motion").
        val from = if (pillCenter().y < (top + bottom) / 2) Edge.TOP else Edge.BOTTOM
        AnimatedVisibility(model.barUnfolded, enter = Kit.arrive(from), exit = Kit.leave()) {
            val pill = pillCenter()
            val pw = minOf(panelSize.width.toFloat(), right - left)
            val ph = minOf(panelSize.height.toFloat(), bottom - top)
            // The panel opens from the pill: its top at the pill's top in
            // the top half, its bottom at the pill's bottom in the bottom
            // half, kept on screen.
            val wantX = (pill.x - pw / 2).coerceIn(left, maxOf(left, right - pw))
            val wantTop = if (pill.y < (top + bottom) / 2) pill.y - pillSize.height / 2f else pill.y + pillSize.height / 2f - ph
            val wantY = wantTop.coerceIn(top, maxOf(top, bottom - ph))
            // Narrowed to one side of a crease running down the screen.
            val widest = minOf(with(density) { Kit.dialog.toPx() }, right - left)
            val clearWidth = offCrease(RectF((left + right - widest) / 2, wantY, (left + right + widest) / 2, wantY + maxOf(ph, 1f))).width()
            val clear = offCrease(RectF(wantX, wantY, wantX + minOf(pw, clearWidth), wantY + ph))
            val x = clear.left
            val y = clear.top
            val panelShape = with(density) {
                corners.shape(Kit.radiusBar, x.toDp(), y.toDp(), (w - x - pw).toDp(), (h + cover - y - ph).toDp())
            }
            Box(
                Modifier
                    .offset { IntOffset(x.roundToInt(), y.roundToInt()) }
                    .widthIn(max = with(density) { clearWidth.toDp() })
                    // Never taller than its room: what it holds scrolls.
                    .heightIn(max = with(density) { (bottom - top).toDp() })
                    .onSizeChanged { panelSize = it },
            ) {
                BarPanel(model, workspace, app, shell, pickFiles, pickPhotos, panelShape)
            }
        }
        if (!model.barUnfolded && !onDeck && !tucked) {
            val center = pillCenter()
            val pillShape = with(density) {
                corners.shape(
                    Kit.radiusBar,
                    (center.x - pillSize.width / 2f).toDp(), (center.y - pillSize.height / 2f).toDp(),
                    (w - center.x - pillSize.width / 2f).toDp(), (h + cover - center.y - pillSize.height / 2f).toDp(),
                )
            }
            // At its home the pill has a band of its own under the picture,
            // so a tap there still unfolds it while it rests; dragged over
            // the picture (or over a touch controller's picture), a resting
            // pill lets touches through to it.
            val through = resting && !atBottom
            // At rest a handle stays where the pill was, so a person knows
            // where a touch brings it back.
            if (pillAlpha < 1f && !onPad) {
                val half = with(density) { androidx.compose.ui.geometry.Offset(18.dp.toPx(), 2.dp.toPx()) }
                Box(
                    Modifier
                        .offset { IntOffset((center.x - half.x).roundToInt(), (center.y - half.y).roundToInt()) }
                        .size(36.dp, 4.dp)
                        // The resting pill is out of sight, so out of the
                        // accessibility tree too: its handle stands for it
                        // there, and opens the bar.
                        .semantics {
                            contentDescription = "Session Bar: ${model.shownName}"
                            role = androidx.compose.ui.semantics.Role.Button
                            onClick(label = "Open") {
                                model.barUnfolded = true
                                true
                            }
                        }
                        .graphicsLayer { alpha = (1f - pillAlpha) * 0.6f }
                        .background(Kit.colors.muted, CircleShape),
                )
            }
            Box(
                Modifier
                    .offset { IntOffset((center.x - pillSize.width / 2f).roundToInt(), (center.y - pillSize.height / 2f).roundToInt()) }
                    .onSizeChanged { pillSize = it }
                    .graphicsLayer { alpha = pillAlpha }
                    // Over the touch controller it keeps the place the pad leaves it.
                    .then(if (through || onPad) Modifier else Modifier.pointerInput(Unit) {
                        detectDragGestures(
                            onDrag = { change, amount ->
                                change.consume()
                                drag += amount
                            },
                            onDragEnd = {
                                val at = pillCenter()
                                val r = range()
                                val x = if (r.width() > 0) (at.x - r.left) / r.width() else 0.5f
                                val y = if (r.height() > 0) (at.y - r.top) / r.height() else 1f
                                place = x to y
                                drag = androidx.compose.ui.geometry.Offset.Zero
                                Settings.setPill(context, x, y)
                            },
                            onDragCancel = { drag = androidx.compose.ui.geometry.Offset.Zero },
                        )
                    }),
            ) {
                Pill(model, workspace, pillShape)
            }
        }
    }
}

/**
 * What a person does to the touch controller's layout beside dragging: put
 * it back as it comes, size the control picked, and be done. It keeps out
 * of the way of a control being moved, and comes back where the controls
 * leave it room (the core says where), else at the edge away from the
 * control picked.
 */
@Composable
private fun PadEditBar(pad: TouchPadView, safe: WindowInsets) {
    val edit = pad.edit ?: return
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    // About its size until it is measured.
    var size by remember { mutableStateOf(with(density) { IntSize(320.dp.roundToPx(), 96.dp.roundToPx()) }) }
    val shown = remember { MutableTransitionState(false) }
    shown.targetState = !edit.moving
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val w = constraints.maxWidth
        val h = constraints.maxHeight
        val s8 = with(density) { Kit.s8.roundToPx() }
        pad.layouts
        val spot = pad.pillSpot(size.width, size.height)
        val picked = edit.controls.firstOrNull { it.id == edit.selected }
        val pickedLow = picked?.let { (it.y + it.height / 2) * density.density >= h / 2 } ?: true
        val x = spot?.x?.toInt()
            ?: (safe.getLeft(density, direction) + (w - safe.getLeft(density, direction) - safe.getRight(density, direction) - size.width) / 2)
        val y = spot?.y?.toInt()
            ?: if (pickedLow) safe.getTop(density) + s8 else h - safe.getBottom(density) - s8 - size.height
        val shape = Kit.continuous(Kit.radiusBar)
        AnimatedVisibility(
            visibleState = shown,
            modifier = Modifier.offset { IntOffset(maxOf(x, 0), y) },
            enter = Kit.arrive(if (y < h / 2) Edge.TOP else Edge.BOTTOM),
            exit = Kit.leave(),
        ) {
            Column(
                Modifier
                    .onSizeChanged { size = it }
                    .barPanel(shape)
                    .padding(Kit.s4)
                    .semantics { contentDescription = "Edit Layout" },
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(Kit.s4),
            ) {
                KitText(
                    if (edit.selected == null) "Drag a control to move it" else "Drag to move it. Pinch to size it.",
                    Type.small, Modifier.padding(top = Kit.s4), color = Kit.colors.muted, maxLines = 1,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(Kit.s4), verticalAlignment = Alignment.CenterVertically) {
                    KitButton("Reset Layout", { pad.resetLayout() }, kind = ButtonKind.QUIET, enabled = edit.changed)
                    IconButton(Icon.MINUS, "Smaller", { pad.editSize(false) }, enabled = edit.canShrink)
                    IconButton(Icon.PLUS, "Larger", { pad.editSize(true) }, enabled = edit.canGrow)
                    KitButton("Done", { pad.endEdit() }, kind = ButtonKind.PRIMARY)
                }
            }
        }
    }
}

/**
 * The Session Bar's buttons in the room beside Disconnect (brand/README.md,
 * "Session Bar"): whole where they fit; else a window of whole buttons
 * between two chevron lanes, spaced to fill it, which comes to rest on a
 * whole button, so no button is ever cut at an edge (`bar_row`). A chevron
 * shows where the row goes on and moves it a window's worth less one.
 * TalkBack reaches every button in order anyway, so the chevrons are left
 * out of what it reads.
 */
@Composable
private fun BarButtons(tools: List<BarTool>, modifier: Modifier, button: @Composable (BarTool) -> Unit) {
    val density = LocalDensity.current
    val width = barButtonWidth()
    BoxWithConstraints(modifier) {
        val row = barRow(maxWidth.value.toDouble(), width.value.toDouble(), Kit.s2.value.toDouble(), Kit.s24.value.toDouble(), tools.size.toUInt())
        if (!row.scrolls) {
            Row(horizontalArrangement = Arrangement.spacedBy(Kit.s2), verticalAlignment = Alignment.CenterVertically) {
                for (tool in tools) key(tool) { button(tool) }
            }
            return@BoxWithConstraints
        }
        val state = rememberScrollState()
        val scope = androidx.compose.runtime.rememberCoroutineScope()
        val gap = row.gap.toFloat().dp
        val step = with(density) { (width + gap).toPx() }
        val shown = row.shown.toInt()
        // At rest on a whole button, after a fling as after a chevron.
        LaunchedEffect(state, step) {
            androidx.compose.runtime.snapshotFlow { state.isScrollInProgress }.collect { moving ->
                val to = ((state.value / step).roundToInt() * step).roundToInt().coerceAtMost(state.maxValue)
                if (!moving && to != state.value) state.animateScrollTo(to)
            }
        }
        @Composable
        fun chevron(back: Boolean) {
            val more = if (back) state.canScrollBackward else state.canScrollForward
            Box(
                Modifier
                    .size(width = Kit.s24, height = Kit.control)
                    .alpha(if (more) 1f else 0f)
                    .clickable(enabled = more) {
                        val at = (state.value / step).roundToInt()
                        val page = row.page.toInt()
                        val to = if (back) maxOf(0, at - page) else minOf(tools.size - shown, at + page)
                        scope.launch { state.animateScrollTo((to * step).roundToInt().coerceAtMost(state.maxValue)) }
                    }
                    .clearAndSetSemantics {},
                contentAlignment = Alignment.Center,
            ) {
                KitIcon(if (back) Icon.CHEVRON_LEFT else Icon.CHEVRON_RIGHT, size = Kit.icon, color = Kit.colors.muted)
            }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            chevron(back = true)
            Row(
                Modifier
                    .width(row.width.toFloat().dp)
                    .horizontalScroll(state),
                horizontalArrangement = Arrangement.spacedBy(gap),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                for (tool in tools) key(tool) { button(tool) }
            }
            chevron(back = false)
        }
    }
}

/**
 * A choice taller than the open panel's room, scrolling under the bar's row
 * (brand/README.md, "Divider and Scrollbar"), with the sign of more.
 */
@Composable
private fun ChoiceScroll(modifier: Modifier, content: @Composable () -> Unit) {
    val state = rememberScrollState()
    Box(modifier.scrollSign(state)) {
        Column(Modifier.verticalScroll(state)) { content() }
    }
}

/**
 * The sign that what `state` scrolls goes on, over the room it scrolls in
 * (brand/README.md, "Divider and Scrollbar"): each edge with more past it
 * has the hairline and the 24 fade from the bar's fill, at the bottom until
 * its end and at the top once it is scrolled, and the scroll bar stays
 * shown at its side, as the iPhone's flashes as it opens: a cut can fall
 * cleanly between two rows, where a fade alone says nothing.
 */
@Composable
private fun Modifier.scrollSign(state: androidx.compose.foundation.ScrollState): Modifier {
    val ground = Kit.colors.bar
    val line = Kit.colors.border
    val thumb = Kit.colors.borderStrong
    return drawWithContent {
        drawContent()
        if (state.maxValue <= 0) return@drawWithContent
        val wide = Kit.s4.toPx()
        val whole = size.height + state.maxValue
        val tall = maxOf(Kit.s24.toPx(), size.height * size.height / whole)
        val y = (size.height - tall) * state.value / state.maxValue
        drawRoundRect(
            thumb,
            topLeft = androidx.compose.ui.geometry.Offset(size.width - wide - Kit.s2.toPx(), y),
            size = androidx.compose.ui.geometry.Size(wide, tall),
            cornerRadius = androidx.compose.ui.geometry.CornerRadius(wide / 2),
        )
        val fade = Kit.s24.toPx()
        val hair = Kit.border1.toPx()
        if (state.canScrollBackward) {
            drawRect(
                androidx.compose.ui.graphics.Brush.verticalGradient(listOf(ground, ground.copy(alpha = 0f)), 0f, fade),
                size = androidx.compose.ui.geometry.Size(size.width, fade),
            )
            drawRect(line, size = androidx.compose.ui.geometry.Size(size.width, hair))
        }
        if (state.canScrollForward) {
            drawRect(
                androidx.compose.ui.graphics.Brush.verticalGradient(listOf(ground.copy(alpha = 0f), ground), size.height - fade, size.height),
                topLeft = androidx.compose.ui.geometry.Offset(0f, size.height - fade),
                size = androidx.compose.ui.geometry.Size(size.width, fade),
            )
            drawRect(
                line,
                topLeft = androidx.compose.ui.geometry.Offset(0f, size.height - hair),
                size = androidx.compose.ui.geometry.Size(size.width, hair),
            )
        }
    }
}

/** The bar's panel look: the surface, opaque, with the strong border. */
@Composable
private fun Modifier.barPanel(shape: Shape): Modifier {
    val kit = Kit.colors
    return this
        .then(if (kit.dark) Modifier else Modifier.shadow(8.dp, shape))
        .background(kit.bar, shape)
        .border(Kit.border1, kit.borderStrong, shape)
}

@Composable
private fun BarDivider() {
    Box(
        Modifier
            .padding(horizontal = Tokens.Bar.dividerGap.dp)
            .width(Kit.border1)
            .height(Tokens.Bar.divider.dp)
            .background(Kit.colors.border),
    )
}

/**
 * The folded bar: the lamp, Meter and delay (a tap unfolds it), then
 * Keyboard, the button reached for most. While reconnecting or hearing
 * nothing, the amber lamp alone: the Meter and delay would be stale, and
 * the banner says what is happening, with Disconnect.
 */
@Composable
private fun Pill(model: SessionModel, workspace: Workspace, shape: Shape) {
    val live = model.heard
    val label = when (model.phase) {
        is Phase.Connected -> model.quiet?.let { "Session Bar: ${model.shownName}, ${it.chip}" }
            ?: ("Session Bar: ${model.shownName}, ${model.quality?.word ?: "connecting"}${model.delay?.let { ", $it" } ?: ""}" +
                (model.pictureState?.let { ", ${it.label}" } ?: ""))
        is Phase.Connecting -> "Session Bar: ${model.shownName}, connecting"
        is Phase.Reconnecting -> "Session Bar: ${model.shownName}, ${model.banner?.chip ?: ""}"
        is Phase.Ended -> "Session Bar: ${model.shownName}, ended"
    }
    val inner = Kit.continuous(Kit.radiusBarButton)
    Row(
        Modifier
            .barPanel(shape)
            .padding(Tokens.Bar.padding.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier
                .defaultMinSize(minWidth = Kit.control, minHeight = Kit.control)
                .clip(inner)
                .clickable { model.barUnfolded = true }
                .padding(horizontal = Tokens.Bar.delayInset.dp)
                .semantics { contentDescription = label },
            horizontalArrangement = Arrangement.spacedBy(Kit.s8),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Lamp(if (live) LampKind.LIVE else LampKind.WARNING)
            if (live) {
                model.quality?.let { Meter(it) }
                // Held at its widest, so the pill does not move as the delay gains a digit.
                model.delay?.let { ChangingText(it, "000 ms", Type.code) }
                // The picture turned down, or not kept up with: marked
                // here, its words in the open bar.
                model.pictureState?.let { PictureStateMark(it, model.stateCued) }
            }
            // A guest watching, folded too: its owner always sees it.
            if (model.guest == null && model.others.any { it.guest }) {
                KitIcon(Icon.EYE, Modifier.semantics { contentDescription = uniffi.pace_client.guestChip(model.others) })
            }
        }
        if (workspace.view.items.size > 1 && (!workspace.room || workspace.view.fullScreen)) {
            // More than one thing is open, with no strip of tabs to show
            // them (a phone, or a tablet in full screen): the switcher,
            // with how many, one tap away.
            BarDivider()
            Row(
                Modifier
                    .defaultMinSize(minWidth = Kit.control, minHeight = Kit.control)
                    .clip(inner)
                    .clickable { workspace.switching = true }
                    .padding(horizontal = Kit.s8)
                    .semantics { contentDescription = "${workspace.words.open}: ${workspace.view.items.size}" },
                horizontalArrangement = Arrangement.spacedBy(Kit.s4),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                KitIcon(Icon.TABS)
                KitText("${workspace.view.items.size}", Type.code)
            }
        }
        // A guest that may only watch has nothing to type with.
        if (model.types) {
            BarDivider()
            val w = sessionWords(model.shownName)
            IconButton(
                Icon.KEYBOARD, if (model.keyboardUp) w.hideKeyboard else w.showKeyboard,
                { model.setKeyboard(!model.keyboardUp) }, on = model.keyboardUp, corner = Kit.radiusBarButton,
            )
        }
    }
}

/** A mouse or trackpad is attached to this device. */
private fun mouseAttached(): Boolean = android.view.InputDevice.getDeviceIds().any { id ->
    val device = android.view.InputDevice.getDevice(id) ?: return@any false
    !device.isVirtual && device.sources and android.view.InputDevice.SOURCE_MOUSE == android.view.InputDevice.SOURCE_MOUSE
}

/** The Terminal Keyboard's name, what it does now, and what Paste presses with it on or off. */
private fun terminalWords(model: SessionModel) =
    switchWords(SessionSwitch.TerminalKeyboard(model.terminalKeyboard, model.pasteKeys))

/** "Guest Watching" beside the computer's name, for its owner, while guests are. */
@Composable
fun GuestChip(model: SessionModel, modifier: Modifier = Modifier) {
    if (model.guest != null) return
    val words = uniffi.pace_client.guestChip(model.others)
    if (words.isEmpty()) return
    val kit = Kit.colors
    KitText(
        words, Type.status,
        modifier
            .border(Kit.border1, kit.border, Kit.continuous(Kit.radiusKey))
            .padding(horizontal = Kit.s8, vertical = Kit.s2),
        maxLines = 1,
    )
}

/** A bar button's width: it grows with the text size, up to half again. */
@Composable
private fun barButtonWidth() = (Kit.control + Kit.s20) * LocalDensity.current.fontScale.coerceIn(1f, 1.5f)

/** One of the bar's buttons with its name under it, so none is a puzzle. */
@Composable
private fun Labeled(label: String, content: @Composable () -> Unit) {
    // One width for every button of the row, which grows with the text
    // size (up to half again): a longer name shrinks a little to it rather
    // than run into its neighbor or lose its end.
    Column(
        Modifier.width(barButtonWidth()),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        content()
        BasicText(
            label,
            // A little air at each side, so two names never touch.
            Modifier.padding(horizontal = Kit.s2),
            style = Type.small.copy(color = Kit.colors.muted, textAlign = TextAlign.Center),
            maxLines = 1,
            autoSize = TextAutoSize.StepBased(minFontSize = 7.sp, maxFontSize = Type.small.fontSize),
        )
    }
}

/** "Added Screen" beside the computer's name, for as long as the picture is one. */
@Composable
fun AddedChip(model: SessionModel) {
    val status = model.monitors?.menu?.status.orEmpty()
    if (status.isEmpty()) return
    val kit = Kit.colors
    KitText(
        status, Type.status,
        Modifier
            .background(kit.accentSoft, Kit.continuous(Kit.radiusKey))
            .padding(horizontal = Kit.s8, vertical = Kit.s2),
        color = kit.accentText, maxLines = 1,
    )
}

/** One of the bar's icon buttons: its corner turns with the bar's. */
@Composable
private fun BarIcon(
    icon: Icon,
    name: String,
    onClick: () -> Unit,
    on: Boolean = false,
    ring: Boolean = false,
    modifier: Modifier = Modifier,
) = IconButton(icon, name, onClick, modifier, on = on, ring = ring, corner = Kit.radiusBarButton)

/** The unfolded bar. */
@Composable
private fun BarPanel(
    model: SessionModel,
    workspace: Workspace,
    app: AppModel,
    shell: ShellActions,
    pickFiles: () -> Unit,
    pickPhotos: () -> Unit,
    shape: Shape,
) {
    val context = LocalContext.current
    val kit = Kit.colors
    val live = model.heard
    val w = remember(model.shownName) { sessionWords(model.shownName) }
    // The button whose choice the panel shows under its row (Monitors or
    // Picture), in place of the computer's name and the switches; null for
    // the panel as it opens, which is how it opens every time.
    var opened by remember { mutableStateOf<BarTool?>(null) }
    var controllerWhy by remember { mutableStateOf<String?>(null) }
    // Opens a button's choice in the panel, or closes it if it is open.
    val open = { tool: BarTool ->
        controllerWhy = null
        opened = if (opened == tool) null else tool
    }
    // The Typing rows of the open bar are shown.
    var typingOpen by remember { mutableStateOf(false) }
    val fold = { model.barUnfolded = false }
    val whole = rememberScrollState()
    Column(
        Modifier
            .barPanel(shape)
            // What scrolls in it never shows past its round corners.
            .clip(shape)
            .pointerInput(Unit) { detectTapGestures { } }
            // Taller than the room (the largest text sizes): it scrolls,
            // never past the screen, and says so. A choice open in it
            // scrolls under the row instead, which stays in view.
            .then(if (opened == null) Modifier.scrollSign(whole).verticalScroll(whole) else Modifier)
            .padding(Tokens.Bar.padding.dp),
        verticalArrangement = Arrangement.spacedBy(Kit.s8),
    ) {
        // While a choice is open the bar keeps its row of buttons, the one
        // that opened it lit, and the choice has the rest.
        if (opened == null) {
        // At the largest text sizes the computer's name has its line to
        // itself, and how the picture is doing (the bars say it) the next.
        val largest = LocalDensity.current.fontScale > 1.3f
        val status = @Composable {
            val quality = model.quality
            if (live && quality != null) {
                Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.CenterVertically) {
                    Meter(quality)
                    if (!largest) KitText(quality.word, Type.status)
                    model.delay?.let { ChangingText(it, "000 ms", Type.code, color = kit.muted) }
                }
            } else {
                model.banner?.let { KitText(it.chip, Type.status) }
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.CenterVertically) {
            Switcher(model, workspace, app, live, fold, Modifier.weight(1f))
            if (!largest) status()
            BarIcon(Icon.CHEVRON_DOWN, w.fold, fold)
        }
        if (largest) Box(Modifier.padding(horizontal = Kit.s8)) { status() }
        if (!ThisDevice.tablet) GuestChip(model, Modifier.padding(horizontal = Kit.s8))
        model.pictureState?.takeIf { live }?.let {
            // What the pill's mark means, always in view here: the
            // picture's state is never a notice over the picture.
            PictureStateWords(it, Modifier.padding(horizontal = Kit.s8))
        }
        if (live && model.metered) {
            // Whatever the Statistics button says: a soft picture always
            // has its reason in view.
            KitText(
                w.metered, Type.small,
                Modifier.padding(horizontal = Kit.s8), color = kit.muted,
            )
        }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
        // The core's buttons, in its order for how the device is held
        // (`sessionBar`): in the hand Keyboard and Trackpad lead; stood up
        // like a laptop the deck is both, so Monitors, Mute, Picture and
        // Guests lead.
        val tools = sessionBar(
            model.barShape.copy(
                canFullScreen = workspace.view.canFullScreen,
                mouse = mouseAttached(),
                shell = true,
                display = ExternalDisplay.connected,
            ),
        )
        BarButtons(tools, Modifier.weight(1f)) { tool -> when (tool) {
            BarTool.FULL_SCREEN -> {
                // The screen alone on the whole display, or back to the tabs.
                Labeled(workspace.words.fullScreen) {
                BarIcon(
                    if (workspace.view.fullScreen) Icon.EXIT_FULL_SCREEN else Icon.FULL_SCREEN,
                    workspace.view.fullScreenLabel,
                    {
                        fold()
                        workspace.setFullScreen(!workspace.view.fullScreen)
                    },
                    on = workspace.view.fullScreen,
                )
                }
            }
            BarTool.KEYBOARD -> Labeled(w.keyboard) {
            BarIcon(
                Icon.KEYBOARD, if (model.keyboardUp) w.hideKeyboard else w.showKeyboard,
                {
                    model.setKeyboard(!model.keyboardUp)
                    fold()
                },
                on = model.keyboardUp,
                ring = model.padFocused(SessionModel.BarItem.KEYBOARD),
            )
            }
            BarTool.TRACKPAD -> Labeled(w.trackpad) {
            BarIcon(
                Icon.TRACKPAD, w.trackpad, { model.toggleTrackpad() }, on = model.mode == Settings.TouchMode.TRACKPAD,
                ring = model.padFocused(SessionModel.BarItem.TRACKPAD),
            )
            }
            BarTool.TOUCH_CONTROLLER -> {
                // Disabled, with why and how to turn it on, where the
                // computer takes no controllers.
                val off = model.touchControllerOff()
                Labeled(w.controller) {
                    BarIcon(
                        Icon.CONTROLLER, w.touchController,
                        {
                            if (off != null) {
                                controllerWhy = if (controllerWhy == null) off else null
                            } else {
                                controllerWhy = null
                                model.setTouchPad(model.touchPad == null)
                                fold()
                            }
                        },
                        on = model.touchPad != null,
                        modifier = Modifier.alpha(if (off != null) Kit.disabledAlpha else 1f),
                    )
                }
            }
            BarTool.MOUSE -> Labeled(w.mouse) {
                BarIcon(
                    Icon.MOUSE, w.lockMouse,
                    {
                        model.lockMouse(!model.mouseLocked)
                        fold()
                    },
                    on = model.mouseLocked,
                )
            }
            BarTool.SEND -> {
            var sending by remember { mutableStateOf(false) }
            Labeled(w.send) { Box {
                BarIcon(Icon.SHARE, w.sendTo, { sending = true })
                if (sending) {
                    KitMenu(true, { sending = false }, listOf(
                        MenuRow(w.sendFiles, Icon.FOLDER) { pickFiles() },
                        MenuRow(w.sendPhotos, Icon.FILE) { pickPhotos() },
                    ))
                }
            } }
            }
            BarTool.TERMINAL -> {
            // The computer's shell and files, without its screen.
            var shelling by remember { mutableStateOf(false) }
            Labeled(w.terminal) { Box {
                BarIcon(Icon.TERMINAL, w.terminalAndFiles, { shelling = true })
                if (shelling) {
                    KitMenu(true, { shelling = false }, listOf(
                        MenuRow(w.openTerminal, Icon.TERMINAL, enabled = shell.why == null, why = shell.why ?: "") {
                            fold()
                            shell.terminal()
                        },
                        MenuRow(w.browseFiles, Icon.FOLDER, enabled = shell.why == null, why = shell.why ?: "") {
                            fold()
                            shell.files()
                        },
                    ))
                }
            } }
            }
            BarTool.SOUND -> Labeled(if (model.muted) w.unmute else w.mute) {
            BarIcon(
                if (model.soundOff != null || model.muted) Icon.SOUND_OFF else Icon.SOUND,
                if (model.muted) w.unmute else w.mute,
                { model.toggleMute() }, on = model.muted,
                ring = model.padFocused(SessionModel.BarItem.MUTE),
            )
            }
            BarTool.MONITORS -> {
            val list = model.monitors
            if (list != null) {
                Labeled(w.monitors) {
                    BarIcon(
                        // Stays on while the picture is an added screen.
                        Icon.MONITORS, w.monitors, { open(BarTool.MONITORS) },
                        on = opened == BarTool.MONITORS || list.fittedShown,
                        ring = model.padFocused(SessionModel.BarItem.MONITORS),
                    )
                }
            }
            }
            BarTool.DISPLAY -> Labeled(w.display) {
                // A display plugged into this device: the picture there,
                // or back here.
                BarIcon(
                    Icon.TV, if (model.projected) workspace.words.externalOff else workspace.words.externalOn,
                    { ExternalDisplay.toggle(context) }, on = model.projected,
                )
            }
            BarTool.SEAT -> {
                // What a guest may do here, as the computer's owner has
                // it now.
                var seated by remember { mutableStateOf(false) }
                val seat = model.seat
                Labeled(w.guest) { Box {
                    BarIcon(Icon.QR, seat?.label ?: w.guest, { seated = true }, on = seated)
                    if (seated && seat != null) {
                        KitMenu(
                            true, { seated = false },
                            listOf(MenuRow(seat.label, note = true), MenuRow(seat.detail, note = true)),
                        )
                    }
                } }
            }
            BarTool.HERE -> {
                // Here Now: the other devices that have this computer open,
                // and a way to end their sessions. A guest is named as
                // one, and looked after under Guests.
                val asGuest = model.guest != null
                var here by remember { mutableStateOf(false) }
                Labeled(if (asGuest) w.hereNow else w.guests) { Box {
                    Row(
                        Modifier
                            .defaultMinSize(minWidth = Kit.control, minHeight = Kit.control)
                            .clip(Kit.continuous(Kit.radiusBarButton))
                            .clickable { here = true }
                            .padding(horizontal = Kit.s8)
                            .semantics {
                                contentDescription =
                                    if (model.others.isEmpty()) w.guests else hereNowLabel(model.others)
                            },
                        horizontalArrangement = Arrangement.spacedBy(Kit.s4),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        KitIcon(Icon.LAPTOP)
                        // Guests only, for the owner: its own devices are
                        // under Here Now.
                        val count = hereButtonCount(model.others, asGuest)
                        if (count > 0u) KitText("+$count", Type.code)
                    }
                    if (here) {
                        val rows = mutableListOf<MenuRow>()
                        if (model.others.isNotEmpty()) {
                            rows += MenuRow(w.hereNow, note = true)
                            rows += model.others.map { MenuRow(uniffi.pace_client.hereName(it, model.guest != null), note = true) }
                        }
                        if (!asGuest) {
                            rows += MenuRow(w.inviteGuest, Icon.QR, divided = model.others.isNotEmpty()) {
                                here = false
                                fold()
                                model.inviteGuests()
                            }
                            if (model.others.any { !it.guest }) {
                                rows += MenuRow(w.disconnectOthers, Icon.LEAVE, danger = true) {
                                    model.disconnectOthers()
                                }
                            }
                        }
                        KitMenu(true, { here = false }, rows)
                    }
                } }
            }
            BarTool.PICTURE -> {
                // What the computer's picture favors, remembered for it: its
                // presets open in the panel, each with its whole sentence.
                Labeled(w.picture) {
                    BarIcon(Icon.SETTINGS, w.picture, { open(BarTool.PICTURE) }, on = opened == BarTool.PICTURE)
                }
            }
            BarTool.CONTROLLERS -> {
                var listing by remember { mutableStateOf(false) }
                Labeled(w.controllers) { Box {
                    Row(
                        Modifier
                            .defaultMinSize(minWidth = Kit.control, minHeight = Kit.control)
                            .clip(Kit.continuous(Kit.radiusBarButton))
                            .clickable { listing = true }
                            .padding(horizontal = Kit.s8)
                            .semantics { contentDescription = "${w.controllers}: ${model.controllers.count}" },
                        horizontalArrangement = Arrangement.spacedBy(Kit.s4),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        KitIcon(Icon.CONTROLLER)
                        KitText("${model.controllers.count}", Type.code)
                    }
                    if (listing) {
                        KitMenu(
                            true, { listing = false },
                            listOf(MenuRow(w.controllers, note = true)) +
                                model.controllers.names.toSortedMap().map { (slot, name) -> MenuRow("${slot + 1}: $name", note = true) },
                        )
                    }
                } }
            }
            BarTool.STATISTICS -> Labeled(w.statistics) {
            BarIcon(
                Icon.STATISTICS, w.statistics, { open(BarTool.STATISTICS) }, on = opened == BarTool.STATISTICS,
                ring = model.padFocused(SessionModel.BarItem.STATISTICS),
            )
            }
            } }
        // Set apart at the bar's end, and always in view.
        BarDivider()
        Labeled(w.disconnect) {
        BarIcon(
            Icon.LEAVE, w.disconnectHost,
            {
                fold()
                model.leave()
            },
            ring = model.padFocused(SessionModel.BarItem.LEAVE),
        )
        }
        }
        // Why the touch controller can't play here, and how to let it.
        controllerWhy?.let {
            KitText(it, Type.small, Modifier.padding(horizontal = Kit.s8), color = kit.muted)
        }
        // The choice a button opened, under the row: whole where the panel
        // has room, else scrolling in what room there is, with a sign of
        // more at each edge that has it. Never a popover, which on a phone
        // held sideways ran off the screen and covered the bar.
        val list = model.monitors
        if (opened == BarTool.MONITORS && list != null) {
            ChoiceScroll(Modifier.weight(1f, fill = false)) {
                MonitorsMenu(
                    list, model.shownName,
                    choose = {
                        model.showMonitor(it)
                        fold()
                    },
                    add = {
                        model.addScreen(it)
                        fold()
                    },
                    privacy = {
                        model.setPrivacy(it)
                        fold()
                    },
                    oneScreen = { on, sized ->
                        model.setOneScreen(on, sized)
                        fold()
                    },
                )
            }
        }
        if (opened == BarTool.PICTURE) {
            val shown = model.presetShown
            val now = remember(shown) { model.picturePreset }
            ChoiceScroll(Modifier.weight(1f, fill = false)) {
                PictureMenu(
                    w, remember(shown) { model.picturePresets() }, now, editLayout = model.touchPad != null, guest = model.guest != null,
                    choose = {
                        model.choosePreset(it)
                        fold()
                    },
                    edit = {
                        opened = null
                        model.editPadLayout()
                    },
                )
            }
        }
        if (opened == BarTool.STATISTICS) {
            ChoiceScroll(Modifier.weight(1f, fill = false)) {
                StatisticsPanel(w, model.statistics, model.statisticsKept, model::keepStatistics) { model.forAi() }
            }
        }
        // How this session types and shares, after what is reached for
        // most: the buttons lead.
        if (opened == null) {
        // A guest types only while its seat has the keyboard, and never
        // shares a clipboard: the rows that would say otherwise are not drawn.
        val visiting = model.guest != null
        // How typing goes, folded under one row: what most people never
        // change stays out of the way until asked for.
        if (model.types) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .clip(Kit.continuous(Kit.radiusBarButton))
                    .clickable { typingOpen = !typingOpen }
                    .padding(horizontal = Kit.s8)
                    .defaultMinSize(minHeight = Kit.control)
                    .semantics { stateDescription = if (typingOpen) "Shown" else "Hidden" },
                horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                    val typing = switchWords(SessionSwitch.Typing(model.terminalKeyboard))
                    KitText(typing.label, Type.label)
                    KitText(typing.hint, Type.small, color = kit.muted)
                }
                KitIcon(if (typingOpen) Icon.CHEVRON_UP else Icon.CHEVRON_DOWN, size = Kit.icon, color = kit.muted)
            }
        }
        if (model.types && typingOpen) {
            val keyboard = terminalWords(model)
            BarSwitch(keyboard.label, keyboard.hint, model.terminalKeyboard) { model.useTerminalKeyboard(it) }
        }
        // What Paste presses on this computer, remembered for it. A Mac
        // takes Cmd+V, so there is nothing to choose.
        if (model.hostOS != "macos" && !visiting && typingOpen) {
            Row(
                Modifier
                    .padding(horizontal = Kit.s8)
                    .defaultMinSize(minHeight = Kit.control),
                horizontalArrangement = Arrangement.spacedBy(Kit.s16),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                    val paste = switchWords(
                        SessionSwitch.PasteKeys(model.shownName, model.pasteKeys, model.pasteKey == Settings.PasteKey.AUTOMATIC),
                    )
                    KitText(paste.label, Type.label)
                    KitText(paste.hint, Type.small, color = kit.muted)
                }
                Select(Settings.PasteKey.entries, model.pasteKey, { it.shown }, { model.choosePasteKey(it) }, label = "Paste Presses")
            }
        }
        // For this session alone, so a password about to be copied there
        // need not wait for the session to end; Settings keep the default.
        if (!visiting) {
            val clipboard = switchWords(SessionSwitch.Clipboard(model.shownName, model.clipboardShared, model.sharing?.first))
            BarSwitch(clipboard.label, clipboard.hint, model.clipboardShared) { model.shareClipboardHere(it) }
            val askMicrophone = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
                if (allowed) {
                    model.setMicrophone(true)
                } else {
                    // The core's words; the fix is this app's page of Settings.
                    model.refused(uniffi.pace_client.Grant.MICROPHONE)
                }
            }
            // Only a Linux computer or a Mac plays a microphone into its
            // programs: elsewhere the row isn't offered at all.
            if (uniffi.pace_client.takesMicrophone(model.hostOS)) {
                val microphone = switchWords(SessionSwitch.Microphone(model.shownName, ThisDevice.word))
                BarSwitch(microphone.label, microphone.hint, model.microphoneOn) { on ->
                    val allowed = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
                        PackageManager.PERMISSION_GRANTED
                    if (!on || allowed) {
                        model.setMicrophone(on)
                    } else {
                        com.paceremote.app.AppPermissions.noteAsked(context, Manifest.permission.RECORD_AUDIO)
                        askMicrophone.launch(Manifest.permission.RECORD_AUDIO)
                    }
                }
            }
        }
        }
    }
}

@Composable
private fun BarSwitch(label: String, detail: String, on: Boolean, change: (Boolean) -> Unit) {
    Row(
        Modifier
            .padding(horizontal = Kit.s8)
            .defaultMinSize(minHeight = Kit.control),
        horizontalArrangement = Arrangement.spacedBy(Kit.s16),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
            KitText(label, Type.label)
            Sentence(detail, Type.small)
        }
        KitSwitch(on, change, label)
    }
}

/**
 * The computer's name with its lamp; a tap lists what else is open, to go
 * to, and the fleet's other computers, to open beside this one, which
 * stays connected.
 */
@Composable
private fun Switcher(
    model: SessionModel, workspace: Workspace, app: AppModel, live: Boolean, fold: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var open by remember { mutableStateOf(false) }
    val kit = Kit.colors
    Box(modifier) {
        Row(
            Modifier
                .defaultMinSize(minHeight = Kit.control)
                .clip(Kit.continuous(Kit.radiusBarButton))
                .clickable { open = true }
                .padding(horizontal = Kit.s8)
                .semantics {
                    contentDescription = "${model.shownName}, ${if (live) "connected" else "reconnecting"}. Switch to another computer"
                },
            horizontalArrangement = Arrangement.spacedBy(Kit.s8),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Lamp(if (live) LampKind.LIVE else LampKind.WARNING)
            // A long name gives way, so the meter and Fold stay in view.
            KitText(model.shownName, Type.heading, Modifier.weight(1f, fill = false), maxLines = 1)
            AddedChip(model)
            // On a phone the chip takes a line of its own, under this.
            if (ThisDevice.tablet) GuestChip(model)
            KitIcon(Icon.CHEVRON_DOWN, size = Kit.icon, color = kit.muted)
        }
        if (open) {
            val rows = mutableListOf<MenuRow>()
            if (workspace.view.items.size > 1) {
                rows += MenuRow(workspace.words.open, note = true)
                for (item in workspace.view.items) {
                    rows += MenuRow(item.title, icon = item.kind.icon, checked = if (item.front) true else null, hint = item.what) {
                        fold()
                        workspace.show(item.id)
                    }
                }
            }
            val openNow = workspace.view.items.filter { it.kind == OpenKind.SCREEN }.map { it.computer }.toSet()
            val others = workspace.computers.sections.flatMap { it.rows }.filter { it.name !in openNow }
            if (others.isNotEmpty()) {
                rows += MenuRow(workspace.words.openAnother, note = true, divided = rows.isNotEmpty())
                for (row in others) {
                    // Its name, its kind and its status, as its card says.
                    rows += MenuRow(row.label, icon = row.kind.icon, hint = row.status) {
                        fold()
                        workspace.act(row.press, row.name)
                    }
                }
            }
            rows += MenuRow(places.home, icon = Icon.HOME, divided = true) {
                fold()
                workspace.goHome()
            }
            KitMenu(true, { open = false }, rows)
        }
    }
}

/** What an open thing is drawn as, in the strip and the switcher. */
val OpenKind.icon: Icon
    get() = when (this) {
        OpenKind.SCREEN -> Icon.DESKTOP
        OpenKind.TERMINAL -> Icon.TERMINAL
        OpenKind.FILES -> Icon.FOLDER
    }

/**
 * A session that dropped and is trying again, or waking its computer: a
 * slim banner at the top, over the last picture, which stays as it was. The
 * core's words (what happened and since when, up to three lines, the width
 * of the banner) and its buttons, Reconnect Now last: while an attempt runs
 * it says the core's "Connecting…" with the one spinner and takes no press.
 * Leave is in the Session Bar, as the kit has it on a phone.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ReconnectingBannerView(banner: ReconnectingBanner, next: Long, shape: Shape, act: (SessionAct) -> Unit) {
    val kit = Kit.colors
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(250)
            now = System.currentTimeMillis()
        }
    }
    val attempting = now >= next
    Column(
        Modifier
            .widthIn(max = Kit.dialog)
            .fillMaxWidth()
            .then(if (kit.dark) Modifier else Modifier.shadow(8.dp, shape))
            .background(kit.surface, shape)
            .border(Kit.border1, kit.borderStrong, shape)
            .padding(horizontal = Kit.s12, vertical = Kit.s8),
        verticalArrangement = Arrangement.spacedBy(Kit.s4),
    ) {
        // The heading, then its buttons beside it while they fit, under
        // it on a narrow phone or at large text.
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(Kit.s12),
            verticalArrangement = Arrangement.spacedBy(Kit.s8),
            itemVerticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                Modifier.weight(1f, fill = false),
                horizontalArrangement = Arrangement.spacedBy(Kit.s12),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                // One spinner: while an attempt runs it is on the button, and
                // the lamp stands here; the amber is the mark's, the banner the
                // surface (brand/README.md, "Notice and Banner").
                ToneMark(if (attempting) LampKind.WARNING else null)
                KitText(banner.title, Type.label, maxLines = 2)
            }
            // Disconnect first, so leaving is always here however little
            // room the Session Bar has (a small screen with its keyboard up).
            FlowRow(horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                for (b in banner.buttons) {
                    val busy = attempting && b.act == SessionAct.RECONNECT_NOW
                    KitButton(
                        if (busy) banner.attempting else b.label, { act(b.act) },
                        kind = if (b.act == SessionAct.CLOSE) ButtonKind.QUIET else ButtonKind.SECONDARY,
                        busy = busy, enabled = !busy,
                    )
                }
            }
        }
        Text(sentence(banner.body), style = Type.small, color = kit.muted, maxLines = 3)
    }
}

/**
 * When the session has ended or has no picture: a centered panel over the
 * dimmed picture says what happened, in one sentence, with its buttons.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun NotLivePanel(
    title: String,
    text: String,
    busy: Boolean = false,
    /** What Copy for AI copies, where something went wrong. */
    forAi: String? = null,
    buttons: @Composable () -> Unit,
) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusSheet)
    Box(
        Modifier
            .fillMaxSize()
            .background(kit.backdrop)
            .pointerInput(Unit) { detectTapGestures { } },
        contentAlignment = Alignment.Center,
    ) {
        Column(
            Modifier
                .padding(Kit.s16)
                .widthIn(max = Kit.dialog)
                .verticalScroll(rememberScrollState())
                .then(if (kit.dark) Modifier else Modifier.shadow(8.dp, shape))
                .background(kit.surface, shape)
                .border(Kit.border1, kit.borderStrong, shape)
                .padding(Kit.s24),
            verticalArrangement = Arrangement.spacedBy(Kit.s16),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.CenterVertically) {
                    if (busy) Spinner(12.dp)
                    KitText(title, Type.heading)
                }
                SelectionContainer { Sentence(text, Type.body) }
                // Its icon lines up with the words above it.
                if (forAi != null) CopyForAi(Modifier.offset(x = -Kit.s8)) { forAi }
            }
            // One height and equal widths; stacked on a narrow phone where
            // a label would not fit its share.
            com.paceremote.app.ButtonRow(content = buttons)
        }
    }
}

/** Why the session ended, and what can help, in the core's words and buttons (`EndedPanel`), the main one last. */
@Composable
private fun EndedView(panel: EndedPanel, model: SessionModel, dismiss: () -> Unit, terminal: (() -> Unit)?) {
    NotLivePanel(panel.title, panel.body, forAi = panel.forAi) {
        if (terminal != null) KitButton(sessionWords("").openTerminal, terminal)
        for (b in panel.buttons) {
            KitButton(b.label, { model.act(b.act, dismiss) }, kind = if (b.primary) ButtonKind.PRIMARY else ButtonKind.SECONDARY)
        }
    }
}

/**
 * Copies of picked files in this app's cache: the picker's addresses are
 * only lent, and the core reads the files after it returns.
 */
fun copies(context: Context, uris: List<Uri>): List<File> {
    val dir = File(context.cacheDir, "send/${UUID.randomUUID()}").apply { mkdirs() }
    return uris.mapIndexedNotNull { i, uri ->
        runCatching {
            val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
                if (it.moveToFirst()) it.getString(0) else null
            } ?: "file-${i + 1}"
            val copy = File(dir, File(name).name.ifEmpty { "file-${i + 1}" })
            context.contentResolver.openInputStream(uri)!!.use { input -> copy.outputStream().use { input.copyTo(it) } }
            copy
        }.getOrNull()
    }
}

/** Forgets the copies the last run sent: nothing is using them now. */
fun sweepCopies(context: Context) {
    runCatching { File(context.cacheDir, "send").deleteRecursively() }
}


/**
 * The picture's state on the pill, beside the delay (brand/README.md,
 * "Picture State"): the gauge in amber, and its label beside it for a
 * moment as it begins. It never covers the picture.
 */
@Composable
fun PictureStateMark(state: uniffi.pace_client.PictureState, cue: Boolean) {
    Row(
        Modifier.semantics(mergeDescendants = true) { contentDescription = state.label },
        horizontalArrangement = Arrangement.spacedBy(Kit.s4),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        KitIcon(Icon.GAUGE, size = Kit.icon, color = Kit.colors.warning)
        AnimatedVisibility(cue) {
            KitText(state.label, Type.status, maxLines = 1)
        }
    }
}

/**
 * What the picture's state means, in the open Session Bar: the gauge, its
 * title, and what comes next with its numbers.
 */
@Composable
fun PictureStateWords(state: uniffi.pace_client.PictureState, modifier: Modifier = Modifier) {
    val kit = Kit.colors
    Row(
        modifier.fillMaxWidth().semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(Kit.s8),
    ) {
        KitIcon(Icon.GAUGE, Modifier.padding(top = Kit.s2), size = Kit.icon, color = kit.warning)
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
            KitText(state.title, Type.small)
            KitText(state.detail, Type.small, color = kit.muted)
        }
    }
}

/**
 * The folded Session Bar while the keyboard is up (`pillPlace`): a tab at
 * the key row's start, a key cap's size, with the lamp and the picture
 * state's mark. A tap puts the keyboard away and unfolds the bar, which
 * then has the screen's room.
 */
@Composable
private fun SessionTab(model: SessionModel) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusKey)
    val state = model.pictureState
    val word = if (model.heard) model.quality?.word.orEmpty() else model.quiet?.chip.orEmpty()
    val label = listOf("Session Bar: ${model.shownName}", word, state?.label.orEmpty()).filter { it.isNotEmpty() }.joinToString(", ")
    Row(
        Modifier
            .fillMaxHeight()
            .defaultMinSize(minWidth = Kit.control)
            .clip(shape)
            .background(kit.surface, shape)
            .border(Kit.border1, kit.borderStrong, shape)
            .clickable(role = androidx.compose.ui.semantics.Role.Button) {
                model.setKeyboard(false)
                model.barUnfolded = true
            }
            .padding(horizontal = Kit.s12)
            .semantics(mergeDescendants = true) { contentDescription = label },
        horizontalArrangement = Arrangement.spacedBy(Kit.s4, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Lamp(if (model.heard) LampKind.LIVE else LampKind.WARNING)
        if (state != null) KitIcon(Icon.GAUGE, size = Kit.icon, color = kit.warning)
    }
}

/**
 * A notice over the picture (brand/README.md, "Notice and Banner"): it hugs
 * its words with its close mark at the end; a tap on it, or a swipe up
 * toward the edge it came from, puts it away, and a finger on it holds it.
 * A session's notices carry no mark: the bar's lamp already says whether
 * it is live.
 */
@Composable
private fun PictureNotice(notice: NoticeWords, model: SessionModel) {
    var drag by remember(notice.id) { mutableFloatStateOf(0f) }
    var dragging by remember(notice.id) { mutableStateOf(false) }
    // Toward its edge it follows the finger; the other way it gives a
    // little; let go, it comes back in the kit's move.
    val shown by animateFloatAsState(
        if (!dragging) 0f else if (drag < 0f) drag else drag / 4f,
        if (dragging) snap() else tween(Kit.motionMove),
        label = "notice",
    )
    val swipe = with(LocalDensity.current) { Kit.noticeSwipe.toPx() }
    val slop = LocalViewConfiguration.current.touchSlop
    Notice(
        notice,
        Modifier
            .graphicsLayer { translationY = shown }
            .semantics {
                customActions = listOf(CustomAccessibilityAction("Dismiss") { model.dismissNotice(); true })
            }
            .pointerInput(notice.id) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    model.holdNotice(true)
                    dragging = true
                    var moved = Offset.Zero
                    var lifted = false
                    var taken = false
                    while (true) {
                        val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                        moved += change.positionChange()
                        drag = moved.y
                        if (change.changedToUp()) {
                            lifted = true
                            // Its button or its close mark took the tap.
                            taken = change.isConsumed
                            break
                        }
                    }
                    dragging = false
                    val tapped = moved.getDistance() < slop
                    if (lifted && !taken && (tapped || moved.y <= -swipe)) {
                        model.dismissNotice()
                    } else if (!taken) {
                        model.holdNotice(false)
                    }
                }
            },
        perform = if (notice.action != null) ({ model.performNoticeAction() }) else null,
        dismiss = { model.dismissNotice() },
        overPicture = true,
    )
}
