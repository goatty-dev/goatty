# Workspaces

A workspace is a named set of tabs (each with its split tree), shared by every client window that shows it (#215). It's goatty's version of a tmux session, except that it spans hosts: one workspace holds the window's tabs on every host it has tabs on. tmux's "window" is a goatty **tab**, and goatty uses "workspace" so the name doesn't clash with OS windows or with tmux's windows.

```
workspace "api"            (a name: the window shows it on every host)
 ├─ goattyd (this computer) └─ workspace "api"  (lives on that daemon, joinable by any client)
 │                              └─ tab
 │                                  └─ pane (split tree)
 └─ goattyd (devbox)        └─ workspace "api"
                                └─ tab …
```

Each goattyd keeps its own workspaces; the ones with the same name on the hosts a window knows are one workspace to the user. If you only ever open tabs on one host, that's exactly one daemon workspace, as before.

Not to be confused with `crates/goatty-app/src/workspace/`, the GUI window's root view (`Workspace`). That module shows workspaces: `sync.rs` is the window's side of one host's workspace, `across.rs` makes them one workspace across hosts, and `switcher.rs` is their UI.

## The model

- Every goattyd has at least one workspace. A fresh daemon makes one named **Main** the first time a client asks. People who never make a second workspace never see any workspace UI.
- Extra workspaces are only made on purpose ("New workspace"). Nothing else makes one: not `--new`, not a second window, not a reconnect.
- A workspace ends with its last tab. Closing a host's last tab in a window just takes that host out of the window's workspace (its daemon workspace ends unless it's the host's only one). When that leaves the window without tabs, it shows its most recently active other workspace instead; with none, the window closes with its last tab. A workspace whose tabs are all detached keeps existing, and so does one no window shows while it still has running sessions. One whose sessions all ended while no window showed it is dropped.
- **Shared** between every window that shows a workspace: its tabs (order, names, which session is where), each tab's split tree, and its detached tabs.
- **Each window's own**, never shared: the active tab, the focused pane, zoom, scroll position, the window's size, which workspace it shows, and activity marks.
- **A workspace spans hosts** (`across.rs`). A window shows one workspace, by name, on every host it has tabs on. Switching swaps the tabs of every host: a host that has a workspace with that name (with tabs) shows it, and a host without one goes **dormant**. Its tabs are parked like a background workspace's, and the window shows nothing there until it switches to a workspace the host has, or a tab is opened there.
- **Which workspace a host joins:** a tab opened on a host (a new host, or a dormant one) lands in the window's workspace there: the host's workspace with that name, made (empty, with the new tab) when it has none. Otherwise a reopened window joins the one it last showed on that host (from `windows.json`) if it still exists, else the host's most recently active one. A first-time client lands in Main. Connecting never asks which one.
- Two daemon workspaces belong together only by their name, so renaming one renames it on every host the window knows, and a name that another workspace there already uses is refused.

## Lifecycle and windows

| Action | What happens |
|---|---|
| New window (`new_window`, Ctrl+Shift+N) | Another window on the **same workspace** (the active tab's host; tabs opened on other hosts there join the workspace of the same name), at the same tab. It doesn't make a workspace. |
| `--new`, `workspace.on_launch = new` | A window on the most recently active workspace, with a fresh tab added to it. |
| New workspace | An empty workspace on the active tab's host with one fresh shell in the focused pane's directory. This window switches to it (its other hosts go dormant until a tab is opened there), and other windows stay where they are. It's named "Workspace 2", "Workspace 3", … (a name none of the window's hosts uses), and the name is editable right away in the switcher. |
| Open in new window (switcher menu) | That workspace in a new window, with its tabs on every host, so two workspaces are on screen at once. |
| Close a workspace | Closes it on every host the window knows. An empty or detached one goes without asking. One with running shells asks once: **Move N tabs to *other*** (the default) or **Close them (ends N shells)**. Nothing is killed without that second choice. *Other* is the window's workspace, or the most recently active other one when closing the window's own. On a host without *other*, moving just renames the workspace to *other* there. The window's only workspace can't be closed. Closing never ends sessions on the daemon side: the client moves or ends them first, then `CloseWorkspace` forgets the workspace. |
| Detach some of a host's tabs | They become **detached tabs** of the workspace (every window showing it loses them) and their shells keep running. Ctrl+Shift+R, the "Undo" toast and the sessions picker bring them back (`AttachMode::Undetach`). Tabs detached together come back together. |
| Detach all of a host's tabs (detach host, last tab) | The window stops showing that workspace (`LeaveWorkspace`). The workspace stays on the host as it is, for any window to show. |
| Close a window | Like detaching all of its hosts: its workspaces stay. |
| Move a tab to another window (drag it out of its window and drop it on another, #463) | Dropped on a window showing the same workspace, the tab is there already: it moves to where it was dropped and is shown. On a window showing another workspace of that host, it moves into that one. On a window showing none there, that window joins the tab's workspace when it was the old window's last tab there (the old window leaves it), else it gets a new workspace with just that tab. Its sessions carry over without being attached again. A window whose last tab moves away closes. |
| Drop a tab outside every goatty window, or "Move to new window" | A new window with just that tab, in the same way: the tab's workspace when it was the old window's last tab on that host, else a new workspace with just that tab. |

## UI

- **One workspace:** no chip. "New workspace" and "Switch workspace…" are in the command palette and in the new-tab menu's "Workspace" submenu. There's no tutorial popup.
- **Two or more:** a chip at the left of the tab bar (at the top of the sidebar with vertical tabs) names the window's workspace. With two workspaces the tab bar shows even with one tab. The chip carries a dot when something happened in a workspace this window keeps in the background (the tabs' bell and activity marks rolled up, #122). Clicking it opens the switcher, and double-clicking renames.
- **The switcher** lists the window's workspaces (each name once, over all its hosts; workspaces with nothing in them are left out) with their tab counts, the hosts they have tabs on (when the window spans several), the rolled-up activity mark, a window icon when another window shows one, and a "New workspace" row. Arrows and Enter switch, F2 (or a double-click on the current workspace's row or on the chip) renames in place, Delete closes, and right-click opens Switch / Rename / Open in new window / Close.
- **Keys:** `next_workspace` / `previous_workspace` (Ctrl+Alt+PageDown / PageUp), `switch_workspace` (Ctrl+Alt+W), and `new_workspace`, `rename_workspace`, `close_workspace` (unbound). All of them can be rebound on the Keyboard page ("Workspaces" group). Next/previous pass the key through to the shell when there's only one workspace.
- **Settings → Tabs & panes → When goatty starts** (`workspace.on_launch`): "Restore every window" (each window joins its last workspaces on every host), "Restore this computer's tabs" (this computer's most recently active workspace), "Start a new session" (a new window on the most recently active workspace, with a fresh tab).
- **Sessions picker** (`list_sessions`): each workspace on the host (show it), its detached tabs ("Reattach N tabs detached from …"), then a new session, every detached session that no workspace shows, and the sessions one by one.
- **CLI:** `goattyd workspaces` lists the daemon's workspaces with their tabs, sessions and the windows showing them.

## Sync

The layout is opaque to the daemon: client JSON (`workspace/saved.rs`, format version 2) with a stable random id per tab. The daemon keeps a workspace's name, JSON, sessions, tab count, a **revision**, an activity order, and the windows (`(connection, view)`) that show it (`goatty-daemon/src/workspaces.rs`).

- **Optimistic, revisioned saves.** `SaveWorkspace` carries the revision the edit was made on. If the daemon has a newer one, the reply is `Conflict` with the newest layout. The window merges its own edit into it and saves again. Edits happen at human speed, so this is rare.
- **Merging** (`saved::merge`) works per tab id, from three layouts: the base the window last heard, its own, and the daemon's. A change on one side wins over no change on the other. A tab closed on either side is gone. Tabs added on either side are kept next to the tab before them. Mine's order wins if mine reordered. When both sides changed a tab's splits, mine wins, and the panes theirs added or closed are added or removed in it. Each session ends up in one tab. Float noise in split sizes doesn't count as a change (`same_tree`), so saves don't ping-pong.
- **Live sync.** After every accepted save, the daemon sends `LayoutChanged { by, layout }` once to every connection with another window on that workspace. That includes the saver's own connection when another window of the same process shows it. `by` keeps it from going back to the saver. The window merges it the same way and applies it with `Workspace::reconcile`: panes are kept by session id (also ones a parked workspace of this window still holds), new sessions are attached off the UI thread (no save while they attach, so their tabs don't look closed; after a dropped link or a timeout they're attached again rather than taken for closed), and removed ones are let go. Its active tab, focus, zoom and activity marks stay. A change waits while a divider is being dragged, and split sizes are saved when the drag ends.
- **List changes** (`WorkspacesChanged`) go to every connection that listed or joined workspaces whenever one is made, renamed, closed, ended, or shown or left by a window. Every list carries a version (`seq`, bumped by every change to it), and a list older than one already heard is ignored: it was sent before this window joined a workspace made just now. When the workspace a window shows is gone from the list (closed elsewhere), the window switches to the host's most recently active other workspace, or drops that host when none is left.
- **Reconnect.** `Connection` remembers each view's workspace and joins it again after the link comes back (`WorkspaceEvent::Rejoined`). The window then merges and saves what it changed while offline.
- **Background workspaces stay subscribed.** Switching away parks the left workspace's tabs (`sync::Parked`): their sessions stay attached and keep feeding their mirror terminals, without rendering, so bells, finished commands and output still mark the switcher. Coming back is a join round trip, with no re-attach. A parked workspace never takes a session's size, because its panes aren't laid out. Size control is taken as usual once its tabs are visible again.
- **Two windows of one goatty process on one workspace** share each session's client-side `Session` (one subscription per session and connection): each view has its own wake-up, UI-event cursor and CWD-change count, and the view that last had focus sets the size (`Session::may_resize`; a parked view gives it up). A session comes with one view claimed for whoever attached or looked it up (under the lock that guards detaching), a pane takes that claim over, and the session is detached when its last view lets go (`Session::release_view`).

Two limits remain when two windows of the same process show the same tab at once, because they share one mirror terminal. They scroll together. If both ask the managed zsh for the command line at the same moment, both get whichever answer comes first.

## Compatibility

Workspaces replaced the exclusive window layouts of protocol v8/v16. This was a breaking change on purpose (nobody had installed goatty yet):

- `MIN_PROTOCOL_VERSION` is 17. The v8/v16 layout messages are retired in place (`Retired…` variants keep their slots), so `Hello`, `ListSessions`, `Restart` and `Shutdown` keep their index. A new client can therefore still restart or stop a daemon down to v10 (`ADMIN_MIN_PROTOCOL_VERSION`, `Control::connect_admin`). The connect screen restarts an older local daemon right away, because its sessions carry over, and offers "Update and restart" for a remote one, without the "ends the sessions" warning.
- `windows.json` is version 2. A version-1 file is dropped.
- The restore state (`<socket>.restore/state.json`, format 3) carries workspaces in a new `workspaces` field and drops what an older build wrote in `layouts`. A restart refuses to hand the sessions to a build that reads format 2, since that build would drop the workspaces.

## Cost (`netbench`, i7-14700HX)

Measured with `cargo run --release -p goatty-daemon --example netbench [proxy | delay 50]`. The `SYNC_TABS` and `BG_PANES` env vars set the size of each phase.

| | local socket | `goattyd proxy` | 50 ms RTT |
|---|---|---|---|
| Save, 20 tabs (1.1 KB): round trip p50 / p90 | 0.050 / 0.231 ms | 0.040 / 0.051 ms | 51.0 / 51.3 ms |
| …another window has it, p50 / p90 | 0.043 / 0.112 ms | 0.037 / 0.048 ms | 50.9 / 51.2 ms |
| Save, 200 tabs (10.9 KB): round trip / other window, p50 | 0.082 / 0.081 ms | | |
| 8 background panes printing a line every 100 ms | 4.7 KB/s, 0.3 % of a core | 4.7 KB/s, 0.3 % | 4.7 KB/s, 0.2 % |
| 32 such panes | 18.8 KB/s, 1.2 % of a core | | |

A save costs about one round trip, and the other window hears it in the same round trip, since the broadcast leaves before the reply. A busy background workspace costs what its mirror terminals cost to parse. A flooding one is bounded like any other subscription by flow control (§4 of `remote-architecture.md`: the contended-echo numbers there are the worst case).
