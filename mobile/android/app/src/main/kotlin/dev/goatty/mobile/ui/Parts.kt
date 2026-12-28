package dev.goatty.mobile.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.KeyboardActionHandler
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.platform.LocalAutofillManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.editableText
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Tone
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.drop

@Composable
fun Glyph(@DrawableRes icon: Int, label: String? = null, size: Dp = 20.dp, tint: Color = goatty.muted.c, modifier: Modifier = Modifier) {
    Icon(painterResource(icon), label, modifier.size(size), tint)
}

@Composable
fun IconAction(@DrawableRes icon: Int, label: String, tint: Color = goatty.muted.c, enabled: Boolean = true, onClick: () -> Unit) {
    IconButton(onClick, enabled = enabled) { Glyph(icon, label, 22.dp, if (enabled) tint else goatty.faint.c) }
}

// ---- pages ----

/** The space between a page's edge and what's on it. */
private val EDGE = 16.dp

/** Under the last row of a list that goes on to the edge of the screen. */
@Composable
fun below(more: Dp) = PaddingValues(bottom = more + WindowInsets.safeDrawing.asPaddingValues().calculateBottomPadding())

/**
 * A screen with a title, scrolling as a whole. [big]: one of the places in the
 * navigation bar, with a large title or [brand] instead of a way back.
 */
@Composable
fun Page(
    title: String,
    onBack: (() -> Unit)? = null,
    big: Boolean = false,
    /** Goes before the title. */
    sign: (@Composable () -> Unit)? = null,
    brand: (@Composable () -> Unit)? = null,
    actions: @Composable RowScope.() -> Unit = {},
    bottom: (@Composable () -> Unit)? = null,
    /** Stays in place above what scrolls. */
    top: (@Composable () -> Unit)? = null,
    scroll: Boolean = true,
    /** Its own list goes on to the edge of the screen, with [below] under its last row. */
    list: Boolean = false,
    content: @Composable ColumnScope.() -> Unit,
) {
    val back = onBack.takeIf { !LocalBeside.current }
    // On a phone on its side the title scrolls away, and what's below the page is beside it.
    val low = LocalWindow.current.low
    val head: @Composable () -> Unit = {
        Row(
            Modifier.fillMaxWidth().heightIn(min = if (big && !low) 68.dp else 56.dp).padding(start = if (back != null) 4.dp else EDGE + 4.dp, end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (back != null) IconAction(R.drawable.ic_arrow_left, "Back", goatty.text.c, onClick = back)
            if (brand != null) {
                brand()
                Spacer(Modifier.weight(1f))
            } else {
                if (sign != null) {
                    sign()
                    Spacer(Modifier.width(8.dp))
                }
                Text(
                    title, Modifier.weight(1f).padding(horizontal = if (back != null) 4.dp else 0.dp).semantics { heading() },
                    goatty.text.c, style = if (big) MaterialTheme.typography.headlineLarge else MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
            actions()
        }
    }
    val away = low && scroll
    Column(Modifier.fillMaxSize().background(goatty.bg.c).windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal + WindowInsetsSides.Top))) {
        // The title stands over what it's the title of.
        if (!away) Box(Modifier.fillMaxWidth(), Alignment.Center) { Box(Modifier.widthIn(max = 640.dp)) { head() } }
        if (top != null && !away) {
            Box(Modifier.fillMaxWidth().padding(EDGE, 4.dp, EDGE, 8.dp), Alignment.Center) { Box(Modifier.widthIn(max = 640.dp - EDGE * 2).fillMaxWidth()) { top() } }
        }
        val below = bottom != null && !low
        Row(Modifier.weight(1f).fillMaxWidth(), Arrangement.Center) {
            // As wide as with buttons beside it, so that nothing moves sideways from page to page.
            val base = Modifier.widthIn(max = if (low && bottom == null) 900.dp else 640.dp).weight(1f, fill = false).fillMaxWidth()
            Column(
                (if (scroll) base.verticalScroll(rememberScrollState()) else base)
                    .windowInsetsPadding(WindowInsets.safeDrawing.only(if (below) WindowInsetsSides.Horizontal else if (list) WindowInsetsSides.Top else WindowInsetsSides.Bottom)),
            ) {
                if (away) head()
                Column(Modifier.padding(horizontal = EDGE), Arrangement.spacedBy(12.dp)) {
                    if (away && top != null) top()
                    content()
                    if (!list) Spacer(Modifier.height(20.dp))
                }
            }
            if (bottom != null && low) {
                Box(Modifier.width(260.dp).fillMaxHeight().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)).padding(end = EDGE, top = 10.dp, bottom = 10.dp), Alignment.BottomCenter) { bottom() }
            }
        }
        if (bottom != null && below) {
            Box(
                Modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)).padding(EDGE, 10.dp),
                contentAlignment = Alignment.Center,
            ) { Box(Modifier.widthIn(max = 640.dp - EDGE * 2).fillMaxWidth()) { bottom() } }
        }
    }
}

