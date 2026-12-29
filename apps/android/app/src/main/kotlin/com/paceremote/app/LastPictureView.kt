package com.paceremote.app

import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.animation.Crossfade
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.pace_client.ComputerCard
import uniffi.pace_client.DeviceKind
import uniffi.pace_client.LastPicture
import uniffi.pace_client.coast

/**
 * The computers' last pictures as bitmaps, read off the main thread and
 * kept by when each was written, so a page drawn again shows them at once.
 */
private object LastPictures {
    /** A few cards at full size and every computer's small one. */
    private const val MOST_BYTES = 24 * 1024 * 1024

    private val held = object : LruCache<String, ImageBitmap>(MOST_BYTES) {
        override fun sizeOf(key: String, value: ImageBitmap) = value.width * value.height * 4
    }

    /** The place's width as a power of two of the picture's, so near sizes share one bitmap. */
    private fun half(px: Int): Int {
        var times = 1
        while (times < 8 && WIDEST / (times * 2) >= px) times *= 2
        return times
    }

    private fun key(picture: LastPicture, half: Int) = "${picture.path}@${picture.taken}/$half"

    fun held(picture: LastPicture, px: Int): ImageBitmap? = held.get(key(picture, half(px)))

    suspend fun read(picture: LastPicture, px: Int): ImageBitmap? {
        val half = half(px)
        val key = key(picture, half)
        held.get(key)?.let { return it }
        return withContext(Dispatchers.IO) {
            runCatching {
                BitmapFactory.decodeFile(picture.path, BitmapFactory.Options().apply { inSampleSize = half })?.asImageBitmap()
            }.getOrNull()?.also { held.put(key, it) }
        }
    }

    /** The widest the core keeps one (`pace_client::pictures`). */
    private const val WIDEST = 960
}

/**
 * What a computer's screen last showed (brand/README.md, "Last Picture"),
 * cut to its place from the bottom; `without` one, the device drawn by
 * its kind on `ground`. A newer one crossfades in the old one's place. A
 * screen reader hears the card's words and nothing of this.
 */
@Composable
fun LastPictureView(
    picture: LastPicture?,
    kind: DeviceKind,
    shape: Shape,
    /** About how wide its place is: what it is read at. */
    wide: Dp,
    glyph: Dp,
    modifier: Modifier = Modifier,
    ground: Color = Kit.colors.quiet,
    /** What stands in for a picture there is none of. */
    without: @Composable () -> Unit = {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { KitIcon(kind.icon, size = glyph, color = Kit.colors.muted) }
    },
) {
    val kit = Kit.colors
    val px = with(LocalDensity.current) { wide.roundToPx() }
    var shown by remember { mutableStateOf(picture?.let { LastPictures.held(it, px) }) }
    // Being read for the first time, the place stays empty: the drawing
    // would only flash.
    var reading by remember { mutableStateOf(picture != null && shown == null) }
    LaunchedEffect(picture, px) {
        shown = picture?.let { LastPictures.read(it, px) }
        reading = false
    }
    Box(
        modifier
            .clip(shape)
            .background(ground)
            .clearAndSetSemantics {},
        contentAlignment = Alignment.Center,
    ) {
        Crossfade(shown, Modifier.fillMaxSize(), animationSpec = Kit.motion(MotionKind.STATE), label = "last picture") { bitmap ->
            if (bitmap != null) {
                Image(
                    bitmap, contentDescription = null,
                    modifier = Modifier
                        .fillMaxSize()
                        .border(Kit.border1, kit.pictureEdge, shape),
                    alignment = Alignment.TopCenter,
                    contentScale = ContentScale.Crop,
                    filterQuality = FilterQuality.Medium,
                )
            } else if (!reading) {
                without()
            }
        }
    }
}

/**
 * A computer's place on a card: its last picture, or its piece of the
 * coast with the computer drawn in the near land, `setIn` from the
 * picture's left and foot (brand/README.md, "Last Picture").
 */
@Composable
fun CardPicture(card: ComputerCard, shape: Shape, wide: Dp, glyph: Dp, setIn: Dp, modifier: Modifier = Modifier) {
    LastPictureView(card.picture, card.kind, shape, wide, glyph, modifier) {
        Box(Modifier.fillMaxSize().coast(card.name, Kit.colors.dark).border(Kit.border1, Kit.colors.pictureEdge, shape)) {
            // The drawing's lines start an eighth into its square.
            val inset = (setIn - glyph / 8).coerceAtLeast(0.dp)
            KitIcon(card.kind.icon, Modifier.align(Alignment.BottomStart).padding(start = inset, bottom = inset), size = glyph, color = Kit.colors.muted)
        }
    }
}

/** The coast of the computer called `name`, its shapes made once for a size and drawn from then on. */
private fun Modifier.coast(name: String, dark: Boolean) = drawWithCache {
    val shapes = if (size.minDimension <= 0f) {
        emptyList()
    } else {
        coast(name, size.width / size.height).map { shape ->
            val path = Path().apply {
                for (i in shape.points.indices step 2) {
                    val x = shape.points[i] * size.width
                    val y = shape.points[i + 1] * size.height
                    if (i == 0) moveTo(x, y) else lineTo(x, y)
                }
                close()
            }
            path to coastColor(shape.fill, dark)
        }
    }
    onDrawBehind { for ((path, color) in shapes) drawPath(path, color) }
}

/** What to draw a device as. */
val DeviceKind.icon: Icon
    get() = when (this) {
        DeviceKind.DESKTOP -> Icon.DESKTOP
        DeviceKind.LAPTOP -> Icon.LAPTOP
        DeviceKind.SERVER -> Icon.SERVER
        DeviceKind.PHONE -> Icon.PHONE
        DeviceKind.TABLET -> Icon.TABLET
    }

/** A device's picture in a row: the Fleet table's and the sidebar's (tokens.json "sidebar.thumb"). */
@Composable
fun RowPicture(picture: LastPicture?, kind: DeviceKind, corner: Dp, ground: Color = Kit.colors.quiet) {
    val (w, h) = Tokens.Sidebar.thumb.let { it[0].dp to it[1].dp }
    LastPictureView(
        picture, kind, Kit.continuous(corner), w, Kit.iconTouch,
        Modifier.size(w, h), ground,
    )
}
