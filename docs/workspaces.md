# Workspaces

A workspace is a named set of tabs (each with its split tree) that spans hosts, shared by every client window that shows it (#215). It's goatty's version of a tmux session, except one workspace holds a window's tabs across every host participating in it. tmux's "window" is a goatty **tab**, and goatty uses "workspace" so the name doesn't clash with OS windows or with tmux's windows.

```
workspace "api"   (identified by a stable WorkspaceUid across hosts)
 ├─ goattyd (this computer) └─ slice (uid, name, peers, layout)
 │                              └─ tab
 │                                  └─ pane (split tree)
 └─ goattyd (devbox)        └─ slice (uid, name, peers, layout)
                                └─ tab …
```

Each `goattyd` keeps its own slice of a workspace (`goatty-daemon/src/workspaces.rs`), keyed by a stable 128-bit `WorkspaceUid` (protocol v20). The client keeps an app-global workspace catalog (`workspace/store.rs`, `$XDG_STATE_HOME/goatty/workspaces.json`) remembering each workspace's UID, latest LWW name, and host memberships across windows and restarts.

Not to be confused with `crates/goatty-app/src/workspace/`, the GUI window's root view (`Workspace`). That module shows workspaces: `sync.rs` is the window's side of one host's slice, `store.rs` is the persistent app-global catalog, `multi.rs` coordinates multi-host switching/renaming/closing and cross-machine peer discovery, and `switcher.rs` is their UI.

## The model

- Every goattyd has at least one workspace. A fresh daemon makes one named **Main** with the canonical `WorkspaceUid::MAIN` the first time a client asks. People who never make a second workspace never see any workspace UI.
- Extra workspaces are only made on purpose ("New workspace"), each getting a fresh random `WorkspaceUid`. Nothing else makes one: not `--new`, not a second window, not a reconnect.
- A workspace ends with its last tab. Closing a host's last tab in a window just takes that host out of the window's workspace (its daemon slice ends unless it's the host's only one, and the host is removed from that workspace in `workspaces.json`). When that leaves the window without tabs, it shows the most recently active other workspace instead; with none, the window closes with its last tab. A workspace whose tabs are all detached keeps existing, and so does one no window shows while it still has running sessions. One whose sessions all ended while no window showed it is dropped.
- **Shared** between every window that shows a workspace: its tabs (order, names, which session is where), each tab's split tree, its detached tabs, its LWW name, and its peer host hints.
- **Each window's own**, never shared: the active tab, the focused pane, zoom, scroll position, the window's size, which workspace it shows, and activity marks.
- **A workspace spans hosts** (`multi.rs`, `store.rs`). A window shows one workspace, by `WorkspaceUid`, across every host that participates in it. Switching swaps every host: hosts with a slice for that `WorkspaceUid` show it (joining in the background without stealing focus), and hosts without one go **dormant** (their tabs parked with sessions still attached for activity marks and instant switching back). Because host memberships live in `workspaces.json`, quitting while a host is dormant never forgets it.
- **Which workspace a host joins:** opening a host in an existing window (`Join(None)` / `New`, or connecting to a fresh daemon from the host switcher) joins or creates the **window's active workspace** (`WorkspaceUid`) on that host, so a fresh daemon opens its tab right in the workspace the user is working in rather than silently in Main. Reopened windows restore their saved `WorkspaceUid` (`windows.json` v3). A first-time window lands in the daemon's most recently active workspace (Main on a fresh daemon).
- **LWW renames:** renaming a workspace stamps `name_updated_at` (unix ms), updates `workspaces.json` and every connected host, and automatically converges any offline host by `WorkspaceUid` the next time it connects.
- **Cross-machine peer discovery (`SetWorkspacePeers`):** each participating daemon stores lightweight `WorkspacePeer` hints (host id, label, Tailnet DNS, SSH alias, tab count) of the other hosts in that workspace. When another goatty instance connects to one host in the workspace:
  - **Local**, **already-connected**, and **paired Tailnet** peer hosts auto-connect in the background and join the workspace's `WorkspaceUid`.
  - **Unconnected SSH**, **unconfigured**, or **offline** peer hosts never trigger blind SSH connections; they appear as **click-to-connect ghost pills** in the tab bar / sidebar (with a hover `×` to dismiss them for that workspace).
  - A peer that is another route to a host the window has already (`routes::same_host`) is that host, not another peer.
  - A peer counts only while it has tabs there (`WorkspacePeer::tabs` above 0). When a host's last tab in a window is closed, or its tabs are detached while others stay, the hosts forget each other (`Workspace::host_left`), so neither brings the other back later. A list from before that doesn't either (`left_peers`), and hosts still being connected to stay published (`coming_peers`).
- **Every host's Main has the same uid** (`WorkspaceUid::MAIN`), so the uid alone doesn't say that two of them are one workspace. They're one when they were brought together:
  - On the desktop, a host's Main belongs to the window's if it was shown there, if tabs were moved into it from there, or if a host already shown names it as a peer (`Workspace::belongs`). `workspaces.json` lists a host under Main only once a window showed it, and those entries never bring a host back: only the daemons' peers do.
  - In the mobile apps, two Mains are one when both have tabs and name each other (`Catalog::link_mains`). Each host's Main has an id of its own in the app (`main_of`), translated at the wire (`Catalog::wire_uid`), so unrelated ones are separate cards.

## Lifecycle and windows

| Action | What happens |
|---|---|
| New window (`new_window`, Ctrl+Shift+N) | Another window on the **same multi-host workspace**, with all of its hosts, at the active tab. It doesn't make a workspace. |
| `--new`, `workspace.on_launch = new` | A window on the most recently active workspace, with a fresh tab added to it. |
| New workspace | A new workspace (fresh random `WorkspaceUid`) on the active tab's host with one fresh shell in the focused pane's directory. This window switches to it and parks every other host's tabs so the new workspace starts clean; other windows stay where they are. It's named "Workspace 2", "Workspace 3", … (free across `workspaces.json` and all live hosts), editable right away in the switcher. |
| Open in new window (switcher menu) | That workspace in a new window, with its tabs on every host, so two workspaces are on screen at once. |
| Close a workspace | Closes it across `workspaces.json` and every connected host. An empty or detached one goes without asking. One with running shells asks once: **Move N tabs to *other*** (the default) or **Close them (ends N shells)**. Nothing is killed without that second choice. *Other* is the window's workspace, or the most recently active other one when closing the window's own. Dormant/background hosts move their tabs on the daemon in the background without needing to be shown first. The only workspace can't be closed. Closing never ends sessions on the daemon side: the client moves or ends them first, then `CloseWorkspace` forgets the workspace. |
| Detach some of a host's tabs | They become **detached tabs** of the workspace (every window showing it loses them) and their shells keep running. Ctrl+Shift+R, the "Undo" toast and the sessions picker bring them back (`AttachMode::Undetach`). Tabs detached together come back together. |
| Detach a pane (a split or floating pane: its menu, `detach_pane`, Shift+click on a floating pane's close button) | It becomes a detached tab of the workspace on its own, brought back like the tabs above (as a tab, not floating). |
| Close a pane or tab that runs a program | `panes.close_running` (Settings → Tabs & panes): ask (Close / Detach / Cancel), detach, or close. "Don't ask again" in the dialog makes the button picked the setting. Detach asks anyway for a local shell. Idle shells close without asking. |
| Focus follows mouse | `panes.focus_follows_mouse` (Settings → Tabs & panes, off by default): moving the pointer over a split or floating pane focuses it (bringing an overlapped floating pane to the front). Skips while dragging, while a button is held, while an overlay/menu is open, or while the window is inactive. |
| Detach all of a host's tabs (detach host, last tab) | The window stops showing that workspace (`LeaveWorkspace`). The workspace stays on the host as it is, for any window to show. |
| Close a window | Like detaching all of its hosts: its workspaces stay. |
| Drag a tab out of its window and let go anywhere outside it (#463), or "Move to new window" (the tab's menu, the palette) | A new window with just that tab, its splits, floating panes, name and focus: the tab's workspace when it was the old window's last tab on that host, else a new workspace (fresh `WorkspaceUid`) with just that tab. Its sessions carry over without being attached again. Let go over another goatty window, it tears off the same way: a tab never moves into a window that's open already (#660). A window's only tab doesn't move. |
| Drag a tab onto the workspace chip (two or more workspaces) | The switcher opens as a drop target. Let go on another workspace's row and the tab moves into that workspace on its goattyd, its sessions still running; on "New workspace", into a new one. The tab's menu has the same as "Move to workspace". |

## UI

- **One workspace:** no chip. "New workspace" and "Switch workspace…" are in the command palette and in the new-tab menu's "Workspace" submenu. There's no tutorial popup.
- **Two or more:** a chip at the left of the tab bar (at the top of the sidebar with vertical tabs) names the window's workspace. With two workspaces (or click-to-connect ghost peer pills) the tab bar shows even with one tab. The chip carries a dot when something happened in a workspace this window keeps in the background (the tabs' bell and activity marks rolled up, #122). Clicking it opens the switcher, and double-clicking renames.
- **The switcher** lists every multi-host workspace (by `WorkspaceUid`, over `workspaces.json` and all live hosts; empty workspaces are left out except the current one) with their summed tab counts, the rolled-up activity mark, a window icon when another window shows one, and a "New workspace" row. Arrows and Enter switch, F2 (or a double-click on the current workspace's row or on the chip) renames in place, Delete closes, and right-click opens Switch / Rename / Open in new window / Close.
- **Ghost peer pills:** unconnected SSH, unconfigured, or offline peer hosts in the current workspace appear as muted colored host chips in the tab bar / sidebar (and collapsed rail). Clicking connects that host into the current workspace (`AttachMode::JoinUid`); clicking `×` hides it for this workspace.
- **Keys:** `next_workspace` / `previous_workspace` (Ctrl+Alt+PageDown / PageUp), `switch_workspace` (Ctrl+Alt+W), and `new_workspace`, `rename_workspace`, `close_workspace` (unbound). All of them can be rebound on the Keyboard page ("Workspaces" group). Next/previous pass the key through to the shell when there's only one workspace.
- **Settings → Tabs & panes → When goatty starts** (`workspace.on_launch`): "Restore every window" (each window joins its last workspace across its hosts), "Restore this computer's tabs" (this computer's most recently active workspace), "Start a new session" (a new window on the most recently active workspace, with a fresh tab).
- **What reopens** (`windows.json`): every window that was open when goatty quit, crashed or lost power. Closing a window forgets it, except the last one: that comes back with the next launch, unless another window (of any goatty process) is or gets opened before that (`WindowRecord::closed`). Closing a window keeps its tabs in the workspace; only closing the tabs ends them. All of these files are synced to the disk with their directory (`store::replace_durably`), so a power cut doesn't bring back an older state.
- **Sessions picker** (`list_sessions`): each workspace's detached tabs ("Reattach N tabs detached from …"), then a new session, every detached session that no workspace shows, and the sessions one by one. A session is called what its tab is: the name the tab was given, else the pane's title (`workspace::session_label`). Workspaces themselves aren't listed (the switcher does that); opening a session shows the workspace it's in.
- **CLI:** `goattyd workspaces` lists the daemon's workspaces with their tabs, sessions, peer hosts, and the windows showing them.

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

- `MIN_PROTOCOL_VERSION` is 20 (`PROTOCOL_VERSION = 20`). v20 adds `WorkspaceUid`, LWW `name_updated_at`, comparable unix-ms `active` timestamps, and `peers` (`SetWorkspacePeers`) to workspaces. `Hello`, `ListSessions`, `Restart` and `Shutdown` keep their indices, so a new client can still restart or stop any daemon down to v10 (`ADMIN_MIN_PROTOCOL_VERSION`, `Control::connect_admin`). The connect screen restarts an older local daemon right away (carrying sessions and workspaces over via `#[serde(default)]` on `SavedWorkspace`, upgrading "Main" to `WorkspaceUid::MAIN`), and offers "Update and restart" for a remote one without ending sessions.
- `windows.json` is version 3 (adds `workspace: WorkspaceUid`). `workspaces.json` is version 1 (app-global multi-host workspace catalog).
- The restore state (`<socket>.restore/state.json`, format 3) carries `uid`, `name_updated_at` and `peers` with `#[serde(default)]`, so restarting from a pre-v20 format-3 daemon preserves sessions and upgrades existing workspaces seamlessly.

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
