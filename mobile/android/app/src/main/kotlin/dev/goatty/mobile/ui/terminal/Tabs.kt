package dev.goatty.mobile.ui.terminal

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.PaneSpot
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramIcon
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.RunningCard
import dev.goatty.mobile.core.TabView
import dev.goatty.mobile.core.WorkspaceView
import dev.goatty.mobile.ui.Fact
import dev.goatty.mobile.ui.Facts
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.ProgramMark
import dev.goatty.mobile.ui.ProgramTile
import dev.goatty.mobile.ui.ReportPill
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.DEMO
import dev.goatty.mobile.ui.hosts.busy
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.shortPath
import dev.goatty.mobile.ui.label

/** Every tab with a look inside, and what runs without one. */
@Composable
fun AllTabs(
    ws: WorkspaceView,
    hosts: List<HostView>,
    previews: Map<ULong, String>,
    /** Sessions of the workspace's hosts that are in no tab. */
    loose: List<RunningCard>,
    onTab: (TabView) -> Unit = {},
    onOptions: (TabView) -> Unit = {},
    onReattach: (TabView) -> Unit = {},
    onEnd: (TabView) -> Unit = {},
    onSession: (RunningCard) -> Unit = {},
    onNew: (String) -> Unit = {},
    /** A first tab on a host the workspace isn't on yet. */
    onHost: (HostView) -> Unit = {},
) {
    val names = tabNames(ws.tabs)
    Column(Modifier.padding(horizontal = 12.dp), Arrangement.spacedBy(12.dp)) {
        for (part in ws.hosts) {
            val host = hosts.find { it.host.id == part.hostId }
            val tabs = ws.tabs.filter { it.hostId == part.hostId }
            SectionTitle(host?.let { hosts.nameOf(it.host) }.orEmpty()) {
                if (host?.phase == Phase.Connected) IconAction(R.drawable.ic_plus, "New tab") { onNew(part.hostId) }
            }
            Group {
                for (t in tabs) {
                    Item(
                        names[ws.tabs.indexOf(t)], leading = { ProgramTile(t.front?.icon ?: ProgramIcon.Terminal) },
                        below = {
                            Preview(previews[t.id].orEmpty(), t.front?.cwd)
                            // Next to the name it would leave no room for it.
                            ReportPill(t.report)
                        },
                        onClick = { onTab(t) }, onLongClick = { onOptions(t) },
                        trailing = {
                            if (t.id == ws.active) Pill("Shown", goatty.accentTone)
                            IconAction(R.drawable.ic_ellipsis, "Tab options") { onOptions(t) }
                        },
                    )
                }
            }
        }
        if (ws.detached.isNotEmpty()) {
            SectionTitle("Detached")
            Group {
                for (t in ws.detached) {
                    Item(
                        t.label, t.front?.cwd?.let(::shortPath), detailLines = 1, leading = { ProgramTile(t.front?.icon ?: ProgramIcon.Terminal) }, onClick = { onReattach(t) },
                        trailing = {
                            ReportPill(t.report)
                            IconAction(R.drawable.ic_x, "End ${t.label}") { onEnd(t) }
                        },
                    )
                }
            }
        }
        if (loose.isNotEmpty()) {
            SectionTitle("In no tab")
            Group { for (r in loose) Item(r.name ?: r.title.ifBlank { r.process ?: "Shell" }, r.cwd?.let(::shortPath), detailLines = 1, leading = { ProgramTile(r.icon) }, onClick = { onSession(r) }) }
        }
        val others = hosts.filter { h -> h.host.id != DEMO && ws.hosts.none { it.hostId == h.host.id } }
        if (others.isNotEmpty()) {
            SectionTitle("New tab on another host")
            Group {
                for (h in others) {
                    Item(hosts.nameOf(h.host), icon = R.drawable.ic_server, onClick = { onHost(h) }) {
                        if (h.busy) Spinner() else Glyph(if (h.phase == Phase.Connected) R.drawable.ic_plus else R.drawable.ic_plug, null, 20.dp)
                    }
                }
            }
        }
    }
}

