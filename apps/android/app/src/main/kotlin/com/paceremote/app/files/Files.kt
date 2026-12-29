package com.paceremote.app.files

import android.Manifest
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.util.Log
import android.webkit.MimeTypeMap
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import com.paceremote.app.AppModel
import com.paceremote.app.Arriving
import com.paceremote.app.ButtonKind
import com.paceremote.app.Confirm
import com.paceremote.app.Divider
import com.paceremote.app.Edge
import com.paceremote.app.Field
import com.paceremote.app.Icon
import com.paceremote.app.IconButton
import com.paceremote.app.Kit
import com.paceremote.app.backGesture
import com.paceremote.app.KitBanner
import com.paceremote.app.KitButton
import com.paceremote.app.KitIcon
import com.paceremote.app.KitText
import com.paceremote.app.Lamp
import com.paceremote.app.MenuRow
import com.paceremote.app.MoreButton
import com.paceremote.app.ThisDevice
import com.paceremote.app.Notice
import com.paceremote.app.NoticeWords
import com.paceremote.app.Prefs
import com.paceremote.app.Sentence
import com.paceremote.app.Type
import com.paceremote.app.copyToClipboard
import com.paceremote.app.describe
import com.paceremote.app.mainHandler
import com.paceremote.app.session.copies
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.pace_client.ClashChoice
import uniffi.pace_client.sizeWords
import uniffi.pace_client.ClientException
import uniffi.pace_client.Device
import uniffi.pace_client.FileKind
import uniffi.pace_client.LampKind
import uniffi.pace_client.RemoteEntry
import uniffi.pace_client.RemoteFiles
import uniffi.pace_client.RemoteFolder
import uniffi.pace_client.ScreenListener
import uniffi.pace_client.TransferInfo
import uniffi.pace_client.TransferPhase
import uniffi.pace_client.savedHereWords
import uniffi.pace_client.shownFolder
import uniffi.pace_client.shownPath
import uniffi.pace_client.clashWords
import uniffi.pace_client.deleteQuestion
import uniffi.pace_client.deleteRow
import uniffi.pace_client.pathToCopy
import uniffi.pace_client.filesWords
import uniffi.pace_client.folderEmpty
import uniffi.pace_client.transfersSummary
import java.io.File
import java.util.UUID

/**
 * One computer's files: its folders over SFTP, and downloads and uploads
 * that resume after a drop. The Rust core (`RemoteFiles`, the desktop
 * app's own SFTP and transfer engine) does the work; this mirrors it for
 * Compose.
 */
class FilesModel(private val context: Context, device: Device, val member: String, val port: UShort, private val app: AppModel) {
    private var files: RemoteFiles? = null

    /** The computer as people named it, for every word here. */
    val shown: String = device.shownName(member)

    /** Each folder listed, by its path as asked. */
    var folders by mutableStateOf(mapOf<String, RemoteFolder>())
        private set
    var loading by mutableStateOf(setOf<String>())
        private set

    /** Why a folder could not be listed, by its path. */
    var problems by mutableStateOf(mapOf<String, String>())
        private set
    var showHidden by mutableStateOf(Prefs.of(context).getBoolean("files.hidden", false))
        private set

    /** The folders opened below the home folder, in order. */
    var stack by mutableStateOf(listOf<String>())
    var home by mutableStateOf<String?>(null)
        private set
    var homeProblem by mutableStateOf<String?>(null)
        private set
    /** The computer was taken out of the fleet: nothing here can work again, so no problem offers Try Again. */
    var removed by mutableStateOf(false)
        private set
    var transfers by mutableStateOf(listOf<TransferInfo>())
        private set
    var notice by mutableStateOf<NoticeWords?>(null)
        private set
    var problem by mutableStateOf<String?>(null)

    /** The folders of copies this screen made (a file looked at or shared, a file being uploaded). */
    private val made = mutableSetOf<File>()

    /** Each upload's folders of copies, deleted when it ends. */
    private val uploading = mutableMapOf<ULong, Set<File>>()

