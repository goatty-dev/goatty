package dev.goatty.mobile.ui.terminal

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicSecureTextField
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.LineAction
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.computerOf
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.flow.debounce

/**
 * A text field for whole commands and messages, with everything the phone's
 * keyboard can do. Only [send] reaches the terminal.
 */
@OptIn(FlowPreview::class)
@Composable
fun Composer(state: AppState, term: TerminalState, pane: PaneView?, enter: Boolean) {
    val context = LocalContext.current
    val drafts = remember { Drafts(context) }
    val host = state.core.hosts.collectAsStateWithLifecycle().value.computerOf(pane?.hostId ?: return)
    val session = pane.session
    val text = remember(host, session) { TextFieldState(drafts.load(host, session)) }
    var hidden by remember { mutableStateOf(false) }

    /** The text was the shell's command line, which has to go when it's sent. */
    var replaces by remember(host, session) { mutableStateOf(false) }

    LaunchedEffect(text) {
        if (text.text.isEmpty()) {
            val line = term.askCommandLine()
            if (!line.isNullOrEmpty() && text.text.isEmpty()) {
                text.setTextAndPlaceCursorAtEnd(line)
                replaces = true
            }
        }
    }
    LaunchedEffect(text, hidden) {
        // A hidden text isn't written anywhere.
        if (hidden) drafts.save(host, session, "") else snapshotFlow { text.text.toString() }.debounce(400).collect { drafts.save(host, session, it) }
    }
    DisposableEffect(text) { onDispose { if (!hidden) drafts.save(host, session, text.text.toString()) } }

    ComposerBox(
        text, hidden, enter,
        placeholder = pane.report?.app?.let { "Message to $it" } ?: "Type a command",
        message = pane.report?.app != null,
        history = { drafts.history() },
        onHide = { hidden = !hidden },
        onEnter = { state.run({ state.core.change { it.copy(composerEnter = !it.composerEnter) } }) },
        onSnippets = { term.onAction("snippets") },
        onClose = {
            term.composer = false
            term.view?.showKeyboard()
        },
        onSend = {
            val all = text.text.toString()
            when {
                term.status?.connected == false -> state.say("Not connected. Your text is kept here.")
                all.isEmpty() && !enter -> {}
                else -> {
                    if (replaces) term.pane?.lineEdit(LineAction.CLEAR)
                    term.pane?.compose(all, enter)
                    term.view?.wrote()
                    if (!hidden) drafts.sent(all)
                    replaces = false
                    text.clearText()
                    drafts.save(host, session, "")
                }
            }
        },
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun ComposerBox(
    text: TextFieldState,
    hidden: Boolean,
    enter: Boolean,
    placeholder: String,
    /** Sentences for a coding agent, not commands. */
    message: Boolean = false,
    history: () -> List<String> = { emptyList() },
    onHide: () -> Unit = {},
    onEnter: () -> Unit = {},
    onSnippets: () -> Unit = {},
    onClose: () -> Unit = {},
    onSend: () -> Unit = {},
) {
    val focus = remember { FocusRequester() }
    var past by remember { mutableStateOf<List<String>?>(null) }
    LaunchedEffect(Unit) { focus.requestFocus() }
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 4.dp).background(goatty.inputBg.c, MaterialTheme.shapes.medium)
            .border(1.dp, goatty.border.c, MaterialTheme.shapes.medium),
    ) {
        val style = MaterialTheme.typography.bodyLarge.copy(color = goatty.text.c)
        val field = Modifier.fillMaxWidth().padding(14.dp, 12.dp, 14.dp, 2.dp).heightIn(min = 24.dp, max = 170.dp).focusRequester(focus)
            .semantics { contentDescription = placeholder }
            .onPreviewKeyEvent {
                val send = it.type == KeyEventType.KeyDown && it.key == Key.Enter && it.isCtrlPressed
                if (send) onSend()
                send
            }
        Box {
            if (hidden) {
                BasicSecureTextField(text, field, textStyle = style, cursorBrush = SolidColor(goatty.accent.c))
            } else {
                BasicTextField(
                    text, field, textStyle = style, cursorBrush = SolidColor(goatty.accent.c), lineLimits = TextFieldLineLimits.MultiLine(1, 7),
                    keyboardOptions = KeyboardOptions(if (message) KeyboardCapitalization.Sentences else KeyboardCapitalization.None, autoCorrectEnabled = true),
                )
            }
            if (text.text.isEmpty()) Text(placeholder, Modifier.padding(14.dp, 12.dp), goatty.faint.c, style = MaterialTheme.typography.bodyLarge, maxLines = 1)
        }
        Row(Modifier.fillMaxWidth().padding(horizontal = 2.dp), Arrangement.Start, Alignment.CenterVertically) {
            IconAction(R.drawable.ic_x, "Close the composer", onClick = onClose)
            Box {
                IconAction(R.drawable.ic_history, "Sent before") { past = history() }
                Menu(past != null, { past = null }) {
                    val all = past.orEmpty()
                    if (all.isEmpty()) MenuItem("Nothing sent yet", null, enabled = false) { past = null }
                    for (t in all.take(20)) {
                        MenuItem(t.trim(), null, lines = 2) {
                            text.setTextAndPlaceCursorAtEnd(t)
                            past = null
                        }
                    }
                }
            }
            IconAction(R.drawable.ic_braces, "Snippets", onClick = onSnippets)
            IconAction(R.drawable.ic_rotate_ccw, "Undo", enabled = text.undoState.canUndo) { text.undoState.undo() }
            IconAction(if (hidden) R.drawable.ic_eye_off else R.drawable.ic_eye, if (hidden) "Show the text" else "Hide the text", if (hidden) goatty.accentText.c else goatty.muted.c, onClick = onHide)
            Spacer(Modifier.weight(1f))
            androidx.compose.material3.FilterChip(enter, onEnter, { Text("Enter") }, Modifier.semantics { contentDescription = "Press Enter after sending" })
            IconAction(R.drawable.ic_arrow_up, "Send", goatty.accentText.c, onClick = onSend)
        }
    }
}