@Composable
private fun Preview(text: String, cwd: String?) {
    if (text.isBlank()) {
        if (cwd != null) Text(shortPath(cwd), color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        return
    }
    // ui-text: what the terminal shows, as it is
    Text(text, color = goatty.muted.c, fontFamily = Mono, style = MaterialTheme.typography.labelSmall, maxLines = 4, softWrap = false, overflow = TextOverflow.Clip)
}

/** What [TabMenu] can do; empty in pictures. */
class TabActions(
    val rename: () -> Unit = {},
    val duplicate: () -> Unit = {},
    val move: (Int) -> Unit = {},
    /** Null: it's the tab in front, or on another host. */
    val merge: (() -> Unit)? = null,
    val detach: () -> Unit = {},
    val detachOthers: () -> Unit = {},
    val detachHost: () -> Unit = {},
    val close: () -> Unit = {},
    val closeOthers: () -> Unit = {},
)

@Composable
fun TabMenu(tab: TabView, name: String, host: String?, at: Int, count: Int, severalHosts: Boolean, act: TabActions = TabActions()) {
    Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, bottom = 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        ProgramTile(tab.front?.icon ?: ProgramIcon.Terminal)
        Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
            Text(name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Facts {
                if (host != null) Fact(R.drawable.ic_server, host)
                tab.front?.cwd?.let { Fact(R.drawable.ic_folder_open, shortPath(it)) }
            }
        }
        if (count > 1) {
            IconAction(R.drawable.ic_arrow_left, "Move left", goatty.text.c, at > 0) { act.move(-1) }
            IconAction(R.drawable.ic_arrow_right, "Move right", goatty.text.c, at < count - 1) { act.move(1) }
        }
    }
    val red = goatty.dangerTone.text.c
    Column(Modifier.padding(horizontal = 12.dp), Arrangement.spacedBy(12.dp)) {
        Group {
            Item("Rename", icon = R.drawable.ic_tag, onClick = act.rename)
            Item("New tab in the same folder", icon = R.drawable.ic_folder_open, onClick = act.duplicate)
            act.merge?.let { Item("Bring into the tab in front", icon = R.drawable.ic_square_arrow_in_down_left, onClick = it) }
        }
        Group {
            Item("Detach", "Keeps running on the host", R.drawable.ic_archive, onClick = act.detach)
            if (count > 1) Item("Detach the others", icon = R.drawable.ic_archive, onClick = act.detachOthers)
            if (severalHosts) Item("Take this host out", "Its tabs keep running", R.drawable.ic_unlink, onClick = act.detachHost)
        }
        Group {
            Item("Close", icon = R.drawable.ic_x, iconTint = red, titleColor = red, onClick = act.close)
            if (count > 1) Item("Close the others", icon = R.drawable.ic_x, iconTint = red, titleColor = red, onClick = act.closeOthers)
        }
    }
}

