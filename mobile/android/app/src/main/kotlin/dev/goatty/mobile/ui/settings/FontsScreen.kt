package dev.goatty.mobile.ui.settings

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Cursor
import dev.goatty.mobile.core.FontFiles
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.terminal.TerminalView
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import kotlinx.coroutines.delay

@Composable
fun FontsScreen(state: AppState) {
    val settings by state.core.settings.collectAsStateWithLifecycle()
    val context = LocalContext.current
    var version by remember { mutableIntStateOf(0) }
    val fonts = remember(version) { FontFiles.all(context) }
    val change = { f: (Settings) -> Settings -> state.run({ state.core.change(f) }) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { files ->
        for (uri in files) {
            state.run({ FontFiles.import(context, uri) }, done = {
                version++
                if (it.monospaced) {
                    change { s -> s.copy(font = it.name) }
                } else {
                    state.say("${FontFiles.label(it.name)} isn't monospaced. It can fill in for missing signs.")
                }
            })
        }
    }
    Page("Font", { state.back() }, bottom = { PrimaryButton("Import a font", R.drawable.ic_download, Modifier.fillMaxWidth()) { pick.launch(arrayOf("*/*")) } }) {
        Preview(settings.copy(fontSize = settings.fontSize.coerceIn(12f, 20f)), version)
        Group {
            FontRow("JetBrains Mono", "Comes with goatty, has all icons", settings.font == null, { change { it.copy(font = null) } }, null)
            for (f in fonts) {
                FontRow(
                    FontFiles.label(f), f, settings.font == f, { change { it.copy(font = f, fontFallbacks = it.fontFallbacks - f) } },
                    onDelete = {
                        change { it.copy(font = it.font.takeIf { n -> n != f }, fontFallbacks = it.fontFallbacks - f) }
                        state.run({ FontFiles.delete(context, f) }, { version++ })
                    },
                )
            }
        }
        if (fonts.any { it != settings.font }) {
            SectionTitle("For signs the font lacks")
            Group {
                for (f in fonts.filter { it != settings.font }) {
                    SwitchItem(FontFiles.label(f), on = f in settings.fontFallbacks) { on ->
                        change { it.copy(fontFallbacks = if (on) it.fontFallbacks + f else it.fontFallbacks - f) }
                    }
                }
            }
        }
    }
}

@Composable
private fun FontRow(name: String, detail: String, on: Boolean, onPick: () -> Unit, onDelete: (() -> Unit)?) {
    Item(name, detail, detailLines = 1, onClick = onPick, trailing = {
        if (on) Glyph(R.drawable.ic_check, "Chosen", tint = goatty.accent.c)
        if (onDelete != null) IconAction(R.drawable.ic_trash, "Delete $name", onClick = onDelete)
    })
}


/** A piece of a terminal with these settings. Its height stays, whatever the text size. */
@Composable
fun Preview(s: Settings, version: Int = 0) {
    val context = LocalContext.current
    val font = remember(s.font, s.fontFallbacks, version) { FontFamily(FontFiles.set(context, s.font, s.fontFallbacks).face(0)) }
    // Like the terminal's, but without its rest after a while: here it's what one looks at.
    var lit by remember { mutableStateOf(true) }
    LaunchedEffect(s.cursorBlink, s.cursor) {
        lit = true
        while (s.cursorBlink) {
            delay(TerminalView.BLINK)
            lit = !lit
        }
    }
    val g = goatty
    val style = TextStyle(
        g.terminal[16].c, s.fontSize.sp, fontFamily = font, lineHeight = (s.fontSize * s.lineHeight).sp,
        fontFeatureSettings = if (s.ligatures) null else "liga 0, calt 0",
        lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.None),
    )
    Surface(Modifier.fillMaxWidth().height(124.dp), MaterialTheme.shapes.large, g.terminal[17].c, border = BorderStroke(1.dp, g.border.c)) {
        Box(Modifier.clipToBounds().padding(s.padding.dp + 8.dp).wrapContentHeight(Alignment.Top, unbounded = true)) {
            Column {
                fun prompt(command: String) = buildAnnotatedString {
                    withStyle(SpanStyle(g.terminal[4].c, fontWeight = FontWeight.Bold)) { append("~/code ") }
                    withStyle(SpanStyle(g.terminal[2].c)) { append("$ ") }
                    append(command)
                }
                Text(prompt("grep '!=' main.rs"), style = style, maxLines = 1, softWrap = false)
                Text(
                    buildAnnotatedString {
                        withStyle(SpanStyle(g.terminal[5].c)) { append("if ") }
                        append("a != b && c >= 0 { ")
                        withStyle(SpanStyle(g.terminal[3].c)) { append("0O1lI") }
                        append(" }")
                    },
                    style = style, maxLines = 1, softWrap = false,
                )
                Row {
                    Text(prompt(""), style = style, maxLines = 1, softWrap = false)
                    Text(
                        " ",
                        Modifier.drawBehind {
                            if (!lit) return@drawBehind
                            val thick = 2.dp.toPx()
                            when (s.cursor) {
                                Cursor.BLOCK -> drawRect(g.terminal[18].c)
                                Cursor.BAR -> drawRect(g.terminal[18].c, size = Size(thick, size.height))
                                Cursor.UNDERLINE -> drawRect(g.terminal[18].c, Offset(0f, size.height - thick), Size(size.width, thick))
                            }
                        },
                        style = style,
                    )
                }
            }
        }
    }
}
