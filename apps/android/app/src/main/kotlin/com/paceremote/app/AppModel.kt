package com.paceremote.app

import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.pace_client.ClientException
import uniffi.pace_client.Device
import uniffi.pace_client.Effect
import uniffi.pace_client.FleetGroup
import uniffi.pace_client.FleetMenu
import uniffi.pace_client.FleetNotice
import uniffi.pace_client.PermissionsSummary
import uniffi.pace_client.FleetRemoval
import uniffi.pace_client.FleetStatus
import uniffi.pace_client.FlowKind
import uniffi.pace_client.HostEntry
import uniffi.pace_client.LampKind
import uniffi.pace_client.ManagedFleet
import uniffi.pace_client.MemberMenu
import uniffi.pace_client.LastSeen
import uniffi.pace_client.OfflineBanner
import uniffi.pace_client.Reach
import uniffi.pace_client.lastSeenWords
import uniffi.pace_client.offlineBanner
import uniffi.pace_client.openOnLabel
import uniffi.pace_client.Tone
import uniffi.pace_client.bugNotice
import uniffi.pace_client.setAndroidKeystore
import uniffi.pace_client.UpdateNotice
import uniffi.pace_client.updateManifestUrl
import uniffi.pace_client.updateNotice
import uniffi.pace_client.suggestMemberName
import java.io.File

/** The app: one device, whatever windows show it. */
class PaceApp : Application() {
    /**
     * Made when first asked for, which is after the first activity has
     * read what it was launched with (`Launch`).
     */
    val model: AppModel by lazy { AppModel(this) }

    /** What the app has open, over its pages. */
    val workspace: Workspace by lazy { Workspace(this, model) }

    /** How many of the app's windows are on screen. */
    var windowsOnScreen = 0

    override fun onCreate() {
        super.onCreate()
        // A bug on one of the app's own threads (sound, the presenter, a
        // controller's rumble) ends that thread and is said; only one on
        // the main thread, whose loop it ended, ends the app.
        val crash = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            if (thread == Looper.getMainLooper().thread) {
                crash?.uncaughtException(thread, error)
            } else {
                model.bug("Its thread ${thread.name}", error)
            }
        }
        ThisDevice.read(this)
        Appearance.load(this)
        Settings.load(this)
    }
}

val mainHandler = Handler(Looper.getMainLooper())

/** An error from the core, in its own words. */
fun describe(error: Throwable): String = when (error) {
    is ClientException.Failed -> error.words
    is ClientException.Unavailable -> "${error.title}. ${error.detail}"
    is ClientException.NameTaken -> error.detail
    else -> error.message ?: error.toString()
}

/**
 * This device, its fleet and its hosts. The Rust core keeps all of it;
 * this only mirrors it for Compose and runs the core's blocking calls off
 * the main thread.
 */
class AppModel(private val context: Context) {
    /** A job that fails with an error nothing caught is a bug said (`bug`), not a crash at the next tap. */
    val scope = CoroutineScope(
        SupervisorJob() + Dispatchers.Main.immediate + CoroutineExceptionHandler { _, error -> bug("A task", error) },
    )

    /** A bug the app goes on after: logged with its trace, and said over every page. */
    fun bug(what: String, error: Throwable) {
        Log.e("pace", "a bug stopped: $what", error)
        mainHandler.post { notices.show(bugNotice("$what stopped: ${describe(error)}")) }
    }

    var device: Device? = null
        private set

    /** Why the device could not be opened, if it could not. */
    var startupError: String? = null
        private set
    var hosts by mutableStateOf(listOf<HostEntry>())
        private set

    /** The fleet's groups (Home, Lab), in the roster's order. */
    var groups by mutableStateOf(listOf<FleetGroup>())
        private set
    var fleet by mutableStateOf<FleetStatus>(FleetStatus.Local)
        private set
    var problem by mutableStateOf<String?>(null)

    /** The built-in Tailscale's key expires soon, or has: said on the Fleet page. */
    var keyWarning by mutableStateOf<uniffi.pace_client.TailnetKeyWarning?>(null)
        private set

