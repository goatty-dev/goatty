package dev.goatty.mobile.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalAutofillManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.editableText
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.window.DialogProperties
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Tone
import kotlinx.coroutines.flow.drop

@Composable
fun Glyph(@DrawableRes icon: Int, label: String? = null, size: Dp = 20.dp, tint: Color = goatty.muted.c, modifier: Modifier = Modifier) {
    Icon(painterResource(icon), label, modifier.size(size), tint)
}

@Composable
fun IconAction(@DrawableRes icon: Int, label: String, tint: Color = goatty.muted.c, enabled: Boolean = true, onClick: () -> Unit) {
    IconButton(onClick, enabled = enabled) { Glyph(icon, label, 22.dp, if (enabled) tint else goatty.faint.c) }
}

/** A screen with a title, scrolling as a whole. */
@Composable
fun Page(
    title: String,
    onBack: (() -> Unit)? = null,
    actions: @Composable RowScope.() -> Unit = {},
    bottom: (@Composable () -> Unit)? = null,
    scroll: Boolean = true,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(Modifier.fillMaxSize().background(goatty.bg.c).windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal + WindowInsetsSides.Top))) {
        Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            if (onBack != null) IconAction(R.drawable.ic_arrow_left, "Back", goatty.text.c, onClick = onBack) else Spacer(Modifier.size(12.dp))
            Text(
                title, Modifier.weight(1f).padding(horizontal = 4.dp).semantics { heading() },
                goatty.text.c, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            actions()
        }
        Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.TopCenter) {
            val base = Modifier.widthIn(max = 640.dp).fillMaxWidth()
            Column(
                (if (scroll) base.verticalScroll(rememberScrollState()) else base).padding(horizontal = 16.dp)
                    .windowInsetsPadding(WindowInsets.safeDrawing.only(if (bottom == null) WindowInsetsSides.Bottom else WindowInsetsSides.Horizontal)),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Spacer(Modifier.height(0.dp))
                content()
                Spacer(Modifier.height(16.dp))
            }
        }
        if (bottom != null) {
            Box(
                Modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)).padding(16.dp, 8.dp),
                contentAlignment = Alignment.Center,
            ) { Box(Modifier.widthIn(max = 640.dp).fillMaxWidth()) { bottom() } }
        }
    }
}

@Composable
fun SectionTitle(text: String, modifier: Modifier = Modifier) {
    Text(text, modifier.padding(start = 4.dp, top = 8.dp).semantics { heading() }, goatty.muted.c, style = MaterialTheme.typography.labelLarge)
}

/** A group of rows with lines between them. */
@Composable
fun Card(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Surface(modifier.fillMaxWidth(), MaterialTheme.shapes.medium, goatty.card.c, goatty.text.c, border = BorderStroke(1.dp, goatty.divider.c)) {
        Column(content = content)
    }
}

@Composable
fun Line() = HorizontalDivider(color = goatty.divider.c)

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
    trailing: @Composable (RowScope.() -> Unit)? = null,
) {
    val tap = when {
        onLongClick != null -> Modifier.combinedClickable(onLongClick = onLongClick, onClick = onClick ?: {})
        onClick != null -> Modifier.clickable(onClick = onClick)
        else -> Modifier
    }
    Row(
        Modifier.fillMaxWidth().then(tap).heightIn(min = 56.dp).padding(horizontal = 16.dp, vertical = 10.dp),
        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
    ) {
        if (icon != null) Glyph(icon, tint = iconTint)
        Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
            Text(title, color = titleColor, style = MaterialTheme.typography.bodyLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (!detail.isNullOrEmpty()) {
                Text(detail, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, maxLines = detailLines, overflow = TextOverflow.Ellipsis)
            }
        }
        trailing?.invoke(this)
    }
}

@Composable
fun SwitchItem(title: String, detail: String? = null, on: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().toggleable(on, role = Role.Switch, onValueChange = onChange).heightIn(min = 56.dp).padding(horizontal = 16.dp, vertical = 10.dp),
        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            if (detail != null) Text(detail, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
        }
        Switch(on, null)
    }
}