/** The page lies next to the list it was picked from: there's no way back to show. */
val LocalBeside = staticCompositionLocalOf { false }

/** What the group below it is about. */
@Composable
fun SectionTitle(text: String, modifier: Modifier = Modifier) {
    Text(text, modifier.padding(start = 4.dp, top = 14.dp).semantics { heading() }, goatty.muted.c, style = MaterialTheme.typography.titleSmall)
}

/** With a button for the group on the same line. */
@Composable
fun SectionTitle(text: String, action: @Composable RowScope.() -> Unit) {
    Row(Modifier.fillMaxWidth().padding(start = 4.dp, top = 4.dp).heightIn(min = 40.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(text, Modifier.weight(1f).semantics { heading() }, goatty.muted.c, style = MaterialTheme.typography.titleSmall)
        action()
    }
}

// ---- groups of rows ----

/** Rows draw their own background while they're in a [Group]. */
private val LocalInGroup = staticCompositionLocalOf { false }

/**
 * Rows that belong together. A small gap separates them, the same between all
 * of them, so nobody has to think of lines.
 */
@Composable
fun Group(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Column(modifier.fillMaxWidth().clip(MaterialTheme.shapes.large), Arrangement.spacedBy(2.dp)) {
        CompositionLocalProvider(LocalInGroup provides true) { content() }
    }
}

/** One row of a group whose other rows are drawn on their own, as in a long list. */
@Composable
fun GroupPart(first: Boolean, last: Boolean, content: @Composable () -> Unit) {
    val (top, bottom) = (if (first) 18.dp else 4.dp) to (if (last) 18.dp else 4.dp)
    Box(Modifier.fillMaxWidth().clip(RoundedCornerShape(top, top, bottom, bottom))) { CompositionLocalProvider(LocalInGroup provides true, content = content) }
}

/** Dialogs, sheets and menus opened from a row aren't part of its group. */
@Composable
fun NoGroup(content: @Composable () -> Unit) = CompositionLocalProvider(LocalInGroup provides false, content = content)

/** The background of a row in a [Group]. Before `clickable`, so that touches show on it. */
@Composable
fun Modifier.tile(on: Boolean = false): Modifier =
    if (LocalInGroup.current) clip(RoundedCornerShape(4.dp)).background(if (on) goatty.accentSoft.c.compositeOver(goatty.card.c) else goatty.card.c) else this

/** An icon on a small plate, which gives a list of places a firm left edge. */
@Composable
fun IconTile(@DrawableRes icon: Int, tint: Color = goatty.text.c, size: Dp = 38.dp, back: Color = goatty.control.c, badge: Color? = null) {
    Box(Modifier.size(size)) {
        Box(Modifier.fillMaxSize().background(back, RoundedCornerShape(size * 0.3f)), Alignment.Center) { Glyph(icon, null, size * 0.5f, tint) }
        // Cut out of the plate, so it reads on any color.
        if (badge != null) {
            Box(Modifier.align(Alignment.BottomEnd).offset(3.dp, 3.dp).size(13.dp).background(goatty.card.c, CircleShape).padding(2.dp)) { Dot(badge) }
        }
    }
}

/** A row that says something and maybe leads somewhere. */
@Composable
fun Item(
    title: String,
    detail: String? = null,
    @DrawableRes icon: Int? = null,
    iconTint: Color = goatty.muted.c,
    onClick: (() -> Unit)? = null,
    onLongClick: (() -> Unit)? = null,
    titleColor: Color = goatty.text.c,
    detailLines: Int = 3,
    /** In place of [icon]. */
    leading: (@Composable () -> Unit)? = null,
    /** In place of [detail]. */
    below: (@Composable () -> Unit)? = null,
    /** The one in use, of several. */
    on: Boolean = false,
    trailing: @Composable (RowScope.() -> Unit)? = null,
) {
    val tap = when {
        onLongClick != null -> Modifier.combinedClickable(onLongClick = onLongClick, onClick = onClick ?: {})
        onClick != null -> Modifier.clickable(onClick = onClick)
        else -> Modifier
    }
    Row(
        Modifier.fillMaxWidth().tile(on).then(tap).then(if (on) Modifier.semantics { selected = true } else Modifier).heightIn(min = 60.dp).padding(start = 16.dp, end = if (trailing != null) 10.dp else 16.dp, top = 10.dp, bottom = 10.dp),
        Arrangement.spacedBy(16.dp), Alignment.CenterVertically,
    ) {
        if (leading != null) leading() else if (icon != null) Glyph(icon, tint = iconTint)
        Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
            Text(title, color = titleColor, style = MaterialTheme.typography.bodyLarge, maxLines = 3, overflow = TextOverflow.Ellipsis)
            if (below != null) {
                below()
            } else if (!detail.isNullOrEmpty()) {
                Text(detail, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, maxLines = detailLines, overflow = if (detailLines == 1) TextOverflow.MiddleEllipsis else TextOverflow.Ellipsis)
            }
        }
        if (trailing != null) Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically, content = trailing)
    }
}