    /** Asks the built-in Tailscale when its key expires. */
    fun checkTailnetKey(context: android.content.Context) {
        val device = device ?: return
        // A debug build can stand in a number: `adb shell setprop debug.pace.keydays 3`.
        val days = if (BuildConfig.DEBUG) {
            runCatching {
                Class.forName("android.os.SystemProperties").getMethod("get", String::class.java)
                    .invoke(null, "debug.pace.keydays") as String
            }.getOrNull()?.toIntOrNull()
        } else {
            null
        }
        scope.launch {
            keyWarning = withContext(Dispatchers.IO) { runCatching { device.tailnetKeyWarning(days) }.getOrNull() }
        }
    }

    /** A newer Pace Remote, for a copy installed from its APK; null otherwise. */
    var newerVersion by mutableStateOf<UpdateNotice?>(null)
        private set

    /**
     * Asks whether this build's channel offers a newer version, at most once
     * every six hours, on a copy Google Play did not install (Play updates
     * its own). Reads the release's signed manifest; the core decides
     * whether to trust it (pace_update's rules). Installs nothing.
     */
    fun checkForUpdate(context: android.content.Context) {
        if (fromPlay(context)) return
        val prefs = context.getSharedPreferences("update", android.content.Context.MODE_PRIVATE)
        val now = System.currentTimeMillis()
        if (now - prefs.getLong("checked", 0L) < 6 * 3600_000L) {
            newerVersion = prefs.getString("notice.version", null)?.let { version ->
                UpdateNotice(
                    version,
                    prefs.getString("notice.title", "") ?: "",
                    prefs.getString("notice.detail", "") ?: "",
                    prefs.getString("notice.action", "") ?: "",
                    prefs.getString("notice.page", "") ?: "",
                )
            }
            return
        }
        val dir = dataDirectory(context).path
        scope.launch {
            val found = withContext(Dispatchers.IO) {
                runCatching {
                    val connection = java.net.URL(updateManifestUrl(dir)).openConnection() as java.net.HttpURLConnection
                    connection.connectTimeout = 15_000
                    connection.readTimeout = 15_000
                    // Only the version: Android's default names the phone's model.
                    connection.setRequestProperty("User-Agent", "pace-remote-android/${BuildConfig.VERSION_NAME}")
                    try {
                        // A manifest is small; anything past 1 MiB is not one.
                        val bytes = connection.inputStream.use { input ->
                            val out = java.io.ByteArrayOutputStream()
                            val buffer = ByteArray(16 * 1024)
                            while (out.size() < (1 shl 20)) {
                                val read = input.read(buffer)
                                if (read < 0) break
                                out.write(buffer, 0, read)
                            }
                            out.toByteArray()
                        }
                        if (connection.responseCode != 200) null else updateNotice(String(bytes), dir)
                    } finally {
                        connection.disconnect()
                    }
                }.onFailure { Log.i("pace", "no update check: $it") }
            }
            if (found.isFailure) return@launch
            val notice = found.getOrNull()
            prefs.edit().apply {
                putLong("checked", now)
                if (notice == null) {
                    remove("notice.version")
                } else {
                    putString("notice.version", notice.version)
                    putString("notice.title", notice.title)
                    putString("notice.detail", notice.detail)
                    putString("notice.action", notice.action)
                    putString("notice.page", notice.page)
                }
            }.apply()
            newerVersion = notice
        }
    }