/** One of several choices, in a dialog or a sheet. */
@Composable
fun ChoiceItem(title: String, detail: String? = null, selected: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().selectable(selected, role = Role.RadioButton, onClick = onClick).heightIn(min = 52.dp).padding(horizontal = 8.dp, vertical = 6.dp),
        Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
    ) {
        RadioButton(selected, null)
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            if (detail != null) Text(detail, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
fun PrimaryButton(text: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) {
    Button(onClick, modifier.heightIn(min = 48.dp), enabled, MaterialTheme.shapes.medium) { Text(text) }
}

@Composable
fun QuietButton(text: String, modifier: Modifier = Modifier, danger: Boolean = false, enabled: Boolean = true, onClick: () -> Unit) {
    OutlinedButton(
        onClick, modifier.heightIn(min = 48.dp), enabled, MaterialTheme.shapes.medium,
        ButtonDefaults.outlinedButtonColors(contentColor = if (danger) goatty.dangerTone.text.c else goatty.text.c),
        border = BorderStroke(1.dp, goatty.border.c),
    ) { Text(text) }
}

/** A message with a tone of its own, and what can be done about it. */
@Composable
fun Notice(tone: Tone, title: String, text: String? = null, @DrawableRes icon: Int? = null, actions: @Composable (RowScope.() -> Unit)? = null) {
    Surface(Modifier.fillMaxWidth(), MaterialTheme.shapes.medium, tone.back, goatty.text.c) {
        Column(Modifier.padding(16.dp), Arrangement.spacedBy(8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                if (icon != null) Glyph(icon, tint = tone.front)
                Text(title, color = tone.front, style = MaterialTheme.typography.titleSmall)
            }
            if (!text.isNullOrEmpty()) Text(text, style = MaterialTheme.typography.bodyMedium)
            if (actions != null) Row(horizontalArrangement = Arrangement.spacedBy(8.dp), content = actions)
        }
    }
}

@Composable
fun Dot(color: Color, size: Dp = 9.dp) = Box(Modifier.size(size).clip(CircleShape).background(color))

@Composable
fun Spinner(size: Dp = 18.dp) = CircularProgressIndicator(Modifier.size(size), goatty.accent.c, 2.dp)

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
    trailing: (@Composable () -> Unit)? = null,
) {
    val below = error ?: hint
    OutlinedTextField(
        value, onChange, modifier.fillMaxWidth(),
        textStyle = MaterialTheme.typography.bodyLarge.let { if (mono) it.copy(fontFamily = Mono) else it },
        label = { Text(label) },
        placeholder = placeholder?.let { { Text(it, color = goatty.faint.c) } },
        supportingText = below?.let { { Text(it) } },
        isError = error != null,
        keyboardOptions = keyboard,
        singleLine = lines == 1,
        minLines = lines,
        maxLines = if (lines == 1) 1 else lines + 6,
        trailingIcon = trailing,
        shape = MaterialTheme.shapes.small,
    )
}

/** For passwords: shows only the last character typed, or all of it on request. */
@Composable
fun Secret(state: TextFieldState, label: String, modifier: Modifier = Modifier, hint: String? = null, error: String? = null) {
    var show by remember { mutableStateOf(false) }
    val below = error ?: hint
    // A password manager may fill it in, but not ask to keep it on top of our own question.
    // Compose reports the field as done while removing it, so this can't wait until then.
    val autofill = LocalAutofillManager.current
    LaunchedEffect(state, autofill) { snapshotFlow { state.text.toString() }.drop(1).collect { autofill?.cancel() } }
    OutlinedSecureTextField(
        state,
        // To other apps with accessibility access, Compose shows what was typed; Android's own fields show dots.
        modifier.fillMaxWidth().semantics { if (!show) editableText = AnnotatedString("•".repeat(state.text.length)) },
        label = { Text(label) },
        supportingText = below?.let { { Text(it) } },
        isError = error != null,
        textObfuscationMode = if (show) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped,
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
    confirm: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
    danger: Boolean = false,
    dismiss: String = "Cancel",
    enabled: Boolean = true,
    outside: Boolean = true,
    content: @Composable ColumnScope.() -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        confirmButton = {
            TextButton(
                onConfirm, enabled = enabled,
                colors = ButtonDefaults.textButtonColors(contentColor = if (danger) goatty.dangerTone.text.c else goatty.accentText.c),
            ) { Text(confirm) }
        },
        dismissButton = { TextButton(onDismiss, colors = ButtonDefaults.textButtonColors(contentColor = goatty.muted.c)) { Text(dismiss) } },
        title = { Text(title, style = MaterialTheme.typography.titleLarge) },
        text = { Column(Modifier.verticalScroll(rememberScrollState()), Arrangement.spacedBy(12.dp), content = content) },
        containerColor = goatty.dialog.c, titleContentColor = goatty.text.c, textContentColor = goatty.text.c,
        properties = DialogProperties(dismissOnClickOutside = outside),
    )
}

@Composable
fun Body(text: String, color: Color = goatty.text.c) = Text(text, color = color, style = MaterialTheme.typography.bodyMedium)

@Composable
fun Code(text: String, modifier: Modifier = Modifier) {
    Surface(modifier.fillMaxWidth(), MaterialTheme.shapes.small, goatty.inset.c, goatty.text.c) {
        androidx.compose.foundation.text.selection.SelectionContainer {
            Text(text, Modifier.padding(12.dp), fontFamily = Mono, style = MaterialTheme.typography.bodyMedium)
        }
    }
}
