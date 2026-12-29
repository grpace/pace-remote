package com.paceremote.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp

/** The app's places: the dock's on a phone, the sidebar's rows where there is room. */
enum class Place(val icon: Icon) {
    HOME(Icon.HOME), FLEET(Icon.FLEET), SETTINGS(Icon.SETTINGS);

    val label: String
        get() = when (this) {
            HOME -> places.home
            FLEET -> places.fleet
            SETTINGS -> places.settings
        }
}

/**
 * A phone's three places, floating over the page (brand/README.md,
 * "Dock"). Under it, down to the screen's edge, is the page's ground:
 * nothing scrolls between it and the gesture bar.
 */
@Composable
fun Dock(place: Place, pick: (Place) -> Unit, modifier: Modifier = Modifier, /** Its top in the window, which menus keep above. */ top: (Int) -> Unit) {
    val kit = Kit.colors
    val density = LocalDensity.current
    val bars = WindowInsets.systemBars.union(WindowInsets.displayCutout)
    val foot = Kit.dockFoot(with(density) { bars.getBottom(this).toDp() })
    val direction = LocalLayoutDirection.current
    val cut = with(density) { maxOf(bars.getLeft(this, direction), bars.getRight(this, direction)).toDp() }
    val shape = Kit.continuous(Kit.radiusDock)
    Box(
        modifier
            .fillMaxWidth()
            .background(Brush.verticalGradient(0f to kit.background.copy(alpha = 0f), 0.6f to kit.background, 1f to kit.background))
            // As the page is: a cutout on one side moves it in from both.
            .padding(horizontal = Tokens.Dock.sides.dp + cut)
            .padding(bottom = foot),
        contentAlignment = Alignment.Center,
    ) {
        // Its names grow with the system's text, up to a size that still
        // fits three across; the dock grows to hold them.
        CompositionLocalProvider(LocalDensity provides Density(density.density, density.fontScale.coerceAtMost(1.5f))) {
            Row(
                Modifier
                    // Never across the crease of a foldable held open as a book.
                    .keptOffCrease(margin = Tokens.Dock.sides.dp)
                    .widthIn(max = 420.dp)
                    .fillMaxWidth()
                    .onGloballyPositioned { top(it.boundsInWindow().top.toInt()) }
                    .then(if (kit.dark) Modifier else Modifier.shadow(12.dp, shape, ambientColor = Kit.floatShadow, spotColor = Kit.floatShadow))
                    // Opaque: a surface, never what scrolls showing through.
                    .background(kit.surface, shape)
                    .border(Kit.border1, if (kit.dark) kit.borderStrong else kit.border, shape)
                    .padding(Tokens.Dock.padding.dp),
            ) {
                for (each in Place.entries) DockPlace(each, each == place, Modifier.weight(1f)) { pick(each) }
            }
        }
    }
}

@Composable
private fun DockPlace(place: Place, on: Boolean, modifier: Modifier, pick: () -> Unit) {
    val kit = Kit.colors
    val color = if (on) kit.text else kit.muted
    val view = LocalView.current
    val corner = Kit.concentric(Kit.radiusDock, Tokens.Dock.padding.dp)
    val shape = Kit.continuous(corner)
    val source = remember { MutableInteractionSource() }
    val press = Kit.press(source)
    Column(
        modifier
            .heightIn(min = (Tokens.Dock.height - 2 * Tokens.Dock.padding).dp)
            .focusRing(source, corner)
            .sink(press)
            .clip(shape)
            .background(if (on) kit.quiet else kit.rowHover.copy(alpha = kit.rowHover.alpha * press))
            .clickable(source, indication = null, role = Role.Tab) {
                if (!on) Haptics.selection(view)
                pick()
            }
            // One name for a screen reader: the place's, said once.
            .clearAndSetSemantics {
                contentDescription = place.label
                role = Role.Tab
                selected = on
            }
            .padding(vertical = Kit.s4),
        verticalArrangement = Arrangement.spacedBy(Tokens.Dock.iconGap.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        KitIcon(place.icon, size = Kit.iconTouch, color = color)
        KitText(place.label, Type.dock, color = color, maxLines = 1)
    }
}
