package com.paceremote.app

import android.app.Activity
import android.app.ActivityOptions
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.hardware.display.DisplayManager
import android.graphics.Rect
import android.net.Uri
import android.os.Bundle
import android.util.DisplayMetrics
import android.util.Log
import android.view.Display
import android.view.KeyEvent
import android.view.KeyboardShortcutGroup
import android.view.Menu
import android.view.MotionEvent
import android.view.Window
import android.view.WindowManager
import androidx.activity.compose.setContent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.unit.Density
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import kotlinx.coroutines.delay
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.fragment.app.FragmentActivity
import androidx.window.layout.WindowMetricsCalculator
import com.paceremote.app.session.ExternalDisplay
import com.paceremote.app.session.ScreenAwake
import com.paceremote.app.session.sweepCopies
import com.paceremote.app.terminal.TerminalStore
import uniffi.pace_client.quickLink
import java.lang.ref.WeakReference

/**
 * One of the app's windows: the desktop app's pages as a phone has them
 * (Fleet and Settings; This Computer is the desktop's alone, since a phone
 * or tablet opens computers and is never opened), and over them what this
 * window has open (`Workspace`).
 *
 * The device, the fleet and the flows are the app's (`AppModel`), one for
 * every window. What is open is each window's own. The window last touched
 * has the keys, the clipboard, sound and controllers.
 */
abstract class PaceWindow : FragmentActivity() {
    protected val app get() = application as PaceApp
    protected lateinit var model: AppModel
    protected lateinit var workspace: Workspace

    /** What this window has open. */
    protected abstract fun makeWorkspace(): Workspace

    private val keepAwake: (Boolean) -> Unit = { on ->
        if (on) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        // What a debug build was launched with, before the device is opened.
        Launch.read(this, intent)
        model = app.model
        workspace = makeWorkspace()
        model.vault?.activity = WeakReference(this)
        ExternalDisplay.load(this)
        ExternalDisplay.onChanged = { model.refreshWindows() }
        Posture.attach(this)
        if (BuildConfig.DEBUG && intent?.getBooleanExtra("PaceFoldPose", false) == true) {
            val metrics = resources.displayMetrics
            Posture.standIn(
                metrics.widthPixels / metrics.density.toDouble(), metrics.heightPixels / metrics.density.toDouble(),
                intent.getIntExtra("PaceFoldCrease", 0).toDouble(),
            )
        }
        ScreenAwake.addWindow(this, keepAwake)
        takeKeysFirst()
        setContent {
            PaceTheme {
                val dark = Kit.colors.dark
                LaunchedEffect(dark) {
                    WindowCompat.getInsetsController(window, window.decorView).run {
                        isAppearanceLightStatusBars = !dark
                        isAppearanceLightNavigationBars = !dark
                    }
                }
                Root(model, workspace) { immersive(it) }
            }
        }
    }

    /** A screen alone has the whole display; a swipe from an edge brings the system's bars back for a moment. */
    private fun immersive(on: Boolean) {
        WindowCompat.getInsetsController(window, window.decorView).run {
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            if (on) hide(WindowInsetsCompat.Type.systemBars()) else show(WindowInsetsCompat.Type.systemBars())
        }
    }

    /**
     * Controllers, and a keyboard or mouse, reach the session in front
     * whatever has the focus among the buttons floating over its picture:
     * the window gives each key to the session before this activity sees
     * it. Through the window's callback, not an override of
     * `dispatchKeyEvent`, which androidx keeps to itself. Everything else
     * goes to the activity as before; the two methods Java gives a default
     * are passed on by name, so neither falls to the interface's empty one.
     */
    private fun takeKeysFirst() {
        val activity = window.callback
        window.callback = object : Window.Callback by activity {
            override fun dispatchKeyEvent(event: KeyEvent): Boolean = workspace.key(event) || activity.dispatchKeyEvent(event)

            override fun onPointerCaptureChanged(hasCapture: Boolean) = activity.onPointerCaptureChanged(hasCapture)

            override fun onProvideKeyboardShortcuts(data: MutableList<KeyboardShortcutGroup>?, menu: Menu?, deviceId: Int) =
                activity.onProvideKeyboardShortcuts(data, menu, deviceId)
        }
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean =
        workspace.generic(event) || super.dispatchGenericMotionEvent(event)

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        workspace.focusChanged(hasFocus)
        if (hasFocus) {
            model.windowTouched(workspace)
            // The fleet's key asks for the person over this window.
            model.vault?.activity = WeakReference(this)
            AppPermissions.activity = WeakReference(this)
            Posture.front(this)
        }
    }