    /** Transfers started to open or share a file: what to do when done. */
    private val waiting = mutableMapOf<ULong, Waiting>()

    /** Fetches to open or share, which leave the strip when done. */
    private val hidden = mutableSetOf<ULong>()

    /** Downloads already put in the device's Downloads, and where each is there. */
    private val published = mutableMapOf<ULong, Uri>()
    private var pending = false
    private var noticeClear: Job? = null
    private var removalWatch: Job? = null
    private var lastSaved: Uri? = null

    private enum class Waiting { LOOK, SHARE, SAVE }

    init {
        try {
            files = device.openFiles(
                member, port,
                object : ScreenListener {
                    override fun changed() {
                        mainHandler.post {
                            if (pending) return@post
                            pending = true
                            mainHandler.postDelayed({
                                pending = false
                                refreshTransfers()
                            }, 100)
                        }
                    }
                },
            )
        } catch (e: Exception) {
            // Not a computer of this fleet (a tab kept from another): no
            // try reaches it, so the tab offers Close.
            removed = true
            homeProblem = problemWords(e)
        }
        watchForRemoval()
    }

    /**
     * Nothing runs on this tab's connection while it sits idle, so it asks
     * the fleet's list every few seconds: a computer taken out of the fleet
     * ends the tab at once, as a terminal's does.
     */
    private fun watchForRemoval() {
        val files = files ?: return
        removalWatch = app.scope.launch {
            while (true) {
                delay(3000)
                val words = withContext(Dispatchers.IO) { files.removedWords() } ?: continue
                removed = true
                folders = emptyMap()
                homeProblem = words
                return@launch
            }
        }
    }

    /** A fresh folder in the cache for a file only looked at or shared. */
    private fun scratch(kind: String): File {
        val dir = File(context.cacheDir, "downloads/$kind/${UUID.randomUUID()}").apply { mkdirs() }
        made.add(dir)
        return dir
    }

    /** Where a download lands first: this app's own Downloads folder. */
    private fun downloads(): File = File(context.filesDir, "Downloads").apply { mkdirs() }

    /** Its first folder is being read: not yet for a tab that came back and was not looked at. */
    var opening by mutableStateOf(false)
        private set

    fun start() {
        val files = files ?: return
        val home = home
        if (home != null) {
            if (folders[home] == null) load(home)
            return
        }
        opening = true
        app.scope.launch {
            try {
                val path = withContext(Dispatchers.IO) { files.home() }
                this@FilesModel.home = path
                load(path)
            } catch (e: Exception) {
                homeProblem = problemWords(e)
            }
            opening = false
        }
    }

    fun retryHome() {
        homeProblem = null
        start()
    }

    fun load(path: String) {
        val files = files ?: return
        if (path in loading) return
        loading = loading + path
        app.scope.launch {
            try {
                val folder = withContext(Dispatchers.IO) { files.list(path) }
                folders = folders + (path to folder)
                problems = problems - path
            } catch (e: Exception) {
                problems = problems + (path to problemWords(e))
            }
            loading = loading - path
        }
    }

    fun toggleHidden() {
        showHidden = !showHidden
        Prefs.of(context).edit().putBoolean("files.hidden", showHidden).apply()
    }

    /**
     * A folder as the list says where it is, as the core words it for
     * every platform: "Home › Documents", never `~`. Copy Path copies the
     * whole path.
     */
    fun shown(path: String): String = shownFolder(path, home)

    /** Transfers to show: a fetch to open or share only while it runs. */
    val listed: List<TransferInfo> get() = transfers.filter { !(it.id in hidden && it.phase == TransferPhase.DONE) }

    fun entries(path: String): List<RemoteEntry> = (folders[path]?.entries ?: emptyList()).filter { showHidden || !it.hidden }