    /** Whether Google Play installed this copy. */
    private fun fromPlay(context: android.content.Context): Boolean {
        val installer = runCatching {
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                context.packageManager.getInstallSourceInfo(context.packageName).installingPackageName
            } else {
                @Suppress("DEPRECATION")
                context.packageManager.getInstallerPackageName(context.packageName)
            }
        }.getOrNull()
        return installer == "com.android.vending"
    }

    /** The fleet removed this device (or replaced it); null while it is a member. */
    var removal by mutableStateOf<FleetRemoval?>(null)
        private set

    /** What each host said to the last check, by address. */
    var reach by mutableStateOf(mapOf<String, Reach>())
    /** What each computer last said when it answered here, by name: its card keeps it, with its age, while it does not answer. */
    var lastSeen by mutableStateOf(mapOf<String, LastSeen>())
    /** Reconnect was pressed, and its check is not back yet. */
    var reconnecting by mutableStateOf(false)
        private set
    /** The way each computer was last reached, where it labels something. */
    var ways by mutableStateOf(mapOf<String, String>())
        private set
    var checking by mutableStateOf(false)
        private set
    private var checkAgain = false

    /** What each fleet computer said it serves, by address: whether it said, and its SSH port. */
    var ssh by mutableStateOf(mapOf<String, Pair<Boolean, UShort?>>())
        private set

    /** Computers being woken now, by name. */
    var waking by mutableStateOf(setOf<String>())
        private set

    /** The notices over the Fleet page: what a flow did (brand/README.md, "Notice and Banner"). */
    val notices = NoticeBoard(scope)

    /** The fleet as an admin device sees it; null out of a fleet. */
    var managed by mutableStateOf<ManagedFleet?>(null)
        private set

    /** The flow shown as a sheet (Add, Remove, the recovery code…). */
    var sheet by mutableStateOf<Walk?>(null)

    /** The window that started the sheet, which draws it. */
    var sheetWindow: Workspace? = null
        private set

    /** What each of the app's windows has open. */
    private val windows = mutableListOf<Workspace>()

    /** The window last touched: keys, the clipboard, sound and controllers follow it. */
    var frontWindow by mutableStateOf<Workspace?>(null)
        private set

    fun register(window: Workspace) {
        if (window !in windows) windows.add(window)
    }

    /** A window closed. */
    fun forget(window: Workspace) {
        windows.remove(window)
        if (frontWindow === window) frontWindow = windows.firstOrNull()
        if (sheetWindow === window) sheetWindow = null
        refreshWindows()
    }

    fun windowTouched(window: Workspace) {
        if (frontWindow === window) return
        frontWindow = window
        refreshWindows()
    }

    /** Every window follows what changed. */
    fun refreshWindows() {
        for (window in windows.toList()) window.refresh()
    }

    /** A computer's screen leaves whichever window shows it. */
    fun closeScreenEverywhere(computer: String) {
        for (window in windows.toList()) window.closeScreen(computer)
    }

    /** First run, while this device is in no fleet: the flow the Fleet page draws. */
    var setup by mutableStateOf<Walk?>(null)
        private set

    /** A guest's visit that ended on this device: the core's words, and the invite's link for Join Again. */
    var visitEnded by mutableStateOf<Pair<uniffi.pace_client.VisitEnded, String>?>(null)

    /** Flows with nothing to draw, while they run, and the computer each one wakes. */
    private val quiet = mutableListOf<Pair<Walk, String?>>()
    /** Flows whose sheet closed that still listen: Invite a Guest while an invite asks first. */
    private val listening = mutableListOf<Walk>()
    var fleetMenu by mutableStateOf<FleetMenu?>(null)
        private set
    var fleetNotices by mutableStateOf(listOf<FleetNotice>())

    /** Settings' Permissions row: how the permissions this app uses stand. */
    var permissions by mutableStateOf<PermissionsSummary?>(null)
        private set
    var menus by mutableStateOf(mapOf<String, MemberMenu>())
        private set

    /** What a flow asked to open: one computer, or a group's. */
    var opening by mutableStateOf<Opening?>(null)

    data class Opening(val group: String?, val computers: List<String>)

    /** A computer this device was let in to as a guest (Join as a Guest), to open in the window that asked. */
    var guestOpening by mutableStateOf<GuestTicket?>(null)

    /** An invite link the app was opened with: Join as a Guest starts with it. */
    var guestLink by mutableStateOf<String?>(null)

    /** A admin device pairing code from a `paceremote://pair/…` deep link. */
    var pairCode by mutableStateOf<String?>(null)

    /** Join Again, on a device its fleet removed: first run goes on at once, with a new code. */
    var rejoin = false

    /** Where the fleet's root key is kept. */
    var vault: RootKeyVault? = null
        private set

    /** Whether a foreground Admin Unlock session is currently open. */
    var adminUnlocked by mutableStateOf(false)
        private set

    /** Remaining minutes in the foreground Admin Unlock session, or null when locked. */
    var adminUnlockMinutes by mutableStateOf<Int?>(null)
        private set

    fun refreshAdminUnlock() {
        val mins = vault?.remainingMinutes
        adminUnlockMinutes = mins
        adminUnlocked = mins != null
    }

    fun lockAdmin() {
        vault?.forget()
        adminUnlocked = false
        adminUnlockMinutes = null
    }

    /** Admin Unlock asked for now: the screen lock, and changes stay unlocked for the window Settings names. */
    fun unlockAdmin() {
        val vault = vault ?: return
        scope.launch {
            withContext(kotlinx.coroutines.Dispatchers.IO) { runCatching { vault.unlock() } }
            refreshAdminUnlock()
        }
    }

    /** What a widget or a shortcut asked for, until the Fleet page takes it. */
    var quickLink by mutableStateOf<uniffi.pace_client.QuickLink?>(null)

    init {
        try {
            // The Rust core's key store reaches the Android Keystore
            // through this, so it comes before the device is opened.
            setAndroidKeystore(DeviceKeystore(context))
            // The Tailscale built into the app, for the core to start
            // when its person chose it; and the fleet's computers on this
            // network.
            BuiltInTailnet.install(context)
            LanBrowser.start(context)
            val dir = dataDirectory(context)
            val device = Device.open(dir.path)
            this.device = device
            val vault = RootKeyVault(context, dir.name)
            vault.onStateChanged = { _ -> mainHandler.post { refreshAdminUnlock() } }
            this.vault = vault
            device.setRootStore(vault)
            // What the flows call this device: "this phone", "This Tablet".
            device.callIt(ThisDevice.word, ThisDevice.title)
            if (BuildConfig.DEBUG) {
                // An emulator has no tailnet: `--es PaceListenAt
                // 127.0.0.1:50607` has this device wait to join, and offer
                // the fleet's key, there instead (docs/phone-apps.md, "Trying
                // the Flows").
                Launch.listenAt?.let { runCatching { device.standInListen(it) } }
            }
            Log.i("pace", "device: ${device.keyStorage()}")
            reload()
        } catch (e: Throwable) {
            Log.e("pace", "the device could not be opened", e)
            startupError = describe(e)
        }
    }

    /** Where this device's key is kept, in the core's own words. */
    val keyStorage: String get() = device?.keyStorage() ?: ""

    val inFleet: Boolean get() = fleet is FleetStatus.Member

    /** This device is an admin device: it holds the root key. */
    val manages: Boolean get() = managed?.manages ?: false

    /**
     * Reads the host list and fleet again: after a session (its fleet
     * exchange may have brought a newer roster), a join or a sync.
     */
    fun reload() {
        val device = device ?: return
        hosts = device.hostEntries()
        groups = device.fleetGroups()
        fleet = device.fleetStatus()
        managed = device.managedFleet()
        removal = device.removal()
        fleetMenu = device.fleetMenu()
        fleetNotices = device.fleetNotices()
        permissions = device.permissionsSummary()
        val awake = hosts.filter { reach[it.address] is Reach.Ready }
        menus = device.memberMenus(awake.map { it.name }, waking.toList())
        QuickOpen.publish(context, device)
        // In no fleet: first run, the flow the Fleet page draws.
        if (!inFleet && removal == null && startupError == null) {
            if (setup == null) {
                val walk = Walk(device, FlowKind.Setup(suggestMemberName(ThisDevice.name)), this)
                setup = walk
                walk.refresh()
                if (rejoin) {
                    rejoin = false
                    walk.press("join")
                }
            }
        } else {
            setup?.let {
                setup = null
                it.close()
            }
        }
    }

    // MARK: Flows

    /**
     * Starts one of the fleet's flows (`FlowView.kt`): as a sheet, or, for
     * one with nothing to draw, in the background, its effects saying
     * everything.
     */
    fun start(kind: FlowKind) {
        val device = device ?: return
        when (kind) {
            is FlowKind.Wake -> {
                if (kind.computer in waking) return
                waking = waking + kind.computer
                run(Walk(device, kind, this), kind.computer)
            }
            is FlowKind.SetInGroup, is FlowKind.ConnectAll -> run(Walk(device, kind, this), null)
            else -> {
                // An invite's sheet again: the walk kept listening for it stops.
                if (kind is FlowKind.InviteGuest) {
                    listening.filter { it.inviteFor == kind.computer }.forEach { stopListening(it) }
                }
                val walk = Walk(device, kind, this)
                sheetWindow = frontWindow
                sheet = walk
                walk.refresh()
            }
        }
    }

    /** A sheet closed on a flow that still listens: it is kept, to say what it hears in a notice. */
    fun keepListening(walk: Walk) {
        walk.listening = true
        // Out of sight: what it hears is said in a notice now.
        walk.flow.setShown(false)
        listening.add(walk)
    }

    /** It listens no more, or another took its place: let it go. */
    fun stopListening(walk: Walk) {
        listening.remove(walk)
        noticeFrom.values.removeAll { it === walk }
        walk.close()
        followListening()
    }

    /**
     * While an invite that asks first waits, its computer is listened for
     * with the app out of sight too (`GuestService`): the sheet's own walk
     * or one kept with its sheet closed.
     */
    fun followListening() {
        val computers = (listening + listOfNotNull(sheet))
            .filter { it.flow.listens() }
            .mapNotNull { it.inviteFor?.let { name -> device?.shownName(name) ?: name } }
            .distinct()
        GuestService.follow(context, computers)
    }

    /** The walk that said each notice with answers a notification can press, by its key. */
    private val noticeFrom = mutableMapOf<String, Walk>()

    /**
     * A notification's Let In or Turn Away (`press`), or a tap on it
     * (empty): pressed on the walk that said it while it still listens,
     * else Invite a Guest opens for its computer to answer there.
     */
    fun answerNotice(key: String, press: String) {
        val walk = noticeFrom.remove(key)?.takeIf { it.flow.listens() }
        if (walk != null && press.isNotEmpty()) {
            walk.press(press)
            return
        }
        val computer = key.removePrefix("guest-asking:").substringBeforeLast(':')
        val name = hosts.firstOrNull { it.name.equals(computer, ignoreCase = true) }?.name ?: computer
        start(FlowKind.InviteGuest(name))
    }

    private fun run(walk: Walk, waking: String?) {
        quiet.add(walk to waking)
        walk.refresh()
    }

    /** A flow is over: a quiet one is let go. */
    fun finished(walk: Walk) {
        val at = quiet.indexOfFirst { it.first === walk }
        if (at < 0) return
        val (_, name) = quiet.removeAt(at)
        walk.close()
        if (name != null) {
            waking = waking - name
            reload()
        }
    }

    /**
     * Measures the permissions this app uses and hands them to the core,
     * which the Permissions page and its Settings row read: as a window
     * comes to the front, from Settings most often.
     */
    fun measurePermissions() {
        val device = device ?: return
        device.setPermissions(AppPermissions.measure(context, device.appPermissions()))
        permissions = device.permissionsSummary()
        fleetNotices = device.fleetNotices()
    }

    /** Does what a flow asked of the app; `from` is the walk that asked. */
    fun perform(effect: Effect, from: Walk? = null) {
        when (effect) {
            is Effect.Notice -> {
                val n = effect.notice
                // Errors are not notices: what failed is a banner.
                if (n.tone == Tone.DANGER) {
                    problem = listOfNotNull(n.title, n.detail.ifEmpty { null }).joinToString(". ")
                } else {
                    notices.show(n)
                }
            }
            is Effect.Notify -> {
                notices.show(effect.notice)
                if (from != null && effect.notice.answers.isNotEmpty()) noticeFrom[effect.notice.key] = from
                // Out of sight: the system's own notification says it.
                if (((context as? PaceApp)?.windowsOnScreen ?: 0) == 0) GuestService.knock(context, effect.notice)
            }
            // The walk that said it stays noted: coming to the front
            // withdraws a knock just before its notification's answer
            // arrives.
            is Effect.Withdraw -> {
                notices.withdraw(effect.key)
                GuestService.withdraw(context, effect.key)
            }
            is Effect.Reload -> {
                reload()
                checkHosts()
            }
            is Effect.Open -> opening = Opening(null, listOf(effect.computer))
            is Effect.OpenAll -> opening = Opening(effect.group, effect.computers)
            is Effect.Start -> start(effect.flow)
            // A knock a check heard: kept as a sheet closed on a flow that
            // listens is, saying it in a notice.
            is Effect.Listen -> device?.let { device ->
                val walk = Walk(device, effect.flow, this)
                keepListening(walk)
                walk.refresh()
            }
            is Effect.OpenGuest -> guestOpening = GuestTicket(effect.computer, effect.link, effect.name)
            is Effect.OpenLink -> runCatching {
                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(effect.url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            // Android opens this app's own page of Settings.
            is Effect.OpenSettings -> AppPermissions.openSettings(context)
            is Effect.AskPermission -> AppPermissions.ask(context, effect.grant)
            // The share sheet: a password manager, Drive, a message to oneself.
            is Effect.Share -> runCatching { shareText(context, effect.text, effect.title) }
            is Effect.Copy -> copyToClipboard(context, effect.text)
            // No file manager to show a program in here.
            is Effect.Reveal -> {}
            is Effect.GroupRenamed -> {
                // The list keeps showing a group it showed, under its new name.
                if (Settings.shownGroup.equals(effect.from, ignoreCase = true)) Settings.setShownGroup(context, effect.to)
            }
        }
    }


    fun setAddress(host: HostEntry, address: String) {
        val device = device ?: return
        try {
            device.setFleetHostAddress(host.name, address)
            reload()
        } catch (e: Exception) {
            problem = describe(e)
        }
    }

    /**
     * Asks every host whether it answers, for the lamps: on appear and on
     * pull to refresh. Fleet hosts are asked for their roster on the way,
     * so a newer one arrives too.
     */
    fun checkHosts() {
        val device = device ?: return
        // Asked again while a check runs: run once more after it, so no
        // host keeps what a check before the change said of it.
        if (checking) {
            checkAgain = true
            return
        }
        checking = true
        scope.launch {
            do {
                checkAgain = false
                if (lastSeen.isEmpty()) {
                    lastSeen = withContext(Dispatchers.IO) { runCatching { device.lastSeen() }.getOrDefault(emptyMap()) }
                }
                val results = withContext(Dispatchers.IO) { runCatching { device.checkHosts() }.getOrDefault(emptyList()) }
                lastSeen = withContext(Dispatchers.IO) { runCatching { device.lastSeen() }.getOrDefault(lastSeen) }
                reach = results.associate { it.address to it.reach }
                // A guest knocking at one of them, wherever the invite was made.
                for (effect in withContext(Dispatchers.IO) { device.knocksHeard() }) perform(effect)
                ways = results.associate { it.address to it.way }
                ssh = results.associate { it.address to (it.servicesKnown to it.sshPort) }
            } while (checkAgain)
            checking = false
            reconnecting = false
            reload()
            // A newer list may offer this device the fleet's key, or no
            // longer make it an admin device: the key kept here follows
            // it, and the core says so.
            val said = withContext(Dispatchers.IO) { runCatching { device.settleRootKey() }.getOrNull() }
            if (said != null) {
                reload()
                perform(said)
            }
        }
    }

    /** Why the last check did not let this device in, in its words. */
    fun refusal(host: HostEntry): String? = (reach[host.address] as? Reach.Refused)?.why

    /** Where a host sorts: Ready first, then Not Admitted, not known yet, Offline last. */
    fun rank(host: HostEntry): Int = when (reach[host.address]) {
        is Reach.Ready -> 0
        is Reach.Refused -> 1
        null -> 2
        is Reach.Offline -> 3
    }

    /** Where each computer last sorted, by address, while a check is under way. */
    private val lastRank = mutableMapOf<String, Int>()

    /**
     * Where a host sorts in the list: as `rank`, but a computer being
     * checked again (after it was opened, or on the 15-second check) keeps
     * its place instead of dropping to "not known yet" and back.
     */
    fun listRank(host: HostEntry): Int {
        val now = rank(host)
        if (now == 2) return lastRank[host.address] ?: now
        lastRank[host.address] = now
        return now
    }

    /** Whether something is under way for `host`: its lamp's place shows the spinner. */
    fun working(host: HostEntry): Boolean = host.name in waking || (reach[host.address] == null && checking)

    /** The lamp and word for a host in the list. */
    fun status(host: HostEntry): Pair<LampKind, String> {
        if (host.name in waking) return LampKind.WARNING to "Waking"
        return when (val r = reach[host.address]) {
            null -> LampKind.IDLE to if (checking) "Checking" else "Not Checked"
            // Other devices have it open: opening it joins them.
            is Reach.Ready -> LampKind.LIVE to openOnLabel(r.openOn, r.guests).ifEmpty { "Ready" }
            is Reach.Offline -> LampKind.IDLE to "Offline"
            is Reach.Refused -> LampKind.WARNING to "Not Admitted"
        }
    }

    /**
     * The line under a computer's name: how old its last answer is while it isn't answering, or
     * the way it was reached, first so a phone's width keeps it; then what it is.
     */
    fun cardLine(host: HostEntry): String {
        // Alone: beside the status, a phone has room for this much.
        lastSeen[host.name]?.takeIf { reach[host.address] !is Reach.Ready }?.let { return lastSeenWords(it.at) }
        return listOf(ways[host.address].orEmpty(), host.subtitle).filter { it.isNotEmpty() }.joinToString(" · ")
    }

    /** Why what needs the computer can't run now; null while it may answer. */
    fun offlineWhy(host: HostEntry): String? =
        if (reach[host.address] is Reach.Offline) "${host.name} is offline." else null

    /** Reconnect, over a list that doesn't answer: checks them now. */
    fun reconnect() {
        reconnecting = true
        checkHosts()
    }

    /** The banner over a list none of whose computers answers. */
    val offline: OfflineBanner?
        get() = offlineBanner(hosts.filter { reach[it.address] is Reach.Offline }.map { it.name }, hosts.size.toUInt())

    /** Whether `host`'s terminal and files can open, at which SSH port (0 for the default), and why not. */
    fun shell(host: HostEntry): Pair<UShort, String?> {
        val said = ssh[host.address] ?: return 0.toUShort() to null
        if (said.first && said.second == null) return 0.toUShort() to "SSH is off on ${host.name}."
        return (said.second ?: 0.toUShort()) to null
    }

    fun leaveFleet() {
        try {
            device?.leaveFleet()
        } catch (e: Exception) {
            problem = describe(e)
        }
        reload()
    }

    /** The app left the front: the next use of the fleet's key asks again. */
    fun wentToBackground() {
        vault?.forget()
        for (walk in listOfNotNull(sheet, setup)) {
            // An invite's sheet out of sight: a knock is a notification now.
            if (walk.flow.listens()) {
                walk.flow.setShown(false)
                walk.refresh()
            }
        }
    }

    /** The app is in front again: an invite's sheet shows its own knocks. */
    fun cameToFront() {
        sheet?.let { walk ->
            if (walk.flow.listens()) {
                walk.flow.setShown(true)
                walk.refresh()
            }
        }
    }

    companion object {
        /**
         * Where the fleet, the host list and the note of where this
         * device's key is kept live: the app's own no-backup folder. The
         * key itself is in the Android Keystore (`pace_network::keystore`);
         * the folder holds only what finds it again on this device.
         */
        /** Every word `status` gives but the names of devices a computer is open on: a card's status keeps room for the longest. */
        val statusWords = listOf("Checking", "Not Checked", "Ready", "Offline", "Not Admitted", "Waking")

        fun dataDirectory(context: Context): File {
            var name = "pace-remote"
            // `--es PaceDataDir demo` keeps a second, separate state (its
            // own key, fleet and computers), for a walk with example names.
            if (BuildConfig.DEBUG) Launch.dataDir?.let { name += "-$it" }
            return File(context.noBackupFilesDir, name).apply { mkdirs() }
        }
    }
}

/**
 * What a debug build was launched with (`adb shell am start --es
 * PaceListenAt 127.0.0.1:50607 …`), kept across the process's life:
 * testing aids, read before the device is opened. A release build reads
 * none of them.
 */
object Launch {
    var listenAt: String? = null
    var dataDir: String? = null

    /** Computers to open at launch, by name, as Connect All would. */
    var open: List<String> = emptyList()

    /** A stand-in for the display's corner, in points: an emulator's has none to read. */
    var screenCorner = 0

    /** `--ez PaceAllowShots true`: a secret on screen does not block screenshots, for pictures of the layout. Debug builds only. */
    var allowShots = false

    /** `--ez PaceGallery true`: the component gallery in place of the pages, for parity shots. Debug builds only. */
    var gallery = false

    fun read(context: Context, intent: Intent?) {
        if (!BuildConfig.DEBUG) return
        val prefs = Prefs.of(context)
        // An extra given once stays for later launches from the launcher,
        // until it is given empty.
        for (key in listOf("PaceListenAt", "PaceDataDir")) {
            intent?.getStringExtra(key)?.let { prefs.edit().putString("launch.$key", it).apply() }
        }
        listenAt = prefs.getString("launch.PaceListenAt", "")?.ifEmpty { null }
        dataDir = prefs.getString("launch.PaceDataDir", "")?.ifEmpty { null }
        open = intent?.getStringExtra("PaceOpen")?.split(",")?.filter { it.isNotEmpty() } ?: emptyList()
        intent?.takeIf { it.hasExtra("PaceAllowShots") }?.let { allowShots = it.getBooleanExtra("PaceAllowShots", false) }
        intent?.takeIf { it.hasExtra("PaceGallery") }?.let { gallery = it.getBooleanExtra("PaceGallery", false) }
        intent?.takeIf { it.hasExtra("PaceScreenCorner") }?.let { screenCorner = it.getIntExtra("PaceScreenCorner", 0) }
        // `--es PaceSoundTap tap.raw`: a copy of every sample the sound hands
        // the device, in the app's cache folder, for scripts/sound-quality.py
        // (docs/performance.md, "Sound"). Sessions opened after.
        intent?.getStringExtra("PaceSoundTap")?.takeIf { it.isNotEmpty() }?.let {
            android.system.Os.setenv("PACE_SOUND_TAP", java.io.File(context.cacheDir, it).path, true)
        }
        // `--ez PaceSmoothPresent true|false`: pictures paced to the
        // refresh, or not, whatever the preset, to compare.
        intent?.takeIf { it.hasExtra("PaceSmoothPresent") }?.let {
            val on = it.getBooleanExtra("PaceSmoothPresent", false)
            android.system.Os.setenv("PACE_SMOOTH_PRESENT", if (on) "1" else "0", true)
        }
        // `--es PaceScaler linear`: the system's bilinear scaling, as before
        // the sharp filter, for pictures to compare. Sessions opened after.
        intent?.getStringExtra("PaceScaler")?.let {
            com.paceremote.app.session.Scaler.chosen =
                if (it == "linear") com.paceremote.app.session.Scaler.LINEAR else com.paceremote.app.session.Scaler.SHARP
        }
    }
}


/**
 * What a guest's session connects with: the computer's own name, the
 * invite's link and the name this device gave (`Effect.OpenGuest`).
 */
data class GuestTicket(val computer: String, val link: String, val name: String)