    override fun onStart() {
        super.onStart()
        app.windowsOnScreen++
        ScreenAwake.foreground = true
        ExternalDisplay.attach(this)
        // Back in the foreground: the pictures come again at once.
        for (session in workspace.screens.values) session.away(false)
        TerminalStore.cameBack()
        model.reload()
        model.cameToFront()
    }

    override fun onResume() {
        super.onResume()
        // Back from Settings or a permission prompt: measured again.
        model.measurePermissions()
    }

    override fun onStop() {
        super.onStop()
        app.windowsOnScreen--
        ScreenAwake.foreground = app.windowsOnScreen > 0
        ExternalDisplay.detach(this)
        // Nothing stays held on a computer while its window is away.
        for (session in workspace.screens.values) {
            session.streamView?.releaseAll()
            session.lockMouse(false)
            session.controllers.setActive(false)
            session.away(true)
        }
        // The next use of the fleet's key asks again. A flow waiting on
        // something (a join code, an offer of the fleet's key) goes on: each
        // ends by its own clock.
        if (app.windowsOnScreen == 0) {
            model.wentToBackground()
            TerminalStore.wentAway()
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        ScreenAwake.removeWindow(keepAwake)
    }
}

/** The app's main window. */
class MainActivity : PaceWindow() {
    override fun makeWorkspace() = app.workspace

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null && workspace.view.items.isEmpty()) {
            // Copies the last run looked at, shared or sent: nothing is
            // using them now.
            sweepCopies(this)
            com.paceremote.app.files.FilesModel.sweepCopies(this)
        }
        opened(intent)
        if (BuildConfig.DEBUG && Launch.open.isNotEmpty()) {
            // `--es PaceOpen studio,server` opens those computers' screens
            // at launch, as Connect All would.
            val hosts = Launch.open.mapNotNull { name -> model.hosts.firstOrNull { it.name == name } }
            if (hosts.size > 1) workspace.openAll(hosts) else hosts.firstOrNull()?.let { workspace.open(it) }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        opened(intent)
    }

    /** A widget, shortcut, or system camera link asking to pair, join as guest, or open a computer. */
    private fun opened(intent: Intent?) {
        // A guest knocking, answered from its notification.
        if (intent?.action == GuestService.ANSWER) {
            val key = intent.getStringExtra(GuestService.KEY) ?: return
            model.windowTouched(workspace)
            model.answerNotice(key, intent.getStringExtra(GuestService.PRESS).orEmpty())
            return
        }
        val url = intent?.takeIf { it.action == Intent.ACTION_VIEW }?.dataString ?: return
        // An admin device's join QR scanned from the system Camera app:
        // open the Join a Fleet confirmation sheet pre-filled.
        val pair = uniffi.pace_client.pairLinkIn(url)
        if (pair != null) {
            model.windowTouched(workspace)
            workspace.showOver(false)
            model.pairCode = pair
            return
        }
        // An invite to be someone's guest: Join as a Guest, with it.
        val invite = uniffi.pace_client.guestLinkIn(url)
        if (invite != null) {
            model.windowTouched(workspace)
            workspace.showOver(false)
            model.guestLink = invite
            return
        }
        val link = quickLink(url)
        Log.i("pace", "quick open: $url")
        if (link != null) {
            // This window takes it, and its pages, over whatever is open.
            model.windowTouched(workspace)
            workspace.showOver(false)
            model.quickLink = link
            return
        }
        // A link of ours that none of the above could read (cut short in a
        // message, say): say so, rather than open as if nothing came.
        if (url.startsWith("paceremote:", ignoreCase = true)) {
            model.windowTouched(workspace)
            workspace.showOver(false)
            model.problem = if (url.startsWith("paceremote://guest", ignoreCase = true)) {
                "That invite link is damaged or cut short. Ask for the invite again, or scan its code."
            } else {
                "Pace Remote couldn't read that link. It may be cut short: open it again from where it came."
            }
        }
    }
}