    private fun refreshTransfers() {
        val files = files ?: return
        transfers = files.transfers()
        TransferService.report(context, this, transfers)
        for (t in transfers) {
            val what = waiting[t.id] ?: continue
            when (t.phase) {
                TransferPhase.DONE -> {
                    waiting.remove(t.id)
                    val saved = t.saved?.let { File(it) } ?: continue
                    when (what) {
                        Waiting.LOOK -> open(saved)
                        Waiting.SHARE -> share(listOf(lend(saved)))
                        Waiting.SAVE -> {
                            val uri = publish(t.id, saved)
                            lastSaved = uri
                            show(NoticeWords(savedHereWords(t.title, ThisDevice.word), savedWhere(), "Share"))
                        }
                    }
                }
                TransferPhase.FAILED, TransferPhase.CANCELED -> waiting.remove(t.id)
                else -> {}
            }
        }
        // An upload's copies, once it is over (a failed one keeps them,
        // for Retry, until the screen closes).
        for (t in transfers) {
            if (!t.download && (t.phase == TransferPhase.DONE || t.phase == TransferPhase.CANCELED)) {
                for (dir in uploading.remove(t.id) ?: emptySet()) if (made.remove(dir)) dir.deleteRecursively()
            }
        }
        for (dir in files.touched()) if (folders[dir] != null) load(dir)
    }

    private fun savedWhere() = if (Build.VERSION.SDK_INT >= 29) {
        "In this ${ThisDevice.word}'s Downloads folder, under Pace Remote."
    } else {
        "In Pace Remote's own folder on this ${ThisDevice.word}. Share sends it on."
    }