/** Says that a row opens a page of its own. */
@Composable
fun Leads() = Glyph(R.drawable.ic_chevron_right, null, 18.dp, goatty.faint.c, Modifier.padding(end = 6.dp))

@Composable
fun SwitchItem(title: String, detail: String? = null, on: Boolean, @DrawableRes icon: Int? = null, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().tile().toggleable(on, enabled, role = Role.Switch, onValueChange = onChange).heightIn(min = 60.dp).padding(horizontal = 16.dp, vertical = 10.dp),
        Arrangement.spacedBy(16.dp), Alignment.CenterVertically,
    ) {
        if (icon != null) Glyph(icon)
        Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
            Text(title, color = if (enabled) goatty.text.c else goatty.muted.c, style = MaterialTheme.typography.bodyLarge)
            if (detail != null) Text(detail, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
        }
        Flip(on, null, enabled = enabled)
    }
}

/** Off is as plain to see as on. */
@Composable
fun Flip(on: Boolean, onChange: ((Boolean) -> Unit)?, modifier: Modifier = Modifier, enabled: Boolean = true) = Switch(
    on, onChange, modifier, enabled = enabled,
    colors = SwitchDefaults.colors(uncheckedThumbColor = goatty.muted.c, uncheckedBorderColor = goatty.muted.c, uncheckedTrackColor = goatty.inset.c),
)

/** One of several choices; the current one has the accent and a check. */
@Composable
fun ChoiceItem(title: String, detail: String? = null, selected: Boolean, @DrawableRes icon: Int? = null, onClick: () -> Unit) {
    val inGroup = LocalInGroup.current
    Row(
        Modifier.fillMaxWidth().then(if (inGroup) Modifier.tile() else Modifier.clip(MaterialTheme.shapes.medium)).selectable(selected, role = Role.RadioButton, onClick = onClick)
            .heightIn(min = 56.dp).padding(horizontal = if (inGroup) 16.dp else 12.dp, vertical = 10.dp),
        Arrangement.spacedBy(16.dp), Alignment.CenterVertically,
    ) {
        if (icon != null) Glyph(icon, tint = if (selected) goatty.accentText.c else goatty.muted.c)
        Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
            Text(title, color = if (selected) goatty.accentText.c else goatty.text.c, style = MaterialTheme.typography.bodyLarge)
            if (detail != null) Text(detail, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
        }
        // Its place stays, or the text would move with the choice.
        if (selected) Glyph(R.drawable.ic_check, null, 20.dp, goatty.accentText.c) else Spacer(Modifier.width(20.dp))
    }
}