/**
 * A computer in a window of its own (Open in New Window), on a tablet,
 * a foldable or ChromeOS: beside the app's main window or anywhere else
 * the system puts windows. It holds what it opened, and closes when that
 * has closed.
 */
class ComputerActivity : PaceWindow() {
    override fun makeWorkspace() = Workspace(applicationContext, model)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        workspace.onEmptied = { finishAndRemoveTask() }
        // Brought back by the system after the app was gone: nobody asked
        // for this computer just now, so it is not connected to again.
        if (savedInstanceState != null) {
            finishAndRemoveTask()
            return
        }
        openAsked(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        openAsked(intent)
    }

    private fun openAsked(intent: Intent?) {
        val name = intent?.data?.lastPathSegment
        val host = model.hosts.firstOrNull { it.name == name }
        if (host == null) {
            Log.w("pace", "window: no computer named $name")
            finishAndRemoveTask()
            return
        }
        Log.i("pace", "window: opened for ${host.name}")
        model.windowTouched(workspace)
        workspace.open(host)
    }

    override fun onDestroy() {
        workspace.onEmptied = null
        // Whatever this window had open ends with it.
        workspace.closeAll()
        model.forget(workspace)
        super.onDestroy()
    }

    companion object {
        /** Whether this device puts an app's windows side by side: a tablet, a foldable, ChromeOS, or a desktop mode. */
        fun available(context: Context): Boolean =
            displaySmallestDp(context) >= 600 ||
                context.packageManager.hasSystemFeature(PackageManager.FEATURE_FREEFORM_WINDOW_MANAGEMENT) ||
                context.packageManager.hasSystemFeature("org.chromium.arc")

        /** The device's own screen, by its shorter side: a small window on a tablet is still on a tablet. */
        private fun displaySmallestDp(context: Context): Float {
            val displays = context.getSystemService(Context.DISPLAY_SERVICE) as DisplayManager
            val display = displays.getDisplay(Display.DEFAULT_DISPLAY) ?: return 0f
            val metrics = DisplayMetrics()
            @Suppress("DEPRECATION")
            display.getRealMetrics(metrics)
            return minOf(metrics.widthPixels, metrics.heightPixels) / metrics.density
        }

        /**
         * Opens `computer` in a window of its own, one a computer: asked
         * again, the system brings its window forward. Beside this window
         * where the system can.
         */
        fun open(from: Context, computer: String) {
            val address = Uri.Builder().scheme("paceremote-window").authority("computer").appendPath(computer).build()
            val intent = Intent(from, ComputerActivity::class.java)
                .setData(address)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_DOCUMENT)
            val floating = (from as? Activity)?.let { floatingBounds(it) }
            if (floating != null) {
                // Among floating windows: another, a step down and across.
                val step = (32 * from.resources.displayMetrics.density).toInt()
                floating.offset(step, step)
                from.startActivity(intent, ActivityOptions.makeBasic().setLaunchBounds(floating).toBundle())
            } else {
                from.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_LAUNCH_ADJACENT))
            }
        }

        /**
         * This window's place when it floats (freeform, ChromeOS): smaller
         * than the screen both ways, where a split-screen pane fills one.
         * "Beside" would pull a floating window's new one into a split.
         */
        private fun floatingBounds(activity: Activity): Rect? {
            if (!activity.isInMultiWindowMode) return null
            val metrics = WindowMetricsCalculator.getOrCreate()
            val window = metrics.computeCurrentWindowMetrics(activity).bounds
            val screen = metrics.computeMaximumWindowMetrics(activity).bounds
            return Rect(window).takeIf { window.width() < screen.width() && window.height() < screen.height() }
        }
    }
}