/** The tab's panes as they lie, and what moves them. */
@Composable
fun PanesSheet(tab: TabView, canZoom: Boolean, onPane: (PaneSpot) -> Unit = {}, onAction: (String) -> Unit = {}) {
    val front = tab.front
    val several = tab.panes.size > 1
    Column(Modifier.padding(horizontal = 12.dp), Arrangement.spacedBy(12.dp)) {
        PaneMap(tab, onPane)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Big(R.drawable.ic_columns_2, "Split right", Modifier.weight(1f)) { onAction("split_right") }
            Big(R.drawable.ic_rows_2, "Split down", Modifier.weight(1f)) { onAction("split_down") }
            Big(R.drawable.ic_app_window, "Floating", Modifier.weight(1f)) { onAction("new_floating_pane") }
            if (canZoom) Big(R.drawable.ic_maximize_2, if (tab.zoomed) "Show all" else "Zoom", Modifier.weight(1f)) { onAction("toggle_pane_zoom") }
        }
        if (several) Group {
            val tiled = front?.floating == false && tab.panes.count { !it.floating } > 1
            if (tiled) {
                Item("Swap", icon = R.drawable.ic_arrow_left_right, trailing = {
                    IconAction(R.drawable.ic_arrow_left, "Swap with the pane to the left", goatty.text.c) { onAction("swap_pane_left") }
                    IconAction(R.drawable.ic_arrow_right, "Swap with the pane to the right", goatty.text.c) { onAction("swap_pane_right") }
                    IconAction(R.drawable.ic_arrow_up, "Swap with the pane above", goatty.text.c) { onAction("swap_pane_up") }
                    IconAction(R.drawable.ic_arrow_down, "Swap with the pane below", goatty.text.c) { onAction("swap_pane_down") }
                })
                Item("Rotate all", icon = R.drawable.ic_rotate_cw, trailing = {
                    IconAction(R.drawable.ic_rotate_ccw, "Rotate back", goatty.text.c) { onAction("rotate_panes_back") }
                    IconAction(R.drawable.ic_rotate_cw, "Rotate", goatty.text.c) { onAction("rotate_panes") }
                })
                Item("Same size for all", icon = R.drawable.ic_columns_2, onClick = { onAction("equalize_panes") })
            }
            Item(if (front?.floating == true) "Put it back into the tab" else "Float the pane", icon = R.drawable.ic_app_window, onClick = { onAction("toggle_pane_floating") })
            if (tab.panes.any { it.floating }) Item("Show or hide floating panes", icon = R.drawable.ic_window_restore, onClick = { onAction("toggle_floating_panes") })
            Item("Move to a new tab", icon = R.drawable.ic_square_arrow_out_up_right, onClick = { onAction("move_pane_to_new_tab") })
        }
        Group {
            Item("Move to another tab", icon = R.drawable.ic_square_arrow_out_up_right, onClick = { onAction("move_pane_to_tab") })
            Item("Bring another tab into this one", icon = R.drawable.ic_square_arrow_in_down_left, onClick = { onAction("merge_tab") })
        }
        if (several) Group {
            val red = goatty.dangerTone.text.c
            Item("Detach the pane", "Keeps running on the host", R.drawable.ic_archive, onClick = { onAction("detach_pane") })
            Item("Close the pane", icon = R.drawable.ic_x, iconTint = red, titleColor = red, onClick = { onAction("close_pane") })
        }
    }
}

/** Tap a pane to go there. */
@Composable
fun PaneMap(tab: TabView, onPane: (PaneSpot) -> Unit = {}) {
    BoxWithConstraints(Modifier.fillMaxWidth().height(190.dp).clip(MaterialTheme.shapes.medium).background(goatty.inset.c).padding(3.dp)) {
        for (p in tab.panes.sortedBy { it.floating }) {
            val on = p.session == tab.focused
            val waits = p.report?.state == ProgramState.BLOCKED
            Box(
                Modifier.offset(maxWidth * p.area.x, maxHeight * p.area.y).size(maxWidth * p.area.width, maxHeight * p.area.height).padding(2.dp)
                    .clip(MaterialTheme.shapes.small).background(if (on) goatty.accentSoft.c else if (p.floating) goatty.popover.c else goatty.control.c)
                    .border(if (on || waits || p.floating) 1.5.dp else 0.dp, if (waits) goatty.warning.c else if (on) goatty.accent.c else if (p.floating) goatty.border.c else goatty.control.c, MaterialTheme.shapes.small)
                    .clickable(onClickLabel = "Go to this pane") { onPane(p) },
                Alignment.Center,
            ) {
                Column(Modifier.padding(4.dp), Arrangement.spacedBy(4.dp), Alignment.CenterHorizontally) {
                    ProgramMark(p.icon, 18.dp, if (p.hidden) goatty.faint.c else goatty.text.c)
                    Text(p.label(), color = if (p.hidden) goatty.faint.c else goatty.text.c, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center)
                }
            }
        }
    }
}

@Composable
fun PickTab(merge: Boolean, tabs: List<TabView>, names: List<String>, onPick: (TabView?) -> Unit = {}) {
    Text(if (merge) "Bring which tab into this one?" else "Move the pane where?", Modifier.padding(start = 20.dp, end = 20.dp, bottom = 12.dp), style = MaterialTheme.typography.titleMedium)
    Column(Modifier.padding(horizontal = 12.dp), Arrangement.spacedBy(12.dp)) {
        if (!merge) Group { Item("A new tab", icon = R.drawable.ic_plus, onClick = { onPick(null) }) }
        Group { tabs.forEachIndexed { i, t -> Item(names[i], t.front?.cwd?.let(::shortPath), leading = { ProgramTile(t.front?.icon ?: ProgramIcon.Terminal) }, onClick = { onPick(t) }) } }
        if (tabs.isEmpty() && merge) Text("There's no other tab on this host.", Modifier.padding(8.dp), goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
    }
}