/** A few short choices next to each other. */
@Composable
fun <T> Segments(choices: List<Pair<T, String>>, chosen: T, modifier: Modifier = Modifier, icons: List<Int>? = null, onPick: (T) -> Unit) {
    Row(modifier.fillMaxWidth().background(goatty.control.c, MaterialTheme.shapes.medium).padding(4.dp).selectableGroup(), Arrangement.spacedBy(4.dp)) {
        choices.forEachIndexed { i, (value, label) ->
            val on = value == chosen
            Row(
                Modifier.weight(1f).heightIn(min = 40.dp).clip(MaterialTheme.shapes.small).background(if (on) goatty.accentSoft.c else Color.Transparent)
                    .selectable(on, role = Role.RadioButton) { onPick(value) }.padding(horizontal = 6.dp),
                Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally), Alignment.CenterVertically,
            ) {
                val color = if (on) goatty.accentText.c else goatty.muted.c
                icons?.getOrNull(i)?.let { Glyph(it, null, 17.dp, color) }
                Text(label, color = color, maxLines = 1, softWrap = false, style = MaterialTheme.typography.labelLarge)
            }
        }
    }
}

/** A number between two buttons. */
@Composable
fun Stepper(shown: String, less: String, more: String, onLess: () -> Unit, onMore: () -> Unit) {
    Row(Modifier.background(goatty.control.c, MaterialTheme.shapes.medium), verticalAlignment = Alignment.CenterVertically) {
        IconAction(R.drawable.ic_minus, less, goatty.text.c, onClick = onLess)
        Text(shown, Modifier.widthIn(min = 36.dp), goatty.text.c, textAlign = TextAlign.Center, style = MaterialTheme.typography.titleMedium)
        IconAction(R.drawable.ic_plus, more, goatty.text.c, onClick = onMore)
    }
}

// ---- short facts ----

/** A word or two about a state, in its color. */
@Composable
fun Pill(text: String, tone: Tone = goatty.neutralTone, @DrawableRes icon: Int? = null, dot: Color? = null) {
    Row(
        Modifier.background(tone.back, CircleShape).heightIn(min = 26.dp).padding(horizontal = 10.dp, vertical = 3.dp),
        Arrangement.spacedBy(6.dp), Alignment.CenterVertically,
    ) {
        if (dot != null) Dot(dot, 7.dp)
        if (icon != null) Glyph(icon, null, 13.dp, tone.front)
        Text(text, color = tone.front, maxLines = 1, softWrap = false, style = MaterialTheme.typography.labelMedium)
    }
}

/**
 * Where something is: an icon for what kind of place, and its name. [whole]:
 * others make room for it. [path]: its end says the most.
 */