    /**
     * A finished download goes to the device's own Downloads (under Pace
     * Remote), where every app finds it, and leaves this app's folder.
     * Before Android 10 an app cannot put a file there unasked: it stays
     * in the app's folder and is lent out by Share.
     */
    private fun publish(id: ULong, saved: File): Uri {
        published[id]?.let { return it }
        if (Build.VERSION.SDK_INT < 29) return lend(saved)
        fun one(file: File, under: String): Uri? = runCatching {
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, file.name)
                put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/Pace Remote$under")
                mime(file.name)?.let { put(MediaStore.Downloads.MIME_TYPE, it) }
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val uri = context.contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return@runCatching null
            context.contentResolver.openOutputStream(uri)!!.use { out -> file.inputStream().use { it.copyTo(out) } }
            context.contentResolver.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
            uri
        }.onFailure { Log.w("pace", "files: ${file.name} stayed in the app's folder: ${it.message}") }.getOrNull()
        val uri = if (saved.isDirectory) {
            var first: Uri? = null
            for (file in saved.walkTopDown().filter { it.isFile }) {
                val under = file.parentFile!!.relativeTo(saved.parentFile!!).path
                val put = one(file, "/$under")
                if (first == null) first = put
            }
            first
        } else {
            one(saved, "")
        } ?: return lend(saved)
        saved.deleteRecursively()
        published[id] = uri
        return uri
    }

    private fun mime(name: String): String? =
        MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())

    /** A file of this app's, lent to another app for as long as it reads it. */
    private fun lend(file: File): Uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)

    /** Opens a file in whatever app shows its kind. */
    private fun open(file: File) {
        val intent = Intent(Intent.ACTION_VIEW)
            .setDataAndType(lend(file), mime(file.name) ?: "*/*")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        runCatching { context.startActivity(intent) }.onFailure {
            show(NoticeWords("No app here opens ${file.name}", "Download it from its menu, or share it to an app that does."))
        }
    }

    /** The system's share sheet: another app, Nearby Share, a save to Drive. */
    fun share(uris: List<Uri>) {
        if (uris.isEmpty()) return
        val intent = if (uris.size == 1) {
            Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, uris[0])
        } else {
            Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(uris))
        }
        intent.setType(context.contentResolver.getType(uris[0]) ?: "*/*").addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        runCatching { context.startActivity(Intent.createChooser(intent, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
    }

    fun performNoticeAction() {
        lastSaved?.let { share(listOf(it)) }
        notice = null
    }

    private fun show(notice: NoticeWords) {
        noticeClear?.cancel()
        this.notice = notice
        // How long it stays is the shared core's, from its words (`noticeMs`).
        val ms = uniffi.pace_client.noticeMs(notice.text, notice.detail ?: "").toLong()
        noticeClear = app.scope.launch {
            delay(ms)
            this@FilesModel.notice = null
        }
    }

    /**
     * Open: the file comes to the cache, then shows in the app for its
     * kind. A file past `LOOK_LIMIT` is not fetched just to be looked at.
     */
    fun look(entry: RemoteEntry) {
        val files = files ?: return
        if (entry.size > LOOK_LIMIT) {
            show(
                NoticeWords("${entry.shown} is ${sizeWords(entry.size)}", filesWords(shown).tooLarge),
            )
            return
        }
        val id = files.download(listOf(entry.path), scratch("look").path)
        waiting[id] = Waiting.LOOK
        hidden.add(id)
        refreshTransfers()
    }

    fun download(entries: List<RemoteEntry>) {
        val files = files ?: return
        if (entries.isEmpty()) return
        val id = files.download(entries.map { it.path }, downloads().path)
        waiting[id] = Waiting.SAVE
        refreshTransfers()
    }

    fun share(entry: RemoteEntry) {
        val files = files ?: return
        val id = files.download(listOf(entry.path), scratch("share").path)
        waiting[id] = Waiting.SHARE
        hidden.add(id)
        refreshTransfers()
    }

    fun upload(copies: List<File>, to: String) {
        val files = files ?: return
        if (copies.isEmpty()) return
        val dirs = copies.mapNotNull { it.parentFile }.toSet()
        made.addAll(dirs)
        val id = files.upload(copies.map { it.path }, to)
        uploading[id] = dirs
        refreshTransfers()
    }

    fun cancel(id: ULong) = files?.cancel(id)
    fun retry(id: ULong) = files?.retry(id)
    fun answer(id: ULong, choice: ClashChoice, all: Boolean) = files?.answer(id, choice, all)

    fun clearFinished() {
        files?.clearFinished()
        refreshTransfers()
    }

    /** Where a finished download is now, to share it. */
    fun saved(t: TransferInfo): Uri? =
        published[t.id] ?: t.saved?.let { File(it) }?.takeIf { it.exists() && it.isFile }?.let { lend(it) }

    /** What the question before a delete says, for [then] to ask it: for a folder, how much goes with it. */
    fun deleteWords(entry: RemoteEntry, then: (String) -> Unit) {
        if (entry.kind != FileKind.FOLDER) {
            then(filesWords(shown).deleteDetail)
            return
        }
        val files = files ?: return
        app.scope.launch { then(withContext(Dispatchers.IO) { files.folderHolds(entry.path) }) }
    }

    /** Runs a change (a new folder, a rename, a delete), then lists the folder again. */
    fun change(dir: String, doing: (RemoteFiles) -> Unit) {
        val files = files ?: return
        app.scope.launch {
            try {
                withContext(Dispatchers.IO) { doing(files) }
            } catch (e: Exception) {
                problem = describe(e)
            }
            load(dir)
        }
    }

    fun close() {
        removalWatch?.cancel()
        TransferService.report(context, this, emptyList())
        files?.end()
        noticeClear?.cancel()
        for (dir in made) dir.deleteRecursively()
        made.clear()
    }

    companion object {
        /** The largest file fetched just to open: past this, it is downloaded on purpose instead. */
        const val LOOK_LIMIT = 104_857_600uL

        /** What a run of the app left behind, swept when it starts again: copies looked at or shared. */
        fun sweepCopies(context: Context) {
            runCatching { File(context.cacheDir, "downloads").deleteRecursively() }
        }
    }
}

/** A failure in the words the core gave it: its title, a line break, and what to do. */
private fun problemWords(error: Throwable): String =
    if (error is ClientException.Unavailable) "${error.title}\n${error.detail}" else describe(error)

/**
 * A computer's files (brand/README.md, "Terminal and File List", as a
 * phone has it): a folder's list, folders first, each with its size and
 * when it changed; a tap opens a folder or a file, and each row's menu
 * downloads it to the device, shares it, renames or deletes it. + uploads
 * files or photos; the Transfers strip at the bottom shows what is moving.
 */
@Composable
fun FilesScreen(model: FilesModel, terminal: ((String) -> Unit)?, close: () -> Unit) {
    LaunchedEffect(model) { model.start() }
    // Back goes up a folder before it leaves the files.
    val back = com.paceremote.app.predictiveBack(model.stack.isNotEmpty()) { model.stack = model.stack.dropLast(1) }
    val home = model.home
    val homeProblem = model.homeProblem
    val w = remember(model.shown) { filesWords(model.shown) }
    Column(
        Modifier
            .fillMaxSize()
            .background(Kit.colors.background)
            .windowInsetsPadding(WindowInsets.navigationBars),
    ) {
        Box(
            Modifier
                .weight(1f)
                .backGesture(back),
        ) {
            when {
                home != null -> FolderView(model, model.stack.lastOrNull() ?: home, terminal, close)
                homeProblem != null -> Column {
                    FilesBar(w.title, onBack = null, close = close) {}
                    Box(Modifier.padding(Kit.s12)) { FilesProblem(homeProblem, if (model.removed) null else model::retryHome, close) }
                }
                else -> Column {
                    FilesBar(w.title, onBack = null, close = close) {}
                    com.paceremote.app.Loading(w.opening, Modifier.padding(Kit.s12))
                }
            }
        }
        TransfersStrip(model)
    }
    model.problem?.let { problem ->
        com.paceremote.app.Message(w.problem, problem) { model.problem = null }
    }
}

/** A folder's bar: back to the folder it is in, its name, and what can be done here. */
@Composable
private fun FilesBar(title: String, onBack: (() -> Unit)?, close: () -> Unit, actions: @Composable () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .height(Kit.control + Kit.s8)
            .padding(horizontal = Kit.s4),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onBack != null) IconButton(Icon.ARROW_LEFT, "Back", onBack) else Spacer(Modifier.width(Kit.s8))
        KitText(title, Type.title, Modifier.weight(1f), maxLines = 1)
        // No Done: the files are a tab, which its own close mark puts away.
        actions()
    }
    Divider()
}

