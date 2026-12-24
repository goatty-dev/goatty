package dev.goatty.mobile.ui.setup

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.PartKind
import dev.goatty.mobile.core.PreviewPart
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.GroupPart
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.LocalSigns
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.Signs
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty

/** What a shell needs and a phone's keyboard hides. */
private val SIGNS = listOf("|", "-", "$", "\"", "'", "~", "/", "&&", ">", "*", "(", ")", "\\", ";", "<", "=", "`", "#")

/** Whom what's being edited is for, if that isn't plain: in full, and for a button next to the keyboard's signs. */
val LocalSaveFor = compositionLocalOf<Pair<String, String>?> { null }

/**
 * A page where one thing is written and then saved. Above the keyboard are the
 * signs of a shell, and saving stays in reach.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun EditorPage(
    title: String,
    /** Something would be lost by going back. */
    changed: Boolean,
    /** What has to be done before it can be saved. */
    wrong: String?,
    onBack: () -> Unit,
    onSave: () -> Unit,
    onDelete: (() -> Unit)? = null,
    /** What it's called in the question before deleting it. */
    name: String = "this",
    label: String = "Save",
    /** Before the signs. */
    keys: @Composable RowScope.(Signs) -> Unit = {},
    actions: @Composable RowScope.() -> Unit = {},
    content: @Composable ColumnScope.() -> Unit,
) {
    val signs = remember { Signs() }
    val whom = LocalSaveFor.current
    val (whole, brief) = whom?.takeIf { label == "Save" }?.let { (all, short) -> "Save for $all" to "Save for $short" } ?: (label to label)
    /** Save was tapped too early, which is the time to say what's missing. */
    var asked by remember { mutableStateOf(false) }
    val save = { if (wrong == null) onSave() else asked = true }
    LaunchedEffect(wrong) { if (wrong == null) asked = false }
    var leaving by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    val back = { if (changed) leaving = true else onBack() }
    BackHandler(onBack = back)
    CompositionLocalProvider(LocalSigns provides signs) {
        Page(
            title, back,
            actions = {
                actions()
                if (onDelete != null) IconAction(R.drawable.ic_trash, "Delete") { deleting = true }
            },
            bottom = {
                Column {
                    if (asked && wrong != null) Row(
                        Modifier.fillMaxWidth().padding(bottom = 10.dp).semantics { liveRegion = LiveRegionMode.Polite }, Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
                    ) {
                        Glyph(R.drawable.ic_info, null, 18.dp, goatty.warning.c)
                        Text(wrong, style = MaterialTheme.typography.bodyMedium)
                    }
                    if (WindowInsets.isImeVisible && signs.shown) {
                        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
                            Row(Modifier.weight(1f).clip(MaterialTheme.shapes.medium).horizontalScroll(rememberScrollState()), Arrangement.spacedBy(4.dp)) {
                                keys(signs)
                                for (s in SIGNS) SignKey(s) { signs.type(s) }
                            }
                            PrimaryButton(brief, null, onClick = save)
                        }
                    } else {
                        PrimaryButton(whole, R.drawable.ic_save, Modifier.fillMaxWidth(), onClick = save)
                    }
                }
            },
            content = content,
        )
    }
    if (leaving) Ask("Leave without saving?", "Leave", {
        leaving = false
        onBack()
    }, { leaving = false }, danger = true, dismiss = "Keep writing") { Body("What you changed is lost.") }
    if (deleting && onDelete != null) Ask("Delete $name?", "Delete", {
        deleting = false
        onDelete()
    }, { deleting = false }, danger = true) { Body((if (whom == null) "" else "It goes for ${whom.first}. ") + "You can undo it right after.") }
}

@Composable
fun SignKey(label: String, icon: Int? = null, spoken: String = label, onClick: () -> Unit) {
    Row(
        Modifier.clip(MaterialTheme.shapes.small).background(goatty.control.c).clickable(role = Role.Button, onClick = onClick).semantics { contentDescription = spoken }
            .heightIn(min = 44.dp).widthIn(min = 42.dp).padding(horizontal = 10.dp),
        Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally), Alignment.CenterVertically,
    ) {
        if (icon != null) Glyph(icon, null, 16.dp, goatty.accentText.c)
        Text(label, color = if (icon != null) goatty.accentText.c else goatty.text.c, fontFamily = if (icon == null) Mono else null, style = MaterialTheme.typography.labelLarge, maxLines = 1)
    }
}

/** Rows of a [dev.goatty.mobile.ui.Group] of which only those on screen exist. */
fun <T> LazyListScope.group(items: List<T>, key: (T) -> Any, row: @Composable (T) -> Unit) = itemsIndexed(items, { _, x -> key(x) }) { i, x ->
    Box(Modifier.padding(top = if (i == 0) 0.dp else 2.dp)) { GroupPart(i == 0, i == items.lastIndex) { row(x) } }
}

/** A command with its blanks to see. With [onBlank] a touch goes to one. */
@Composable
fun lineOf(parts: List<PreviewPart>, onBlank: ((String) -> Unit)? = null): AnnotatedString {
    val blank = SpanStyle(goatty.accentText.c, background = goatty.accentSoft.c)
    val current = SpanStyle(goatty.onAccent.c, background = goatty.accent.c, fontWeight = FontWeight.Bold)
    val value = SpanStyle(goatty.accentText.c, fontWeight = FontWeight.Bold)
    return buildAnnotatedString {
        for (p in parts) {
            val style = when (p.kind) {
                PartKind.TEXT -> null
                PartKind.VALUE -> value
                PartKind.BLANK -> blank
                PartKind.CURRENT -> current
            }
            val id = p.blank
            if (id != null && onBlank != null) pushLink(LinkAnnotation.Clickable(id) { onBlank(id) })
            if (style != null) pushStyle(style)
            // A little air inside, and a blank never breaks in two.
            append(if (style == null || p.kind == PartKind.VALUE) p.text else "\u00a0${p.text.replace(' ', '\u00a0')}\u00a0")
            if (style != null) pop()
            if (id != null && onBlank != null) pop()
        }
    }
}

@Composable
fun CommandLine(parts: List<PreviewPart>, modifier: Modifier = Modifier, lines: Int = 1, style: TextStyle = MaterialTheme.typography.bodyMedium, onBlank: ((String) -> Unit)? = null) =
    Text(lineOf(parts, onBlank), modifier, goatty.muted.c, fontFamily = Mono, style = style, maxLines = lines, overflow = TextOverflow.Ellipsis)