@Composable
fun RowScope.Fact(@DrawableRes icon: Int, text: String, whole: Boolean = false, tint: Color = goatty.faint.c, path: Boolean = false, most: Dp = Dp.Unspecified) {
    Row(if (whole) Modifier.widthIn(max = most) else Modifier.weight(1f, fill = false), Arrangement.spacedBy(5.dp), Alignment.CenterVertically) {
        Glyph(icon, null, 13.dp, tint)
        Text(text, color = goatty.muted.c, maxLines = 1, overflow = if (path) TextOverflow.StartEllipsis else TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable
fun Facts(content: @Composable RowScope.() -> Unit) = Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically, content = content)

// ---- buttons ----

@Composable
private fun Label(text: String, @DrawableRes icon: Int?, busy: Boolean, tint: Color) {
    if (busy) Spinner(18.dp, tint) else if (icon != null) Glyph(icon, null, 18.dp, tint)
    if (busy || icon != null) Spacer(Modifier.width(10.dp))
    Text(text, maxLines = 1, softWrap = false, style = MaterialTheme.typography.labelLarge)
}

/** What a button stands on that does nothing now: half as much as others. */
@Composable
private fun unavailable() = goatty.control.c.run { copy(alpha = alpha * 0.5f) }

@Composable
fun PrimaryButton(text: String, @DrawableRes icon: Int?, modifier: Modifier = Modifier, enabled: Boolean = true, busy: Boolean = false, onClick: () -> Unit) {
    val colors = ButtonDefaults.buttonColors(disabledContainerColor = unavailable(), disabledContentColor = goatty.muted.c)
    Button(onClick, modifier.heightIn(min = 50.dp), enabled && !busy, MaterialTheme.shapes.medium, colors, contentPadding = PaddingValues(horizontal = 18.dp)) {
        Label(text, icon, busy, LocalContentColor.current)
    }
}

@Composable
fun QuietButton(text: String, @DrawableRes icon: Int?, modifier: Modifier = Modifier, danger: Boolean = false, enabled: Boolean = true, busy: Boolean = false, onClick: () -> Unit) {
    Button(
        onClick, modifier.heightIn(min = 50.dp), enabled && !busy, MaterialTheme.shapes.medium,
        ButtonDefaults.buttonColors(containerColor = goatty.control.c, contentColor = if (danger) goatty.dangerTone.text.c else goatty.text.c, disabledContainerColor = unavailable(), disabledContentColor = goatty.muted.c),
        contentPadding = PaddingValues(horizontal = 18.dp),
    ) { Label(text, icon, busy, LocalContentColor.current) }
}

/** Something to know, and what can be done about it. Only trouble gets a color of its own. */
@Composable
fun Notice(tone: Tone, title: String, text: String? = null, @DrawableRes icon: Int, actions: @Composable (RowScope.() -> Unit)? = null) {
    val calm = tone == goatty.accentTone
    Surface(Modifier.fillMaxWidth(), MaterialTheme.shapes.large, if (calm) goatty.card.c else tone.back, goatty.text.c) {
        Column(Modifier.padding(16.dp), Arrangement.spacedBy(14.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                if (calm) IconTile(icon, tone.front, back = tone.back) else Glyph(icon, null, 22.dp, tone.front)
                Column(Modifier.weight(1f).align(Alignment.CenterVertically), Arrangement.spacedBy(3.dp)) {
                    Text(title, color = if (calm) goatty.text.c else tone.front, style = MaterialTheme.typography.titleMedium)
                    if (!text.isNullOrEmpty()) Text(text, color = if (calm) goatty.muted.c else goatty.text.c, style = MaterialTheme.typography.bodyMedium)
                }
            }
            if (actions != null) Row(horizontalArrangement = Arrangement.spacedBy(8.dp), content = actions)
        }
    }
}

/** Nothing here yet. */
@Composable
fun Empty(@DrawableRes icon: Int, title: String, text: String? = null, action: (@Composable () -> Unit)? = null) {
    Column(Modifier.fillMaxWidth().padding(vertical = 36.dp, horizontal = 12.dp), Arrangement.spacedBy(8.dp), Alignment.CenterHorizontally) {
        IconTile(icon, goatty.muted.c, 60.dp)
        Spacer(Modifier.height(6.dp))
        Text(title, color = goatty.text.c, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
        if (text != null) Text(text, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
        if (action != null) {
            Spacer(Modifier.height(8.dp))
            action()
        }
    }
}

@Composable
fun Dot(color: Color, size: Dp = 9.dp) = Box(Modifier.size(size).clip(CircleShape).background(color))

@Composable
fun Spinner(size: Dp = 18.dp, color: Color = goatty.accent.c) = CircularProgressIndicator(Modifier.size(size), color, 2.dp)

/** Leaves only what fits of a list on the same page. */
@Composable
fun FilterField(query: String, onChange: (String) -> Unit, hint: String, focus: FocusRequester? = null, /** What the keyboard's own button does. */ onGo: (() -> Unit)? = null) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).background(goatty.inset.c, MaterialTheme.shapes.medium).padding(start = 14.dp, end = 2.dp),
        Arrangement.spacedBy(10.dp), Alignment.CenterVertically,
    ) {
        Glyph(R.drawable.ic_search, null, 18.dp)
        Box(Modifier.weight(1f), Alignment.CenterStart) {
            if (query.isEmpty()) Text(hint, Modifier.clearAndSetSemantics {}, goatty.muted.c, style = MaterialTheme.typography.bodyLarge, maxLines = 1)
            BasicTextField(
                query, onChange, Modifier.fillMaxWidth().then(if (focus != null) Modifier.focusRequester(focus) else Modifier).semantics { contentDescription = hint },
                textStyle = MaterialTheme.typography.bodyLarge.copy(color = goatty.text.c), singleLine = true, cursorBrush = SolidColor(goatty.accent.c),
                keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Search),
                keyboardActions = if (onGo != null) KeyboardActions { onGo() } else KeyboardActions.Default,
            )
        }
        if (query.isNotEmpty()) IconAction(R.drawable.ic_x, "Clear") { onChange("") }
    }
}