private sealed class Naming {
    object NewFolder : Naming()
    class Rename(val entry: RemoteEntry) : Naming()
}

/** One folder's list. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun FolderView(model: FilesModel, path: String, terminal: ((String) -> Unit)?, done: () -> Unit) {
    val context = LocalContext.current
    val kit = Kit.colors
    var naming by remember { mutableStateOf<Naming?>(null) }
    var name by remember { mutableStateOf("") }
    var deleting by remember { mutableStateOf<RemoteEntry?>(null) }
    var deleteWords by remember { mutableStateOf("") }
    val w = remember(model.shown) { filesWords(model.shown) }
    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) model.upload(copies(context, uris), path)
    }
    val pickPhotos = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia()) { uris ->
        if (uris.isNotEmpty()) model.upload(copies(context, uris), path)
    }
    // Asked once, when something first moves: the notification is how a
    // transfer shows while the phone is locked. It runs whatever the answer.
    val askNotify = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    val moving = model.transfers.any { it.phase == TransferPhase.MOVING }
    LaunchedEffect(moving) {
        val prefs = Prefs.of(context)
        if (moving && Build.VERSION.SDK_INT >= 33 && !prefs.getBoolean("transfers.asked", false)) {
            prefs.edit().putBoolean("transfers.asked", true).apply()
            if (context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                askNotify.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
    }
    LaunchedEffect(path) { if (model.folders[path] == null) model.load(path) }
    val title = if (path == model.home) "Home" else shownPath(path.trimEnd('/').substringAfterLast('/').ifEmpty { "/" })
    Column(Modifier.fillMaxSize()) {
        FilesBar(title, onBack = if (model.stack.isNotEmpty()) ({ model.stack = model.stack.dropLast(1) }) else null, close = done) {
            MoreButton(w.add, {
                listOf(
                    MenuRow(w.uploadFiles, Icon.FILE) { pickFiles.launch(arrayOf("*/*")) },
                    MenuRow(w.uploadPhotos, Icon.UPLOAD) {
                        pickPhotos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                    },
                    MenuRow(w.newFolder, Icon.FOLDER_PLUS, divided = true) {
                        name = ""
                        naming = Naming.NewFolder
                    },
                )
            }, icon = Icon.FOLDER_PLUS)
            MoreButton(w.moreFolder, {
                listOfNotNull(
                    MenuRow(w.showHidden, checked = model.showHidden) { model.toggleHidden() },
                    MenuRow(w.refresh, Icon.REFRESH) { model.load(path) },
                    MenuRow(w.copyPath, Icon.COPY) { copyToClipboard(context, pathToCopy(path)) },
                    terminal?.let { MenuRow(w.openTerminal, Icon.TERMINAL) { it(path) } },
                )
            })
        }
        Arriving(model.notice, Edge.TOP, Modifier.padding(horizontal = Kit.s12).padding(top = Kit.s8)) { notice ->
            Notice(notice, perform = if (notice.action != null) ({ model.performNoticeAction() }) else null)
        }
        PullToRefreshBox(isRefreshing = false, onRefresh = { model.load(path) }, modifier = Modifier.fillMaxSize()) {
            val folder = model.folders[path]
            val entries = model.entries(path)
            LazyColumn(Modifier.fillMaxSize()) {
                // Where it is, below Home: at Home the title says it.
                if (path != model.home) {
                    item {
                        SelectionContainer {
                            KitText(
                                model.shown(path), Type.small, Modifier.padding(horizontal = Kit.s12, vertical = Kit.s8),
                                color = kit.muted, maxLines = 2, overflow = TextOverflow.StartEllipsis,
                            )
                        }
                    }
                }
                model.problems[path]?.let { problem ->
                    item { Box(Modifier.padding(Kit.s12)) { FilesProblem(problem, if (model.removed) null else { { model.load(path) } }, done) } }
                }
                if (folder != null) {
                    if (entries.isEmpty()) {
                        item {
                            val empty = folderEmpty(false, folder.entries.isNotEmpty(), true)
                            Column(Modifier.padding(Kit.s12), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                                KitText(empty[0], Type.label)
                                KitText(empty[1], Type.small, color = kit.muted)
                            }
                        }
                    }
                    items(entries, key = { it.path }) { entry ->
                        FileRow(
                            entry, model, terminal,
                            open = { if (entry.kind == FileKind.FOLDER) model.stack = model.stack + entry.path else model.look(entry) },
                            rename = {
                                name = entry.name
                                naming = Naming.Rename(entry)
                            },
                            // A folder is counted first, so the question says what goes.
                            delete = {
                                model.deleteWords(entry) { words ->
                                    deleteWords = words
                                    deleting = entry
                                }
                            },
                        )
                        Divider(Modifier.padding(start = Kit.s12 + Kit.s24 + Kit.s12))
                    }
                    folder.note?.let { note ->
                        item { KitText(note, Type.small, Modifier.padding(Kit.s12), color = kit.muted) }
                    }
                } else if (path in model.loading) {
                    item {
                        com.paceremote.app.Loading(w.reading, Modifier.padding(Kit.s12))
                    }
                }
            }
        }
    }
    naming?.let { what ->
        val rename = what is Naming.Rename
        val commit = {
            naming = null
            val n = name
            when (what) {
                is Naming.NewFolder -> model.change(path) { it.makeFolder(path, n) }
                is Naming.Rename -> model.change(path) { it.rename(what.entry.path, n) }
            }
        }
        com.paceremote.app.KitDialog(
            if (rename) w.renameTitle else w.newFolderTitle, { naming = null },
            buttons = {
                KitButton("Cancel", { naming = null })
                KitButton(if (rename) w.renameTitle else w.makeFolder, commit, kind = ButtonKind.PRIMARY, enabled = name.isNotBlank())
            },
        ) {
            Field(w.name, name, { name = it }, onSubmit = { if (name.isNotBlank()) commit() })
        }
    }
    deleting?.let { entry ->
        Confirm(
            deleteQuestion(listOf(entry.shown)),
            deleteWords,
            w.delete,
            onConfirm = {
                deleting = null
                val folder = entry.kind == FileKind.FOLDER
                model.change(path) { it.delete(entry.path, folder) }
            },
            onCancel = { deleting = null },
        )
    }
}