@Composable
private fun Root(model: AppModel, workspace: Workspace, immersive: (Boolean) -> Unit) {
    val kit = Kit.colors
    var page by rememberSaveable { mutableStateOf(0) }
    // Why Add can't be used on this device, after its greyed tab was tapped.
    var addWhy by remember { mutableStateOf<String?>(null) }
    // The Fleet page is what opens these (a widget, a shortcut, an invite,
    // what a flow finished with), so it comes forward for them.
    val waiting = model.quickLink != null || model.guestLink != null ||
        model.pairCode != null || model.opening != null || model.guestOpening != null
    val inFront = model.frontWindow == null || model.frontWindow === workspace
    LaunchedEffect(waiting, inFront) { if (waiting && inFront) page = 0 }
    // Keep the foreground Admin Unlock countdown live on both Fleet and Settings tabs.
    LaunchedEffect(model.adminUnlocked) {
        while (model.adminUnlocked) {
            delay(30_000)
            model.refreshAdminUnlock()
        }
    }
    Box(
        Modifier
            .fillMaxSize()
            .background(kit.background),
    ) {
        // What was open when the app last closed comes back behind the pages.
        LaunchedEffect(model.device != null) { workspace.restoreOpen() }
        if (workspace.shown) {
            WorkspaceView(workspace, model, immersive)
        } else {
            LaunchedEffect(Unit) {
                immersive(false)
                model.reload()
            }
            // Each piece keeps clear of the system's bars itself, so its own
            // surface runs under them. When the floating capsule dock is shown,
            // it overlays the bottom of the screen so content scrolls behind it.
            val showDock = model.setup == null && model.removal == null && !Launch.gallery
            // Back from Settings goes to Fleet first, as Android's own tabs do.
            BackHandler(page != 0) { page = 0 }
            Box(Modifier.fillMaxSize()) {
                // Menus on the page keep above the dock (its top, measured
                // where it is drawn below).
                var dockTop by remember { mutableStateOf(Int.MAX_VALUE) }
                CompositionLocalProvider(LocalMenuFloor provides if (showDock) dockTop else Int.MAX_VALUE) {
                    if (Launch.gallery) {
                        GalleryScreen(model)
                    } else if (page == 0) {
                        FleetScreen(model, workspace, dockClearance = showDock)
                    } else {
                        SettingsScreen(model, workspace, dockClearance = showDock)
                    }
                }
                // Floating capsule navigation dock at the bottom, with uniform
                // 4dp inner padding and concentric continuous capsule pills for
                // the active tab. Hidden during first-run setup and fleet removal.
                if (showDock) {
                    // Under the dock, down to the screen's edge, the page's
                    // ground: nothing scrolls between the dock and the
                    // gesture bar, and what scrolls fades out above it.
                    val ground = kit.background
                    Box(
                        Modifier
                            .align(Alignment.BottomCenter)
                            .fillMaxWidth()
                            .background(Brush.verticalGradient(0f to ground.copy(alpha = 0f), 0.4f to ground, 1f to ground))
                            .windowInsetsPadding(
                                WindowInsets.systemBars.union(WindowInsets.displayCutout)
                                    .only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal),
                            )
                            .padding(start = Kit.s24, end = Kit.s24, top = Kit.s20, bottom = Kit.s8),
                        contentAlignment = Alignment.Center,
                    ) {
                        val dockShape = Kit.continuous(30.dp)
                        // Its labels grow with the system's text, up to a size
                        // that still fits three across; the dock grows to hold them.
                        val density = LocalDensity.current
                        CompositionLocalProvider(
                            LocalDensity provides Density(density.density, density.fontScale.coerceAtMost(1.5f)),
                        ) {
                        Row(
                            Modifier
                                // Never across the crease of a foldable held open as a book.
                                .keptOffCrease(margin = Kit.s24)
                                .widthIn(max = 360.dp)
                                .fillMaxWidth()
                                .onGloballyPositioned { dockTop = it.boundsInWindow().top.toInt() }
                                .shadow(if (kit.dark) 16.dp else 12.dp, dockShape, ambientColor = Color.Black, spotColor = Color.Black)
                                .clip(dockShape)
                                // Opaque: a surface, never text showing through.
                                .background(if (kit.dark) kit.surfaceHover else kit.surface, dockShape)
                                .border(Kit.border1, kit.borderStrong, dockShape)
                                .padding(Kit.s4),
                            horizontalArrangement = Arrangement.spacedBy(Kit.s4),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            // On a device that isn't an admin, Add stays visible
                            // but dimmed, and a tap explains why.
                            val add = model.fleetMenu?.add?.takeIf { model.inFleet && model.removal == null }
                            PageTab("Fleet", Icon.FLEET, page == 0, Modifier.weight(1f)) { page = 0 }
                            if (add != null) {
                                AddTab(add.label, add.enabled, Modifier.weight(1f)) {
                                    if (add.enabled) model.start(add.flow) else addWhy = add.why
                                }
                            }
                            PageTab("Settings", Icon.SETTINGS, page == 1, Modifier.weight(1f)) { page = 1 }
                        }
                        }
                    }
                }
            }
        }
        // Every flow that draws a screen: Add, Remove, Make Admin, the
        // recovery code, a group's name, a computer's Recent Activity. In
        // the window that started it.
        addWhy?.let { why -> Message(model.fleetMenu?.add?.label ?: "Add", why) { addWhy = null } }
        model.sheet?.takeIf { model.sheetWindow == null || model.sheetWindow === workspace }?.let { walk ->
            FlowSheet(walk) { if (model.sheet === walk) model.sheet = null }
        }
    }
}

