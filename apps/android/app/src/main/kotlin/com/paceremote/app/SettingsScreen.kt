package com.paceremote.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.unit.dp
import uniffi.pace_client.FleetStatus
import uniffi.pace_client.FlowKind
import uniffi.pace_client.LampKind
import uniffi.pace_client.SessionSwitch
import uniffi.pace_client.adminUnlockWords
import uniffi.pace_client.fleetIdLarge
import uniffi.pace_client.groupedFleetId
import uniffi.pace_client.switchWords

@Composable
fun SettingsScreen(model: AppModel, workspace: Workspace) {
    val context = LocalContext.current
    val changed = { for (session in workspace.screens.values) session.settingsChanged() }
    Page(model, refreshes = false) {
        PageHeader(places.settings)
        SettingsGroup("Appearance") {
                SettingsRow("Theme") {
                    Select(Appearance.Theme.entries, Appearance.theme, { it.shown }, { Appearance.set(context, it) }, label = "Theme")
                }
                SettingsRow("Text Size", "System follows the Settings app's font size.") {
                    Select(Appearance.TextSize.entries, Appearance.textSize, { it.shown }, { Appearance.set(context, it) }, label = "Text Size")
                }
            }
            // What a session shares with the computer it opens.
            SettingsGroup("Sessions") {
                val clipboard = switchWords(SessionSwitch.ClipboardDefault)
                SettingsRow(clipboard.label, clipboard.hint) {
                    KitSwitch(Settings.shareClipboard, {
                        Settings.setShareClipboard(context, it)
                        changed()
                    }, clipboard.label)
                }
                SettingsRow(
                    "Keyboard Follows Text Fields",
                    "Opens the keyboard for text fields on the computer.",
                ) {
                    KitSwitch(Settings.keyboardFollows, { Settings.setKeyboardFollows(context, it) }, "Keyboard Follows Text Fields")
                }
                val rate = Settings.screenRate(context)
                SettingsRow(
                    "Picture",
                    uniffi.pace_client.pictureDefaultSays(Settings.picture, rate.toUInt()),
                ) {
                    val presets = remember(rate) { uniffi.pace_client.picturePresets(rate.toUInt()) }
                    Select(
                        presets.map { it.preset }, Settings.picture,
                        { preset -> presets.first { it.preset == preset }.name },
                        { Settings.set(context, it) }, label = "Picture",
                    )
                }
                SettingsRow(
                    "Video Codec",
                    "Automatic picks the best both devices decode.",
                ) {
                    val decoded = remember { com.paceremote.app.session.VideoDecoder.supportedCodecs() }
                    Select(
                        Settings.VideoCodecChoice.entries.filter { it.codec == null || it.codec in decoded },
                        Settings.videoCodec,
                        { it.shown },
                        { Settings.set(context, it) },
                        label = "Video Codec",
                    )
                }
                val pictures = switchWords(SessionSwitch.LastPictures)
                SettingsRow(pictures.label, pictures.hint) {
                    KitSwitch(model.keepsPictures, { model.keepPictures(it) }, pictures.label)
                }
                SettingsRow(
                    "Meta Key",
                    "What the Meta key presses on Linux and Windows.",
                ) {
                    Select(Settings.CommandKey.entries, Settings.commandKey, { it.shown }, {
                        Settings.set(context, it)
                        changed()
                    }, label = "Meta Key")
                }
                SettingsRow(
                    "On Metered Connections",
                    "Save Data starts the picture low and skips speed tests.",
                ) {
                    Select(Settings.DataSaving.entries, Settings.dataSaving, { it.shown }, {
                        Settings.set(context, it)
                        changed()
                    }, label = "On Metered Connections")
                }
            }
            SettingsGroup("Touch and Trackpad") {
                val pointerSetting = uniffi.pace_client.pointerSetting()
                SettingsRow(pointerSetting.label, pointerSetting.detail) {
                    Select(pointerSetting.choices.map { it.choice }, Settings.pointer, { choice ->
                        pointerSetting.choices.firstOrNull { it.choice == choice }?.name ?: ""
                    }, {
                        Settings.setPointer(context, it)
                        changed()
                    }, label = pointerSetting.label)
                }
                SettingsRow("Pointer Speed", "How far the pointer moves in trackpad mode.") {
                    Select(Settings.PointerSpeed.entries, Settings.pointerSpeed, { it.shown }, {
                        Settings.set(context, it)
                        changed()
                    }, label = "Pointer Speed")
                }
                SettingsRow(
                    "Natural Scrolling",
                    "Content follows your fingers, as on this ${ThisDevice.word}.",
                ) {
                    KitSwitch(Settings.naturalScrolling, {
                        Settings.setNaturalScrolling(context, it)
                        changed()
                    }, "Natural Scrolling")
                }
                SettingsRow("Tap-and-Drag", "In trackpad mode, tap, then touch and move to drag.") {
                    KitSwitch(Settings.tapAndDrag, {
                        Settings.setTapAndDrag(context, it)
                        changed()
                    }, "Tap-and-Drag")
                }
                SettingsRow("Three-Finger Drag", "In trackpad mode, drag with three fingers.") {
                    KitSwitch(Settings.threeFingerDrag, {
                        Settings.setThreeFingerDrag(context, it)
                        changed()
                    }, "Three-Finger Drag")
                }
            }
            SettingsGroup("Terminal") {
                val prefs = com.paceremote.app.terminal.TerminalPrefs
                val sizes = (prefs.sizes + prefs.fontSize).distinct().sorted()
                SettingsRow("Text Size", "A pinch on a terminal changes it too.") {
                    Select(sizes, prefs.fontSize, { "${it.toInt()} pt" }, { prefs.setFontSize(context, it) }, label = "Text Size")
                }
                SettingsRow("Scrollback", "Lines a terminal keeps to scroll back through.") {
                    val shown = java.text.NumberFormat.getIntegerInstance(java.util.Locale.US)
                    Select(prefs.lines, prefs.scrollback, { shown.format(it.toLong()) + " Lines" }, { prefs.setScrollback(context, it) }, label = "Scrollback")
                }
                SettingsRow("Flash on the Bell", "A program's bell flashes its terminal and taps.") {
                    KitSwitch(prefs.bell, { prefs.setBell(context, it) }, "Flash on the Bell")
                }
            }
            val fleet = model.fleet
            if (fleet is FleetStatus.Member) {
                var showFleetId by remember { mutableStateOf(false) }
                SettingsGroup("Fleet") {
                    Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
                        Column(verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                            KitText("Fleet ID", Type.label)
                            Sentence("The same on every device in it. Tap to view it large.", Type.small)
                        }
                        val wellShape = Kit.continuous(Kit.radiusControl)
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .clip(wellShape)
                                .background(Kit.colors.sunken, wellShape)
                                .border(Kit.border1, Kit.colors.border, wellShape)
                                .padding(start = Kit.s12, end = Kit.s4),
                            horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Row(
                                Modifier
                                    .weight(1f)
                                    .defaultMinSize(minHeight = Kit.control)
                                    .clickable(role = Role.Button) { showFleetId = true },
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                KitText(groupedFleetId(fleet.fleetId), Type.codeMedium, maxLines = 1)
                                KitIcon(Icon.FULL_SCREEN, size = Kit.icon, color = Kit.colors.muted)
                            }
                            Box(
                                Modifier
                                    .width(Kit.border1)
                                    .height(20.dp)
                                    .background(Kit.colors.border),
                            )
                            CopyButton(fleet.fleetId)
                        }
                    }
                }
                if (showFleetId) {
                    LargeCodeSheet(fleetIdLarge(fleet.fleetId)) { showFleetId = false }
                }
            }
            SettingsGroup("Reaching Your Computers") {
                val tailnetIp = model.device?.tailnetIpString()
                // As every setting: its name, state and button on one line,
                // what it does under them at the card's width.
                SettingsRow(
                    "Tailscale",
                    if (tailnetIp != null) "Connected at `$tailnetIp`." else "Reaches your computers from anywhere.",
                    status = {
                        Status(
                            if (tailnetIp != null) LampKind.LIVE else LampKind.IDLE,
                            if (tailnetIp != null) "Connected" else "Not Connected",
                        )
                    },
                ) {
                    KitButton(
                        if (tailnetIp != null) "Manage…" else "Set Up…",
                        { model.start(FlowKind.Tailscale) },
                        Modifier.widthIn(min = Kit.buttonMin),
                    )
                }
            }
            model.permissions?.let { summary ->
                SettingsGroup(summary.group) {
                    SettingsRow(
                        summary.title,
                        summary.text,
                        status = { Status(summary.lamp, summary.word) },
                    ) {
                        KitButton(
                            summary.button,
                            { model.start(FlowKind.SystemPermissions(false)) },
                            Modifier.widthIn(min = Kit.buttonMin),
                        )
                    }
                }
            }
            // Only an admin device unlocks anything: a viewing device has
            // nothing here to set.
            // The words every platform's Settings has.
            val unlock = adminUnlockWords(model.adminUnlockMinutes?.toUInt(), true)
            if (model.managed?.manages == true) SettingsGroup("Security") {
                SettingsRow(unlock.setting, unlock.settingHelp) {
                    Select(
                        Settings.AdminUnlockWindow.entries,
                        Settings.adminUnlock,
                        { it.shown },
                        {
                            Settings.set(context, it)
                            if (it == Settings.AdminUnlockWindow.ASK_EVERY_TIME) {
                                model.lockAdmin()
                            } else {
                                model.refreshAdminUnlock()
                            }
                        },
                        label = unlock.setting,
                    )
                }
                if (model.adminUnlocked) {
                    SettingsRow(unlock.now, unlock.nowDetail) {
                        KitButton(unlock.lockNow, { model.lockAdmin() }, Modifier.widthIn(min = Kit.buttonMin))
                    }
                }
            }
            SettingsGroup("About") {
                Wordmark(20.dp)
                SettingsRow("Version") { KitText(BuildConfig.VERSION_NAME, Type.code, color = Kit.colors.muted) }
                var notices by remember { mutableStateOf(false) }
                SettingsRow("Acknowledgements", "The open source software Pace Remote is built on.") {
                    KitButton("View", { notices = true }, Modifier.widthIn(min = Kit.buttonMin))
                }
                if (notices) AcknowledgementsSheet { notices = false }
                if (model.keyStorage.isNotEmpty()) Sentence(model.keyStorage, Type.small)
            }
        }
}


