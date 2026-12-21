package com.paceremote.app.session

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.paceremote.app.CopyForAi
import com.paceremote.app.Divider
import com.paceremote.app.Icon
import com.paceremote.app.Kit
import com.paceremote.app.KitIcon
import com.paceremote.app.KitSwitch
import com.paceremote.app.KitText
import com.paceremote.app.Type
import uniffi.pace_client.PicturePreset
import uniffi.pace_client.PresetInfo
import uniffi.pace_client.SessionWords
import uniffi.pace_client.Statistics

/**
 * What a computer's picture favors, in the open Session Bar's panel
 * (brand/README.md, "Session Bar"): the core's presets (`picture_presets`),
 * each with its sentence whole under its name, wrapping, the chosen one
 * checked; while the touch controller is up, its layout's editing after a
 * divider. A choice of one among a few described options is rows a finger
 * reads before it taps, so each says what it does.
 */
@Composable
fun PictureMenu(
    words: SessionWords,
    presets: List<PresetInfo>,
    chosen: PicturePreset,
    /** The touch controller is up, so its layout can be edited. */
    editLayout: Boolean,
    /** A guest's choice is for this visit: nothing is kept. */
    guest: Boolean,
    choose: (PresetInfo) -> Unit,
    edit: () -> Unit,
) {
    val kit = Kit.colors
    Column(Modifier.fillMaxWidth()) {
        KitText(
            words.pictureHeading, Type.label,
            Modifier
                .padding(start = Kit.s8, end = Kit.s8, top = Kit.s8, bottom = Kit.s4)
                .semantics { heading() },
        )
        if (!guest) KitText(words.pictureHint, Type.small, Modifier.padding(start = Kit.s8, end = Kit.s8, bottom = Kit.s4), color = kit.muted)
        for (info in presets) {
            PresetRow(info.name, info.says, info.preset == chosen) { choose(info) }
        }
        if (editLayout) {
            Divider(Modifier.padding(vertical = Kit.s4))
            PresetRow(words.editLayout, words.editLayoutHint, chosen = false, action = edit)
        }
    }
}

@Composable
private fun PresetRow(name: String, says: String, chosen: Boolean, action: () -> Unit) {
    val kit = Kit.colors
    Row(
        Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = Kit.control)
            .clip(Kit.continuous(Kit.concentric(Kit.radiusCard, Kit.s4)))
            .clickable(onClick = action)
            .padding(horizontal = Kit.s8, vertical = Kit.s8)
            // Read once, as its name and what it does.
            .clearAndSetSemantics {
                contentDescription = "$name. $says"
                selected = chosen
            },
        horizontalArrangement = Arrangement.spacedBy(Kit.s8),
        verticalAlignment = Alignment.Top,
    ) {
        // The check's column stays clear, so the names line up.
        Box(Modifier.width(Kit.icon).height(20.dp), contentAlignment = Alignment.Center) {
            if (chosen) KitIcon(Icon.CHECK, size = Kit.icon, color = kit.accentText)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
            KitText(name, Type.label, color = if (chosen) kit.accentText else kit.text)
            KitText(says, Type.small, color = kit.muted)
        }
    }
}

/**
 * How the session goes, in the open Session Bar's panel (brand/README.md,
 * "Statistics"): the core's facts, one to a line, then Keep in View, which
 * leaves the one line that matters over the picture, and Copy for AI.
 */
@Composable
fun StatisticsPanel(words: SessionWords, statistics: Statistics, kept: Boolean, keep: (Boolean) -> Unit, forAi: () -> String) {
    val kit = Kit.colors
    Column(Modifier.fillMaxWidth().padding(Kit.s8), verticalArrangement = Arrangement.spacedBy(Kit.s4)) {
        for (fact in statistics.facts) {
            Row(
                Modifier.fillMaxWidth().semantics(mergeDescendants = true) {},
                horizontalArrangement = Arrangement.spacedBy(Kit.s12),
            ) {
                KitText(fact.name, Type.small, color = kit.muted)
                Box(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
                    KitText(fact.value, if (fact.number) Type.code else Type.small)
                }
            }
        }
        for (note in statistics.notes) KitText(note, Type.small, color = kit.muted)
        Divider(Modifier.padding(vertical = Kit.s4))
        Row(
            Modifier.fillMaxWidth().defaultMinSize(minHeight = Kit.control),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            KitText(words.keepStatistics, Type.label, Modifier.weight(1f))
            KitSwitch(kept, keep, words.keepStatistics)
        }
        CopyForAi(text = forAi)
    }
}

/** Statistics' one line over the picture, while Keep in View is on. It takes no touch. */
@Composable
fun KeptStatistics(line: String, modifier: Modifier = Modifier) {
    val kit = Kit.colors
    KitText(
        line, Type.code,
        modifier
            .padding(Kit.s8)
            .background(kit.surface.copy(alpha = 0.85f), Kit.continuous(Kit.radiusKey))
            .padding(horizontal = Kit.s8, vertical = Kit.s4)
            .clearAndSetSemantics {},
        maxLines = 1,
    )
}