/**
 * The dock's center action: not a page, so not drawn as one. The plus in
 * the accent's filled disc, as a button is, with its label in the tabs'
 * quiet color; it is never shown chosen.
 */
@Composable
private fun AddTab(label: String, enabled: Boolean, modifier: Modifier, start: () -> Unit) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.concentric(30.dp, Kit.s4))
    Column(
        modifier
            .heightIn(min = 52.dp)
            .clip(shape)
            .alpha(if (enabled) 1f else Kit.disabledAlpha)
            .clickable(role = Role.Button, onClick = start)
            .clearAndSetSemantics {
                contentDescription = label
                role = Role.Button
            }
            .padding(vertical = Kit.s4),
        verticalArrangement = Arrangement.spacedBy(Kit.s2, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier
                .size(24.dp)
                .background(kit.accent, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            KitIcon(Icon.PLUS, size = Kit.icon, color = kit.onAccent)
        }
        KitText(label, Type.status, color = kit.muted, maxLines = 1)
    }
}

@Composable
private fun PageTab(name: String, icon: Icon, on: Boolean, modifier: Modifier, pick: () -> Unit) {
    val kit = Kit.colors
    val color = if (on) kit.accentText else kit.muted
    val view = LocalView.current
    val shape = Kit.continuous(Kit.concentric(30.dp, Kit.s4))
    Column(
        modifier
            .heightIn(min = 52.dp)
            .clip(shape)
            .then(
                if (on) {
                    Modifier
                        .background(kit.accentSoft, shape)
                        .border(Kit.border1, kit.border, shape)
                } else {
                    Modifier
                },
            )
            .clickable(role = Role.Tab) {
                if (!on) Haptics.selection(view)
                pick()
            }
            // One name for a screen reader: the tab's, said once.
            .clearAndSetSemantics {
                contentDescription = name
                role = Role.Tab
                selected = on
            }
            .padding(vertical = Kit.s4),
        verticalArrangement = Arrangement.spacedBy(Kit.s2, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        // In Add's disc's 24, so the three labels share a line.
        Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) { KitIcon(icon, size = 20.dp, color = color) }
        KitText(name, Type.status, color = color, maxLines = 1)
    }
}
