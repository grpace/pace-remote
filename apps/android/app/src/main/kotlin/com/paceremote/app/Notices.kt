package com.paceremote.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Box
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import uniffi.pace_client.noticeReleaseMs
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.pace_client.FlowEntry
import uniffi.pace_client.KitNotice
import uniffi.pace_client.LampKind
import uniffi.pace_client.LockChip
import uniffi.pace_client.Tone

// Notices (brand/README.md, "Notice and Banner"), the same on every
// platform: how long each stays is the shared core's (`KitNotice.ms`,
// `noticeMs`); at most three show, the newest nearest the screen's edge; a
// finger on one holds it, a tap puts it away, and one with a key takes the
// place of the one before it. They float over the page and never move it.

/** The notices showing now, and their times. */
class NoticeBoard(private val scope: CoroutineScope) {
    /** One notice showing; `leaving` while it fades out. */
    class Shown(val notice: KitNotice, val id: Long = System.nanoTime()) {
        var leaving by mutableStateOf(false)
    }

    val shown = mutableStateListOf<Shown>()
    private val timers = mutableMapOf<Long, Job>()

    /** Shows [notice]: in the place of one with its key, else newest. */
    fun show(notice: KitNotice) {
        if (notice.key.isNotEmpty()) shown.filter { it.notice.key == notice.key }.forEach { remove(it.id) }
        val item = Shown(notice)
        shown.add(item)
        start(item, notice.ms.toLong())
        // A fourth sends the oldest timed one on.
        val staying = shown.filter { !it.leaving }
        if (staying.size > AT_ONCE) staying.firstOrNull { it.notice.ms > 0u }?.let { remove(it.id) }
    }

    /** Takes back the notice with this key, if it still shows. */
    fun withdraw(key: String) = shown.filter { it.notice.key == key }.forEach { remove(it.id) }

    /** A tap: read, gone. */
    fun dismiss(id: Long) = remove(id)

    /** A finger on it: it stays while held, and has the shared moment after it is let go. */
    fun hold(id: Long, on: Boolean) {
        val item = shown.firstOrNull { it.id == id && !it.leaving } ?: return
        if (item.notice.ms == 0u) return
        if (on) timers.remove(id)?.cancel() else start(item, noticeReleaseMs().toLong())
    }

    private fun start(item: Shown, ms: Long) {
        timers.remove(item.id)?.cancel()
        if (item.notice.ms == 0u) return
        timers[item.id] = scope.launch {
            delay(ms)
            remove(item.id)
        }
    }

    /** It fades where it is (the kit's leave), then goes from the list. */
    private fun remove(id: Long) {
        timers.remove(id)?.cancel()
        val item = shown.firstOrNull { it.id == id } ?: return
        if (item.leaving) return
        item.leaving = true
        scope.launch {
            delay(Kit.motionLeave.toLong() + Kit.motionState.toLong())
            shown.removeAll { it.id == id }
        }
    }

    companion object {
        /** The most shown at once. */
        const val AT_ONCE = 3
    }
}

/** A notice's mark: the green lamp only for something live because of it, amber for attention, else the quiet check. */
val Tone.noticeLamp: LampKind?
    get() = when (this) {
        Tone.LIVE -> LampKind.LIVE
        Tone.WARNING, Tone.DANGER -> LampKind.WARNING
        Tone.GOOD, Tone.WORKING -> null
    }

/** The notices, newest nearest the edge they float from: at the top on a phone, at the foot where there is room. */
@Composable
fun NoticeStack(board: NoticeBoard, fromTop: Boolean, modifier: Modifier = Modifier, perform: (FlowEntry) -> Unit = {}) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(Tokens.Notice.stackGap.dp)) {
        val items = if (fromTop) board.shown.reversed() else board.shown.toList()
        for (item in items) key(item.id) {
            val n = item.notice
            // It arrives from its edge and fades where it is as it leaves
            // (brand/README.md, "Motion").
            val state = remember { MutableTransitionState(false) }
            state.targetState = !item.leaving
            AnimatedVisibility(state, enter = Kit.arrive(if (fromTop) Edge.TOP else Edge.BOTTOM), exit = Kit.leave()) {
                Notice(
                    NoticeWords(n.title, n.detail.ifEmpty { null }, n.action?.label, n.tone.noticeLamp, item.id, working = n.tone == Tone.WORKING),
                    Modifier.pointerInput(item.id) {
                        // Held, it stays and has a moment after it is let
                        // go; a tap puts it away.
                        awaitEachGesture {
                            val down = awaitFirstDown(requireUnconsumed = false)
                            board.hold(item.id, true)
                            val up = waitForUpOrCancellation()
                            val held = (up?.uptimeMillis ?: down.uptimeMillis) - down.uptimeMillis
                            if (up != null && held < viewConfiguration.longPressTimeoutMillis) {
                                board.dismiss(item.id)
                            } else {
                                board.hold(item.id, false)
                            }
                        }
                    },
                    quietMark = true,
                    perform = n.action?.let { entry ->
                        {
                            board.dismiss(item.id)
                            perform(entry)
                        }
                    },
                    dismiss = { board.dismiss(item.id) },
                )
            }
        }
    }
}

/**
 * The admin lock chip at the Fleet page's head (brand/README.md, "Lock
 * Chip"), as the core words it (`adminLockChip`): a pill with the padlock
 * and its words. A tap opens what it means, with `press` there to do it.
 */
@Composable
fun LockChipView(chip: LockChip, onPress: () -> Unit) {
    val kit = Kit.colors
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier
                .defaultMinSize(minHeight = Kit.chip)
                .clip(CircleShape)
                .background(kit.surface, CircleShape)
                .border(Kit.border1, kit.border, CircleShape)
                .clickable(role = Role.Button, onClickLabel = "Explain") { open = true }
                .semantics { contentDescription = "${chip.label}. ${chip.help}" }
                .padding(horizontal = Kit.s12),
            horizontalArrangement = Arrangement.spacedBy(Kit.s8),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            KitIcon(if (chip.locked) Icon.LOCK else Icon.UNLOCK, size = Kit.icon, color = kit.muted)
            KitText(chip.label, Type.status, maxLines = 1)
        }
        if (open) {
            KitPopover({ open = false }, maxWidth = 300.dp) {
                Column(Modifier.padding(Kit.s12), verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                    KitText(chip.title, Type.label, Modifier.semantics { heading() })
                    Sentence(chip.help, Type.small, color = kit.muted)
                    if (chip.press.isNotEmpty()) {
                        KitButton(
                            chip.press,
                            {
                                open = false
                                onPress()
                            },
                            Modifier.padding(top = Kit.s8),
                        )
                    }
                }
            }
        }
    }
}
