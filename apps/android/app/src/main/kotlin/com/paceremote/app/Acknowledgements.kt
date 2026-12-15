package com.paceremote.app

import android.content.Context
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Settings, Acknowledgements: THIRD_PARTY_NOTICES.md, which
 * scripts/build-android.sh puts in the app's assets, shown as it is
 * written: its headings as headings, each license's text as paragraphs
 * that wrap at the screen's width, and the Markdown of its sentences
 * (links, code, bold) left out.
 */
@Composable
fun AcknowledgementsSheet(onClose: () -> Unit) {
    val context = LocalContext.current
    val blocks by produceState<List<NoticeBlock>?>(null) {
        value = withContext(Dispatchers.IO) { noticeBlocks(context) }
    }
    KitSheet(title = "Acknowledgements", leave = "Close", onLeave = onClose, scrolls = false) {
        val shown = blocks
        when {
            shown == null -> Loading("Reading the notices…")
            shown.isEmpty() -> Centered(Modifier.fillMaxSize()) { Sentence("This build carries no notices file.", Type.body) }
            else -> SelectionContainer {
                LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(Kit.s16)) {
                    itemsIndexed(shown) { _, block -> NoticeText(block) }
                }
            }
        }
    }
}

private enum class NoticeKind { TITLE, SECTION, HEADING, TEXT, ITEM, LICENSE }

private class NoticeBlock(val kind: NoticeKind, var text: String)

@Composable
private fun NoticeText(block: NoticeBlock) {
    val (style: TextStyle, top) = when (block.kind) {
        NoticeKind.TITLE -> Type.title to Kit.s4
        NoticeKind.SECTION -> Type.title to Kit.s32
        NoticeKind.HEADING -> Type.heading to Kit.s24
        NoticeKind.TEXT -> Type.body to Kit.s12
        NoticeKind.ITEM -> Type.small to Kit.s4
        NoticeKind.LICENSE -> Type.small to Kit.s12
    }
    val heading = block.kind == NoticeKind.TITLE || block.kind == NoticeKind.SECTION || block.kind == NoticeKind.HEADING
    KitText(
        block.text, style,
        Modifier
            .padding(top = top)
            .then(if (heading) Modifier.semantics { heading() } else Modifier),
        color = if (block.kind == NoticeKind.LICENSE) Kit.colors.muted else Kit.colors.text,
    )
}

private val link = Regex("""\[([^\]]+)]\([^)]*\)""")

/** Markdown's marks out of a sentence: links keep their words. */
private fun plain(line: String): String =
    link.replace(line) { it.groupValues[1] }.replace("**", "").replace("`", "")

/**
 * A license's text, written to be read at 70 or 80 columns, as paragraphs
 * that wrap at the phone's width instead.
 */
private fun reflow(text: String): String =
    text.trim().split(Regex("""\n\s*\n""")).joinToString("\n\n") { paragraph ->
        paragraph.lines().joinToString(" ") { it.trim() }
    }

private fun noticeBlocks(context: Context): List<NoticeBlock> {
    val text = try {
        context.assets.open("THIRD_PARTY_NOTICES.md").bufferedReader().use { it.readText() }
    } catch (_: java.io.IOException) {
        return emptyList()
    }
    val blocks = mutableListOf<NoticeBlock>()
    val paragraph = mutableListOf<String>()
    fun endParagraph() {
        if (paragraph.isNotEmpty()) blocks += NoticeBlock(NoticeKind.TEXT, paragraph.joinToString(" ") { plain(it) })
        paragraph.clear()
    }
    var license: StringBuilder? = null
    var comment = false
    for (line in text.lineSequence()) {
        val fenced = license
        when {
            fenced != null -> if (line.startsWith("~~~")) {
                blocks += NoticeBlock(NoticeKind.LICENSE, reflow(fenced.toString()))
                license = null
            } else {
                fenced.append(line).append('\n')
            }
            comment -> if (line.trimEnd().endsWith("-->")) comment = false
            line.startsWith("<!--") -> comment = !line.trimEnd().endsWith("-->")
            line.startsWith("~~~") -> { endParagraph(); license = StringBuilder() }
            line.startsWith("### ") -> { endParagraph(); blocks += NoticeBlock(NoticeKind.HEADING, plain(line.drop(4))) }
            line.startsWith("## ") -> { endParagraph(); blocks += NoticeBlock(NoticeKind.SECTION, plain(line.drop(3))) }
            line.startsWith("# ") -> { endParagraph(); blocks += NoticeBlock(NoticeKind.TITLE, plain(line.drop(2))) }
            line.isBlank() -> endParagraph()
            // A list's items, one to a line, and the lines that carry one on.
            line.startsWith("- ") -> { endParagraph(); blocks += NoticeBlock(NoticeKind.ITEM, "• " + plain(line.drop(2))) }
            line.startsWith("  ") && paragraph.isEmpty() && blocks.lastOrNull()?.kind == NoticeKind.ITEM ->
                blocks.last().text += " " + plain(line.trim())
            else -> paragraph += line.trim()
        }
    }
    endParagraph()
    return blocks
}
