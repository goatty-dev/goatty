package dev.goatty.mobile.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.background.name
import dev.goatty.mobile.background.text
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.Notice
import dev.goatty.mobile.core.NoticeKind
import dev.goatty.mobile.ui.hosts.HostFact
import dev.goatty.mobile.ui.hosts.ago
import dev.goatty.mobile.ui.hosts.nameOf

fun NoticeKind.icon() = when (this) {
    NoticeKind.WAITING -> R.drawable.ic_hand
    NoticeKind.DONE -> R.drawable.ic_circle_check
    NoticeKind.FAILED -> R.drawable.ic_circle_x
    NoticeKind.PROGRAM -> R.drawable.ic_bell
}

@Composable
fun NoticeKind.tint() = when (this) {
    NoticeKind.WAITING -> goatty.warning.c
    NoticeKind.DONE -> goatty.success.c
    NoticeKind.FAILED -> goatty.danger.c
    NoticeKind.PROGRAM -> goatty.accentText.c
}

@Composable
fun NoticesScreen(state: AppState) {
    val notices by state.core.notices.collectAsStateWithLifecycle()
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    NoticesPage(notices, hosts, onBack = { state.back() }, onOpen = state::follow, onClear = state::dismissAll)
}

@Composable
fun NoticesPage(notices: List<Notice>, hosts: List<HostView>, onBack: () -> Unit = {}, onOpen: (Notice) -> Unit = {}, onClear: () -> Unit = {}) {
    Page("Notifications", onBack, actions = { if (notices.isNotEmpty()) IconAction(R.drawable.ic_trash, "Dismiss all", onClick = onClear) }) {
        if (notices.isEmpty()) {
            Empty(R.drawable.ic_bell, "Nothing new", "Agents that wait or finish show up here.")
            return@Page
        }
        Group {
            for (n in notices) {
                Item(
                    n.name(), leading = { IconTile(n.kind.icon(), n.kind.tint()) }, onClick = { onOpen(n) },
                    below = {
                        val body = n.text()
                        if (body.isNotEmpty()) Text(body, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, maxLines = 3, overflow = TextOverflow.Ellipsis)
                        Facts {
                            hosts.find { it.host.id == n.hostId }?.let { HostFact(it, hosts) }
                            Fact(R.drawable.ic_history, ago(n.at))
                        }
                    },
                )
            }
        }
    }
}

/** Something happened in another tab. */
@Composable
fun Toasts(toasts: List<Notice>, hosts: List<HostView>, modifier: Modifier = Modifier, onOpen: (Notice) -> Unit = {}, onDismiss: (Notice) -> Unit = {}) {
    Column(modifier.widthIn(max = 420.dp).padding(8.dp), Arrangement.spacedBy(6.dp)) {
        for (n in toasts) androidx.compose.runtime.key(n.key, n.at.toLong()) {
            AnimatedVisibility(true, enter = fadeIn() + expandVertically()) {
                Surface({ onOpen(n) }, Modifier.fillMaxWidth(), shape = MaterialTheme.shapes.large, color = goatty.toast.c, contentColor = goatty.text.c, shadowElevation = 6.dp) {
                    Row(Modifier.padding(start = 14.dp, end = 4.dp, top = 6.dp, bottom = 6.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
                        Glyph(n.kind.icon(), null, 20.dp, n.kind.tint())
                        Column(Modifier.weight(1f)) {
                            Text(n.name(), style = MaterialTheme.typography.bodyLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            val more = n.text().ifEmpty { hosts.find { it.host.id == n.hostId }?.let { hosts.nameOf(it.host) }.orEmpty() }
                            if (more.isNotEmpty()) Text(more, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                        IconAction(R.drawable.ic_x, "Dismiss") { onDismiss(n) }
                    }
                }
            }
        }
    }
}