@Composable
private fun FileRow(
    entry: RemoteEntry,
    model: FilesModel,
    terminal: ((String) -> Unit)?,
    open: () -> Unit,
    rename: () -> Unit,
    delete: () -> Unit,
) {
    val context = LocalContext.current
    val kit = Kit.colors
    val icon = when (entry.kind) {
        FileKind.FOLDER -> Icon.FOLDER
        FileKind.LINK -> Icon.ARROW_RIGHT
        else -> Icon.FILE
    }
    val w = filesWords(model.shown)
    Row(
        Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = Kit.control + Kit.s8)
            .clickable(onClick = open)
            .padding(start = Kit.s12)
            .semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(Kit.s12),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.width(Kit.s24), contentAlignment = Alignment.Center) {
            KitIcon(icon, color = if (entry.kind == FileKind.FOLDER) kit.text else kit.muted)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
            KitText(entry.shown, Type.body, color = if (entry.hidden) kit.muted else kit.text, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
            if (entry.details.isNotEmpty()) KitText(entry.details, Type.small, color = kit.muted, maxLines = 1)
        }
        // A tap opens; Download is in sight beside it, not only in "…".
        if (entry.kind != FileKind.FOLDER) {
            IconButton(Icon.DOWNLOAD, "${w.download} ${entry.shown}", { model.download(listOf(entry)) })
        }
        MoreButton("More for ${entry.shown}", {
            listOfNotNull(
                if (entry.kind != FileKind.FOLDER) MenuRow("Open", Icon.EYE) { model.look(entry) } else null,
                MenuRow(w.download, Icon.DOWNLOAD) { model.download(listOf(entry)) },
                if (entry.kind != FileKind.FOLDER) MenuRow(w.share, Icon.SHARE) { model.share(entry) } else null,
                MenuRow(w.rename, Icon.PENCIL, action = rename),
                MenuRow(w.copyPath, Icon.COPY) { copyToClipboard(context, pathToCopy(entry.path)) },
                if (entry.kind == FileKind.FOLDER && terminal != null) MenuRow(w.openTerminalHere, Icon.TERMINAL) { terminal(entry.path) } else null,
                MenuRow(deleteRow(listOf(entry.shown)), Icon.TRASH, danger = true, divided = true, action = delete),
            )
        })
    }
}