/** Keeps a whole field above the keyboard while typing in it; Compose only does that for the cursor. */
@Composable
private fun Modifier.wholeInView(): Modifier {
    val field = remember { BringIntoViewRequester() }
    var focused by remember { mutableStateOf(false) }
    val keyboard = WindowInsets.ime
    val density = LocalDensity.current
    if (focused) LaunchedEffect(keyboard, density) {
        snapshotFlow { keyboard.getBottom(density) }.collectLatest {
            // Once the page has its new height.
            withFrameNanos { }
            field.bringIntoView()
        }
    }
    return bringIntoViewRequester(field).onFocusChanged { focused = it.hasFocus }
}

/** Keys above the keyboard that type into the command being written. */
class Signs {
    /** Of the field in use. */
    internal var into by mutableStateOf<((String, Int) -> Unit)?>(null)
    val shown get() = into != null

    /** Puts [text] at the cursor, which ends up [back] characters before its end. */
    fun type(text: String, back: Int = 0) = into?.invoke(text, back)
}

val LocalSigns = staticCompositionLocalOf<Signs?> { null }

@Composable
fun Field(
    value: String,
    onChange: (String) -> Unit,
    label: String,
    modifier: Modifier = Modifier,
    placeholder: String? = null,
    hint: String? = null,
    error: String? = null,
    keyboard: KeyboardOptions = KeyboardOptions.Default,
    lines: Int = 1,
    mono: Boolean = false,
    look: VisualTransformation = VisualTransformation.None,
    /** What the keyboard's own button does, instead of moving on to the next field. */
    onGo: (() -> Unit)? = null,
    /** Which field is next, where something else is in between. */
    onNext: (() -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
) {
    val below = error ?: hint
    // What the app filled in is gone on with at its end.
    var field by remember { mutableStateOf(TextFieldValue(value, TextRange(value.length))) }
    if (field.text != value) field = TextFieldValue(value, TextRange(value.length))
    val signs = LocalSigns.current.takeIf { mono }
    val change by rememberUpdatedState(onChange)
    val type = remember {
        { text: String, back: Int ->
            val at = field.selection
            val end = at.min + text.length - back
            field = TextFieldValue(field.text.replaceRange(at.min, at.max, text), TextRange(end))
            change(field.text)
        }
    }
    if (signs != null) DisposableEffect(signs) { onDispose { if (signs.into === type) signs.into = null } }
    OutlinedTextField(
        field, { field = it; if (it.text != value) onChange(it.text) },
        modifier.wholeInView().fillMaxWidth().onFocusChanged { if (signs != null) { if (it.isFocused) signs.into = type else if (signs.into === type) signs.into = null } },
        textStyle = MaterialTheme.typography.bodyLarge.let { if (mono) it.copy(fontFamily = Mono) else it },
        label = { Text(label) },
        placeholder = placeholder?.let { { Text(it, color = goatty.faint.c) } },
        supportingText = below?.let { { Text(it) } },
        isError = error != null,
        visualTransformation = look,
        keyboardOptions = if (onGo != null) keyboard.copy(imeAction = ImeAction.Go) else if (onNext != null) keyboard.copy(imeAction = ImeAction.Next) else keyboard,
        keyboardActions = (onGo ?: onNext)?.let { go -> KeyboardActions { go() } } ?: KeyboardActions.Default,
        singleLine = lines == 1,
        minLines = lines,
        maxLines = if (lines == 1) 1 else lines + 6,
        trailingIcon = trailing,
        shape = MaterialTheme.shapes.small,
    )
}

/** For passwords: shows only the last character typed, or all of it on request. */
@Composable
fun Secret(state: TextFieldState, label: String, modifier: Modifier = Modifier, hint: String? = null, error: String? = null, onGo: (() -> Unit)? = null) {
    var show by remember { mutableStateOf(false) }
    val below = error ?: hint
    // A password manager may fill it in, but not ask to keep it on top of our own question.
    // Compose reports the field as done while removing it, so this can't wait until then.
    val autofill = LocalAutofillManager.current
    LaunchedEffect(state, autofill) { snapshotFlow { state.text.toString() }.drop(1).collect { autofill?.cancel() } }
    OutlinedSecureTextField(
        state,
        // To other apps with accessibility access, Compose shows what was typed; Android's own fields show dots.
        modifier.wholeInView().fillMaxWidth().semantics { if (!show) editableText = AnnotatedString("•".repeat(state.text.length)) }, // ui-text: what Android's own password fields say
        label = { Text(label) },
        supportingText = below?.let { { Text(it) } },
        isError = error != null,
        textObfuscationMode = if (show) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped,
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password, imeAction = if (onGo != null) ImeAction.Go else ImeAction.Done),
        onKeyboardAction = onGo?.let { go -> KeyboardActionHandler { go() } },
        trailingIcon = {
            IconAction(if (show) R.drawable.ic_eye_off else R.drawable.ic_eye, if (show) "Hide it" else "Show it") { show = !show }
        },
        shape = MaterialTheme.shapes.small,
    )
}

