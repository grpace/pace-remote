package com.paceremote.app.session

import android.content.ClipData
import android.content.ClipDescription
import android.content.Context
import android.net.Uri
import android.view.View
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import com.paceremote.app.Kit
import com.paceremote.app.KitText
import com.paceremote.app.Type
import java.io.File
import kotlin.concurrent.thread
import uniffi.pace_client.DraggedItem
import uniffi.pace_client.Session

/**
 * Files dragged to the edge of a computer's picture, offered to be lifted
 * into the app beside this one on a tablet or foldable. A phone shows one
 * app at a time and has nowhere to drop, so only a large screen asks.
 *
 * A drag between apps carries content URIs, which must name files that
 * exist, so the files come here first; a folder cannot be lent that way
 * and is said to stay behind.
 */
data class DragChip(
    val title: String,
    val detail: String,
    val uris: List<Uri> = emptyList(),
) {
    companion object {
        /** Starts fetching; `update` hears the chip as it changes, on the main thread. */
        fun fetch(
            context: Context,
            session: Session,
            serial: ULong,
            items: List<DraggedItem>,
            update: (DragChip?) -> Unit,
        ): DragChip {
            val title = items.singleOrNull()?.name ?: "${items.size} Items"
            val main = android.os.Handler(android.os.Looper.getMainLooper())
            thread(name = "drag-fetch") {
                val folder = File(context.cacheDir, "downloads/dragged-${System.nanoTime()}").apply { mkdirs() }
                val uris = mutableListOf<Uri>()
                var why: String? = null
                items.forEachIndexed { index, item ->
                    if (item.folder) {
                        why = "Folders stay on the computer: Browse Files brings them here."
                    } else {
                        val fetched = session.dragFetch(serial, index.toUInt(), folder.path)
                        val path = fetched.path
                        if (path != null) {
                            uris += FileProvider.getUriForFile(context, "${context.packageName}.files", File(path))
                        } else {
                            why = fetched.error ?: "It didn't arrive."
                        }
                    }
                }
                main.post {
                    update(
                        if (uris.isEmpty()) {
                            DragChip(title, why ?: "Nothing came.")
                        } else {
                            DragChip(title, why ?: "Hold and drag into the app beside this one.", uris)
                        },
                    )
                }
            }
            return DragChip(title, "Bringing it here…")
        }
    }
}

@Composable
fun DragChipView(chip: DragChip, modifier: Modifier = Modifier, done: () -> Unit) {
    val view = LocalView.current
    val shape = Kit.continuous(Kit.radiusPanel)
    Column(
        modifier
            .widthIn(max = 320.dp)
            .background(Kit.colors.surface, shape)
            .border(Kit.border1, Kit.colors.borderStrong, shape)
            .pointerInput(chip) {
                detectTapGestures(
                    onTap = { if (chip.uris.isEmpty()) done() },
                    onLongPress = { if (startDrag(view, chip)) done() },
                )
            }
            .padding(12.dp)
            .semantics { contentDescription = "${chip.title}, from the computer. ${chip.detail}" },
    ) {
        KitText(chip.title, Type.label, maxLines = 1)
        KitText(chip.detail, Type.small, color = Kit.colors.muted)
    }
}

/** Starts a drag between apps, with read access to the files it carries. */
private fun startDrag(view: View, chip: DragChip): Boolean {
    val first = chip.uris.firstOrNull() ?: return false
    val description = ClipDescription(chip.title, arrayOf(ClipDescription.MIMETYPE_UNKNOWN))
    val clip = ClipData(description, ClipData.Item(first))
    chip.uris.drop(1).forEach { clip.addItem(ClipData.Item(it)) }
    return view.startDragAndDrop(
        clip,
        View.DragShadowBuilder(view),
        null,
        View.DRAG_FLAG_GLOBAL or View.DRAG_FLAG_GLOBAL_URI_READ,
    )
}