/** Why a folder could not be listed: what happened, what to do, and Try Again where trying again can help. */
@Composable
private fun FilesProblem(text: String, retry: (() -> Unit)?, close: () -> Unit) {
    // The core's title and its sentence, on two lines.
    val parts = text.split("\n")
    val title = parts[0].takeIf { parts.size > 1 }
    val words = if (parts.size > 1) parts.drop(1).joinToString(" ") else parts[0]
    KitBanner(LampKind.FAILED, title, null, {}, button = { ProblemButton(retry, close) }) {
        Sentence(words, if (title == null) Type.label else Type.small, color = if (title == null) Kit.colors.text else Kit.colors.muted)
    }
}

/** Try Again when it may help; else Close, as nothing here reaches the computer. */
@Composable
private fun ProblemButton(retry: (() -> Unit)?, close: () -> Unit) {
    if (retry != null) KitButton("Try Again", retry) else KitButton("Close", close)
}

private val over = setOf(TransferPhase.DONE, TransferPhase.FAILED, TransferPhase.CANCELED)

/**
 * Transfers, docked at the bottom while any are listed: each with its
 * progress, speed and what happened, Cancel while it runs, Retry when it
 * failed, Share for a finished download.
 */
@Composable
private fun TransfersStrip(model: FilesModel) {
    val kit = Kit.colors
    val w = remember { filesWords("") }
    val shown = model.listed
    var unfolded by remember { mutableStateOf(true) }
    if (shown.isNotEmpty()) {
        val strip = Kit.continuous(Kit.radiusPanel)
        Column(
            Modifier
                .fillMaxWidth()
                .padding(start = Kit.s8, end = Kit.s8, bottom = Kit.s8)
                .background(kit.surface, strip)
                .border(Kit.border1, kit.border, strip)
                .padding(horizontal = Kit.s12, vertical = Kit.s8),
            verticalArrangement = Arrangement.spacedBy(Kit.s8),
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.CenterVertically) {
                KitText(w.transfers, Type.label)
                val running = shown.count { it.phase !in over }
                KitText(transfersSummary(running.toUInt()), Type.small, Modifier.weight(1f), color = kit.muted)
                if (shown.any { it.phase in over }) KitButton(w.clearFinished, { model.clearFinished() }, kind = ButtonKind.QUIET)
                IconButton(
                    if (unfolded) Icon.CHEVRON_DOWN else Icon.ARROW_UP, if (unfolded) w.foldTransfers else w.unfoldTransfers,
                    { unfolded = !unfolded },
                )
            }
            if (unfolded) for (t in shown.takeLast(4)) TransferRow(model, t)
        }
    }
    // A name that is already there: asked once, for each or for all.
    val asking = model.transfers.firstOrNull { it.clash != null }
    val clash = asking?.clash
    if (asking != null && clash != null) {
        val all = clash.count > 1u
        val said = clashWords(clash, model.home)
        com.paceremote.app.KitDialog(
            said[0], {}, dismissable = false,
            buttons = {
                KitButton(w.skip, { model.answer(asking.id, ClashChoice.SKIP, all) })
                KitButton(w.keepBoth, { model.answer(asking.id, ClashChoice.KEEP_BOTH, all) })
                if (!clash.mismatch) KitButton(w.replace, { model.answer(asking.id, ClashChoice.REPLACE, all) }, destructive = true)
            },
        ) {
            KitText(said[1], Type.body, color = kit.muted)
        }
    }
}

