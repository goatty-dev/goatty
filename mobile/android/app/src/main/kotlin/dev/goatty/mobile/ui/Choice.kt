package dev.goatty.mobile.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.R
import dev.goatty.mobile.ui.terminal.Bottom

/** One of several things to choose from. */
class Option<out T>(val value: T, val label: String, val detail: String? = null, @param:DrawableRes val icon: Int? = null)

/** A row that shows what's chosen, and lets it be changed. */
@Composable
fun <T> ChoiceRow(title: String, options: List<Option<T>>, chosen: T, @DrawableRes icon: Int? = null, onPick: (T) -> Unit) {
    var open by remember { mutableStateOf(false) }
    // Or the keyboard comes back over it once something is chosen.
    val focus = LocalFocusManager.current
    Box {
        Item(title, options.find { it.value == chosen }?.label, icon, onClick = { focus.clearFocus(); open = true }, trailing = {
            Glyph(R.drawable.ic_chevrons_up_down, null, 16.dp, goatty.faint.c, Modifier.padding(end = 6.dp))
        })
        if (open) Choice(title, options, chosen, { open = false }, anchored = true, onPick)
    }
}

/**
 * One of several, in a sheet on a phone. Where there's room it's a menu at the
 * row it belongs to, if it's called next to it ([anchored]).
 */
@Composable
fun <T> Choice(title: String, options: List<Option<T>>, chosen: T?, onDismiss: () -> Unit, anchored: Boolean = false, onPick: (T) -> Unit) {
    val rows: @Composable ColumnScope.((T) -> Unit) -> Unit = { pick ->
        for (o in options) {
            val on = o.value == chosen
            val seen = remember { BringIntoViewRequester() }
            // Of a long list the part with the current one.
            if (on) LaunchedEffect(Unit) { seen.bringIntoView() }
            Box(Modifier.bringIntoViewRequester(seen)) { ChoiceItem(o.label, o.detail, on, o.icon) { pick(o.value) } }
        }
    }
    if (anchored && LocalWindow.current.wide) {
        Menu(true, onDismiss) {
            rows {
                onPick(it)
                onDismiss()
            }
        }
        return
    }
    Bottom(onDismiss) { leave ->
        SheetTitle(title)
        Group(Modifier.padding(horizontal = 12.dp).selectableGroup()) {
            rows {
                onPick(it)
                leave(onDismiss)
            }
        }
    }
}

@Composable
fun SheetTitle(text: String) =
    Text(text, Modifier.padding(start = 20.dp, end = 20.dp, bottom = 12.dp).semantics { heading() }, goatty.text.c, style = MaterialTheme.typography.titleLarge)

/** What a button with more behind it opens, next to that button. */
@Composable
fun Menu(open: Boolean, onDismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) = DropdownMenu(
    open, onDismiss, offset = DpOffset(0.dp, 4.dp), shape = MaterialTheme.shapes.large, containerColor = goatty.menu.c, shadowElevation = 8.dp,
) { NoGroup { Column(Modifier.widthIn(min = 220.dp, max = 400.dp).padding(horizontal = 6.dp), content = content) } }

@Composable
fun MenuItem(text: String, @DrawableRes icon: Int?, danger: Boolean = false, enabled: Boolean = true, lines: Int = 1, onClick: () -> Unit) {
    val color = if (!enabled) goatty.faint.c else if (danger) goatty.dangerTone.text.c else goatty.text.c
    Row(
        Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).clickable(enabled, onClick = onClick).semantics { role = Role.Button }.heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 8.dp),
        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
    ) {
        if (icon != null) Glyph(icon, null, 18.dp, if (danger) color else goatty.muted.c)
        Text(text, color = color, style = MaterialTheme.typography.bodyLarge, maxLines = lines, overflow = TextOverflow.Ellipsis)
    }
}