/** A question with a clear way out. */
@Composable
fun Ask(
    title: String,
    /** None: the choices in it answer the question. */
    confirm: String?,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
    danger: Boolean = false,
    dismiss: String = "Cancel",
    enabled: Boolean = true,
    outside: Boolean = true,
    /** What [dismiss] does, if that's more than closing the question. */
    onOther: (() -> Unit)? = null,
    /** False: there's nothing to decide, only to read. */
    choice: Boolean = true,
    content: @Composable ColumnScope.() -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        confirmButton = {
            if (confirm != null) TextButton(
                onConfirm, enabled = enabled,
                colors = ButtonDefaults.textButtonColors(contentColor = if (danger) goatty.dangerTone.text.c else goatty.accentText.c),
            ) { Text(confirm) }
        },
        dismissButton = { if (choice) TextButton(onOther ?: onDismiss, colors = ButtonDefaults.textButtonColors(contentColor = goatty.muted.c)) { Text(dismiss) } },
        title = { Text(title, style = MaterialTheme.typography.titleLarge) },
        text = { NoGroup { Column(Modifier.verticalScroll(rememberScrollState()), Arrangement.spacedBy(12.dp), content = content) } },
        containerColor = goatty.dialog.c, titleContentColor = goatty.text.c, textContentColor = goatty.text.c,
        properties = DialogProperties(dismissOnClickOutside = outside),
    )
}

/** Asks for a name. */
@Composable
fun NameDialog(title: String, start: String, placeholder: String, hint: String? = null, confirm: String = "Save", onDismiss: () -> Unit, onName: (String) -> Unit) {
    var name by remember { mutableStateOf(TextFieldValue(start, TextRange(0, start.length))) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    Ask(title, confirm, { onName(name.text.trim()) }, onDismiss) {
        OutlinedTextField(
            name, { name = it }, Modifier.fillMaxWidth().focusRequester(focus), label = { Text("Name") }, singleLine = true,
            placeholder = { Text(placeholder, color = goatty.faint.c, maxLines = 1, overflow = TextOverflow.Ellipsis) }, supportingText = hint?.let { { Text(it) } },
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, imeAction = ImeAction.Done), keyboardActions = KeyboardActions { onName(name.text.trim()) },
            shape = MaterialTheme.shapes.small,
        )
    }
}

@Composable
fun Body(text: String, color: Color = goatty.text.c, align: TextAlign? = null) = Text(text, color = color, modifier = if (align == null) Modifier else Modifier.fillMaxWidth(), textAlign = align, style = MaterialTheme.typography.bodyMedium)

@Composable
fun Code(text: String, modifier: Modifier = Modifier) {
    Surface(modifier.fillMaxWidth(), MaterialTheme.shapes.small, goatty.inset.c, goatty.text.c) {
        androidx.compose.foundation.text.selection.SelectionContainer {
            // Character by character: ligatures would hide what is really there.
            Text(text, Modifier.padding(12.dp), fontFamily = Mono, style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "liga 0, calt 0"))
        }
    }
}