@Composable
private fun TransferRow(model: FilesModel, t: TransferInfo) {
    val kit = Kit.colors
    val words = t.line
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s4)) {
        Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.CenterVertically) {
            KitIcon(
                if (t.download) Icon.DOWNLOAD else Icon.UPLOAD, size = Kit.icon, color = kit.muted,
                modifier = Modifier.semantics { contentDescription = if (t.download) "Download" else "Upload" },
            )
            KitText(t.title, Type.label, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
            when (t.phase) {
                TransferPhase.FAILED, TransferPhase.CANCELED -> KitButton("Try Again", { model.retry(t.id) })
                TransferPhase.DONE -> if (t.download) model.saved(t)?.let { uri -> KitButton("Share", { model.share(listOf(uri)) }) }
                else -> KitButton("Cancel", { model.cancel(t.id) }, kind = ButtonKind.QUIET)
            }
        }
        if (t.phase !in over) {
            // The kit's progress: a 4 track on the sunken color, the accent along it.
            val share = if (t.total > 0u) (t.bytes.toDouble() / t.total.toDouble()).toFloat().coerceIn(0f, 1f) else 0f
            Box(
                Modifier
                    .fillMaxWidth()
                    .height(4.dp)
                    .background(kit.sunken, RoundedCornerShape(2.dp)),
            ) {
                Box(
                    Modifier
                        .fillMaxWidth(share)
                        .height(4.dp)
                        .background(if (t.phase == TransferPhase.RECONNECTING) kit.warning else kit.accent, RoundedCornerShape(2.dp)),
                )
            }
        }
        Sentence(words, Type.small, color = if (t.phase == TransferPhase.FAILED) kit.dangerText else kit.muted)
        for (note in t.notes) Sentence(note, Type.small)
    }
}
