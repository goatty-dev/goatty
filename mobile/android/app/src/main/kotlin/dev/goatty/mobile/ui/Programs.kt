package dev.goatty.mobile.ui

import android.graphics.Paint
import android.graphics.Typeface
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asComposePath
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Activity
import dev.goatty.mobile.core.Agent
import dev.goatty.mobile.core.ProgramIcon
import dev.goatty.mobile.core.ProgramReport
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.Tone
import dev.goatty.mobile.core.WaitsFor

/** A coding agent's logo, and whether it takes the text's color. */
private fun Agent.logo(): Pair<Int, Boolean> = when (this) {
    Agent.CLAUDE_CODE -> R.drawable.agent_claude_code to false
    Agent.CODEX -> R.drawable.agent_codex to false
    Agent.OPEN_CODE -> R.drawable.agent_opencode to true
    Agent.ANTIGRAVITY -> R.drawable.agent_antigravity to false
    Agent.GEMINI -> R.drawable.agent_gemini_cli to false
    Agent.COPILOT -> R.drawable.agent_copilot to false
    Agent.CURSOR -> R.drawable.agent_cursor to true
    Agent.GOOSE -> R.drawable.agent_goose to true
    Agent.PI -> R.drawable.agent_pi to true
    Agent.AMP -> R.drawable.agent_amp to false
    Agent.QWEN -> R.drawable.agent_qwen to false
}

/** What runs, as on goatty's tabs. */
@Composable
fun ProgramMark(icon: ProgramIcon, size: Dp = 16.dp, tint: Color = goatty.text.c) {
    when (icon) {
        is ProgramIcon.Agent -> {
            val (logo, plain) = icon.agent.logo()
            if (plain) Glyph(logo, null, size, tint) else Image(painterResource(logo), null, Modifier.size(size))
        }
        ProgramIcon.Bot -> Glyph(R.drawable.ic_bot, null, size, tint)
        ProgramIcon.Terminal -> Glyph(R.drawable.ic_square_terminal, null, size, tint)
        is ProgramIcon.Glyph -> Outline(icon.glyph, size, icon.ansi?.let { goatty.terminal.getOrNull(it.toInt())?.c } ?: tint)
    }
}

/** The terminal font's own icons are wider than the cell they stand in: as text they'd be cut off. */
@Composable
private fun Outline(glyph: String, size: Dp, color: Color) {
    val assets = LocalContext.current.applicationContext.assets
    val shape = remember(glyph) {
        val font = icons ?: Typeface.createFromAsset(assets, "fonts/JetBrainsMonoNerdFont-Regular.ttf").also { icons = it }
        android.graphics.Path().also { Paint().apply { typeface = font; textSize = 100f }.getTextPath(glyph, 0, glyph.length, 0f, 0f, it) }.asComposePath()
    }
    Spacer(
        Modifier.size(size).drawBehind {
            val ink = shape.getBounds()
            if (ink.isEmpty) return@drawBehind
            // As much air around it as the drawn icons have.
            val by = this.size.minDimension * 0.92f / maxOf(ink.width, ink.height)
            withTransform({
                translate(center.x - ink.center.x * by, center.y - ink.center.y * by)
                scale(by, by, Offset.Zero)
            }) { drawPath(shape, color) }
        },
    )
}

private var icons: Typeface? = null

/** The same on a plate, for lists. */
@Composable
fun ProgramTile(icon: ProgramIcon, size: Dp = 38.dp, badge: Color? = null) {
    Box(Modifier.size(size)) {
        Box(Modifier.fillMaxSize().background(goatty.control.c, RoundedCornerShape(size * 0.3f)), Alignment.Center) { ProgramMark(icon, size * 0.55f) }
        if (badge != null) {
            Box(Modifier.align(Alignment.BottomEnd).offset(3.dp, 3.dp).size(13.dp).background(goatty.card.c, CircleShape), Alignment.Center) { Dot(badge) }
        }
    }
}

/** What an agent is doing, in a word or two. */
fun ProgramReport.words(): String? = when (state) {
    ProgramState.WORKING -> percent?.let { "$it %" } ?: "Working"
    ProgramState.BLOCKED -> when (waitsFor) {
        WaitsFor.PERMISSION -> "Needs permission"
        WaitsFor.ANSWER -> "Has a question"
        WaitsFor.SIGN_IN -> "Needs a login"
        null -> "Needs you"
    }
    ProgramState.DONE -> "Done"
    ProgramState.ERROR -> "Failed"
    ProgramState.IDLE -> null
}

@Composable
fun ProgramReport.tone(): Tone = when (state) {
    ProgramState.WORKING -> goatty.accentTone
    ProgramState.BLOCKED -> goatty.warningTone
    ProgramState.DONE -> goatty.successTone
    ProgramState.ERROR -> goatty.dangerTone
    ProgramState.IDLE -> goatty.neutralTone
}

/** On a line of its own: next to a name it would leave no room for it. */
@Composable
fun ReportLine(report: ProgramReport?) {
    val words = report?.words() ?: return
    val color = report.tone().text.c
    Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
        when (report.state) {
            ProgramState.WORKING -> Spinner(12.dp, color)
            ProgramState.BLOCKED -> Glyph(R.drawable.ic_hand, null, 13.dp, color)
            ProgramState.ERROR -> Glyph(R.drawable.ic_circle_x, null, 13.dp, color)
            else -> Glyph(R.drawable.ic_circle_check, null, 13.dp, color)
        }
        Text(words, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
    }
}

/** The dot for something that happened out of sight. */
@Composable
fun Activity.color(): Color = when (this) {
    Activity.OUTPUT -> goatty.muted.c
    Activity.FINISHED -> goatty.success.c
    Activity.FAILED -> goatty.danger.c
    Activity.BELL -> goatty.warning.c
}

fun Activity.words() = when (this) {
    Activity.OUTPUT -> "New output"
    Activity.FINISHED -> "Command finished"
    Activity.FAILED -> "Command failed"
    Activity.BELL -> "Rang the bell"
}
