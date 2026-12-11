# Profiles and settings (Stage 4)

The profile is the source of truth for everything goatty manages. The settings window edits it; files stay inspectable JSON. Code: `crates/goatty-config` (model, store), `crates/goatty-shell` (`generation`, `service`), `crates/goatty-app` (`settings`, `settings_window`, `ui`).

## Two documents: client and host (#14)

| Document | File (`$XDG_CONFIG_HOME/goatty/`) | Lives on | Contains |
|---|---|---|---|
| `ClientSettings` | `settings.json` | the machine running the window | font (terminal and interface), theme, cursor, padding (one number, or `{top, right, bottom, left}`), background opacity/blur (`terminal.translucent_chrome`: the tab bar, sidebar and title bar follow the opacity too, on by default), corner roundness (`window.roundness`: percent of the default radii, 0 square to 200), renderer, keybindings, links, paste, selection (`selection.auto_copy`: copy to the clipboard when you select, with a toast; `selection.clear_after_copy`: unselect afterwards; `selection.primary`: the Linux primary selection), clipboard (`clipboard.programs`: what happens when a program sets the clipboard over OSC 52: `notify`, `quiet` or `deny`), workspace (on launch), tab group colors per host (`tabs.host_colors`: a theme color's name or `#rrggbb`, by the host's name as its tab group shows it), ssh hosts (added hosts, plain SSH per host, list `~/.ssh/config`, open hosts in a new window or tab, local echo prediction `ssh.local_echo`), debug |
| `HostSettings` | `host.json` | each machine running a goattyd | shell program, managed zsh and its features, user dotfiles and the import of what they set up, prompt, history. On a host that follows the shared shell config (#313), everything but the machine-only values is resolved from `shared.json` |

The split follows where a setting takes effect. The window draws text, so fonts and colors are the client's. Shells run on the daemon's host, so their configuration belongs to that host. A remote host keeps its own `host.json`, and the settings window edits it through the protocol. Connecting to a different host shows that host's shell settings.

## The store

`goatty_config::store` reads and writes both documents:

- **Lenient load.** A missing file means defaults. Invalid JSON means defaults plus an issue, and the file is left as it is. An invalid value (`"size": "big"`, an unknown enum variant, a negative `u32`) reverts *that value* to its default and becomes an `Issue { path: "font.size", message }`. Every other value is kept. This uses `serde_path_to_error` in a loop: deserialize, find the failing path, put the default back there, retry.
- **Unknown keys** (for example, written by a newer goatty) are reported and kept. Saving puts them back. Maps with user-chosen keys (`keybindings`) are exempt (`Document::OPEN_MAPS`).
- **Versions and migrations.** Each document has a `"version"`. Older versions run through `Document::migrations()`, a list of `(from_version, fn(&mut Value))`. A newer version is read as well as possible and flagged.
- **Validation.** `Document::validate` clamps ranges (font size 6–48, line height 1–2, padding 0–48, opacity 0.1–1, history 100–10M), reports unknown theme and action names, and drops empty values.
- **Sparse save.** Only values that differ from the defaults are written, so improved defaults reach everyone who never changed that setting. The previous file goes to `backups/<name>-<unix time>.json` (newest 20 kept), and the new one replaces it atomically (temp file + rename). Unchanged content isn't rewritten.
- **Environment overrides.** `GOATTY_*` variables apply on top for one run and are never saved. `ClientSettings::ENV_KEYS` / `HostSettings::ENV_KEYS` say which settings each one replaces, so the settings window can mark those rows.
- **Checks against the machine.** Some values parse but can't work here: `ClientSettings::check_environment` reports a `font.family` or `font.ui_family` that isn't installed (or no installed `font.fallbacks` / custom `font.ui_fallbacks`) and a `links.file_opener` program that isn't on PATH; `ThemeLibrary::check` reports unknown `theme.name`, or `theme.light` *and* `theme.dark` when following the system (the unused one too). On the host, `HostService` adds a `shell.program` that isn't installed there and plugin settings that don't fit their schema. These are issues like any other; nothing is rewritten. `goatty settings validate` makes the same checks without a window: it lists the installed fonts with fontdb (`fonts::installed_families`, each face's first family, as GPUI's Linux text system names them) and skips the font checks when it finds none. Entries of `ssh.hosts` that loading drops (a host ssh can't take, one listed twice) show in a banner over the Hosts page's list, which can save the list without them.

### Where problems show up

- **On the row** (#53): each settings row knows the keys it edits (`settings_window/search.rs`, `Entry::keys`). An issue whose path is that key or inside it (`terminal.padding.top` → Padding) shows as a warning line under the row's description. A row whose setting a `GOATTY_*` variable replaces says "Set by GOATTY_FONT_SIZE for this run" and its control is disabled. Host pages show a banner only for problems no row on that page covers. Host issues travel as text (`path: message`) and are read back with `Issue::parse`; an issue about a value changed in the unapplied draft is hidden.
- **Troubleshooting page:** a summary on top, then every problem (this computer's and the host's) with the setting it's about, a "Show" button that jumps to the row, and "Copy all", which copies them as text for a bug report.
- **Toast** (#85): when goatty starts with problems, or a reload of `settings.json` or `themes/` brings new ones (an edit in an editor), a warning toast keyed `settings.issues` shows the first one, with "Open settings" (opens the settings at that row, else Troubleshooting) and "Copy" (this computer's report only; Troubleshooting's "Copy all" has both). Fixing the last problem replaces it with "The settings on this computer are fine again". New problems in the host's `host.json` (seen when the settings window loads it again) get their own warning toast keyed `settings.host.issues`, with the same buttons, and an all-clear when the last one is gone. Edits made in the settings window are announced too (a live preview isn't: the change is announced when it's saved). A failed save shows an error toast with the reason.

## The same shell on every host (#313)

goatty's point is one shell config on every machine you use. Every host setting resolves as **defaults ← shared ← this host's override**. Model and merge: `goatty_config::shared`; on a host: `goatty_shell::shared`; the GUI: `goatty-app/src/shared_sync.rs` and the settings window's scope picker (`settings_window/scope.rs`).

| Layer | What | Where it lives |
|---|---|---|
| **Shared** | Everything in `host.json` that isn't machine-specific (prompt, aliases, snippets, expansions, history, managed zsh features, plugin settings) and the registry plugins (id → version, registry, the registry keys it was approved with) | `shared.json` next to `host.json` on every daemon, merged both ways |
| **Override** | A shared setting set to another value on one host, or removed there (`null`) | In the shared document, under that host's id: any machine can see and edit any host's overrides, also while that host is offline |
| **Machine-only** | Settings that name files or programs of one machine (`HostSettings::MACHINE`, `scope = machine`): its shell program (`shell.program`), the import of what its dotfiles set up (`shell.import`), the PATH folders goatty adds (`shell.path`), whether its own startup files run in goatty's shell (`shell.zsh.user_env`, `shell.zsh.user_rc`, `shell.powershell.user_profile`) and its editor (`shell.editor`) | That host's own `host.json`, never synced or exported |

**The document.** `shared.json` maps keys to signed entries `{key, value | deleted, hlc, device, parents?, sig}`: `set/<path>` (a setting; maps such as aliases, snippets and plugins merge per entry, lists such as `shell.path` are one value), `host/<id>/<path>` (an override), `member/<id>` (whether a host follows), `trust/<device>`, `plugin/<id>`, `name/<id>`. Paths are dotted, with `.` and `~` inside a segment written `~1` and `~0`. Host and device ids are ed25519 public keys: the device key goatty-net already uses for pairing (`device.key` in goatty's data dir, made on first use, also on SSH-only setups). On a GUI computer the local goattyd and the window share it.

**Merge & causal conflict detection (#382).** For each key the document keeps the newest entry per device; merging is commutative, associative and idempotent (property tests in `shared.rs`). Every new entry records its causal `parents` (the prior accepted `(hlc, device)` entries observed for that key, signed under `goatty-shared/2`; legacy v1 entries without `parents` remain valid and use LWW fallback). When one entry causally descends from another, it fast-forwards cleanly even under clock skew. When two trusted devices concurrently edit the same key to different values (neither descends from the other), `apply_shared` preserves each host's current value safely instead of silently overwriting it, shows one non-blocking toast, and lists the conflicting keys side by side in **Settings → Sync** with one-click resolution (**Keep X**, **Keep Y**, **X shared, Y only on host**, and bulk **Keep all from X**), signing a resolution entry that supersedes all conflicting parents across every host. Legacy LWW losers from older entries are still recorded in `generations/<n>/info.json` (`changes.overridden`, #323). Resetting a setting leaves a deletion marker.

**Trust & read-only discovery (#382).** Every entry is signed by the device that made it, and entries whose signature doesn't verify are dropped. A machine counts entries only from devices it trusts: its roots (`shared-trust.json`, never synced) plus every device a trusted device vouched for with `trust/<device>` (a device's entries about itself don't count, and a revocation counts when its signer was trusted first, so the computation always ends). An untrusted device's entries are stored and relayed but never win. Connecting to a host runs **read-only discovery** (`Status` + `Pull`, `host_shared::inspect`) first and never sends `Trust` or `Push` to undecided, separate, or foreign hosts (nor on a fresh un-synced client). A host's own key may set that host's overrides (edits made there without a GUI) and nothing else.

**Exchanges.** Daemons never talk to each other. A client runs read-only discovery when a tab connects or reconnects, and pushes (`host_shared::push_selective`) only to confirmed members of this computer's active sync group (or explicit targets of a user action). A host whose last apply failed applies again on the next exchange. A change made on the laptop reaches the desktop through any server both of them connect to.

**Applying.** A host that follows applies changes itself (`HostService::apply_shared`): it installs or updates the shared plugins its registry vouches for (skipping any plugin currently in conflict), uninstalls plugins the shared config removed (not ones installed from a folder), reports the rest as needing review, resolves its settings while preserving current values for any conflicted keys (`resolve_preserving`), builds a validated generation and asks idle shells to reload. This works without a GUI (`goattyd sync apply`).

**Opt-in membership (#382).** Fresh installations start local-only (`member = None`) and never auto-seed on startup or auto-join newly installed daemons (the `goattyd` install prompt includes a single opt-in `Sync shell config to <host>` toggle when this computer already follows a shared config). Connecting shows at most **one** sticky toast per new host/group:
- New client connecting to a host that already carries a shared config (even while the originating device is offline): **Use your shared shell config from `<host>`?** — one click trusts the active signers, joins this computer, and adopts the shared config without seeding defaults (or keeps local changes as overrides, or keeps separate).
- Synced client connecting to an undecided host: **Sync shell config with `<host>`?** — sync (keeping differences as overrides, or replacing) or keep separate (`member/<host> = false`).
- Neither machine synced yet: **Sync shell config between This computer and `<host>`?** — choose which side to start from or keep separate.
Decisions are keyed by host/group identity (never config hash) and stored in `shared.json` (`member/<host>`) or `shared-client.json` (`declined_hosts`/`declined_groups`), while dismissing snoozes for the session, so local edits and reconnects never re-ask.

The settings in #534's list (`shell.path`, the three startup-file switches, `shell.editor`) were shared before. Resolving ignores old `set/` and override entries for them and keeps each host's own value from its `host.json` (what it last applied), so a follower keeps what it had; new clients just stop signing entries for them. An older goattyd still treats them as shared: a change made on it (`goattyd settings set`) shows up as that host's own change on Sync.

**Edits (#534).** A page or host section that holds shared settings has an **Applies to** picker in its header (or heading) when the active tab's host follows the shared config: **All synced hosts (N)** (edits sign causally tracked `set/` entries), then under *Only one host* the active tab's host first ("· this tab") and the other members, each with a status dot (online, waiting, offline; an offline host's overrides wait until it connects); a change there signs an override for that host. Hosts that don't follow aren't listed, and devices known only from pairing or discovery never are. **Manage sync…** at the bottom opens Sync. It opens on All synced hosts when the active tab's host follows; when it doesn't, the header shows the pill "On devbox · not synced" with a link to Sync, and pages with only machine settings or one host's status (Environment, Troubleshooting) show the plain pill "On devbox". The scope can't change while changes are unapplied. **Machine settings always edit the active tab's host**, in every scope, and their rows carry an "Only on devbox" chip where the picker is shown; they're never disabled because of the picker. Applying signs the shared part and writes the machine part to that host's own `host.json` (`scope::write_machine`). The plugin install review and a plugin's page say where a change reaches ("Installs on all synced hosts", "only on devbox"). When this computer isn't a member, the shell pages show a non-intrusive banner if an unadopted shared config was seen on a connected host. **Settings → Sync** starts with whether this computer syncs (one sentence, with **Sync now**, or "Not syncing yet" with what syncing does and how to start), then conflicts, then the hosts, then what waits for you (devices to trust, changes made on a host without a GUI). Host rows there show honest badges (**Synced**, **Shared config available**, **Waiting to sync**, **Separate**, **Not synced**, **Offline**), inline **Use config** / **Keep separate** buttons (**Trust & merge** instead of **Use config** when this computer already follows another group's config: the groups merge and differing keys show up as conflicts; neither side's config is pushed over the other), and an inline direction choice when enabling sync between differing hosts. Apply refuses to sign a shared edit over a key another device changed while the draft was open (discard to see the new value), and refuses to share at all once this computer has stopped following the shared config.

**Migration.** The old push sync's choices are read once (`goatty_config::shared::ClientState::migrate`, `$XDG_STATE_HOME/goatty/shared-client.json`): hosts set to always sync, or synced before (`shell-sync.json`), join and keep their differences when next met; hosts set to never sync stay separate. `ssh.sync` and `ssh.hosts[].sync` are dropped from `settings.json` (version 4).

**Older daemons.** A goattyd with protocol v17 or older keeps the push sync (#159, `goatty_shell::sync`, `goatty-app/src/shell_sync.rs`): when the setup here differs, a toast offers **Sync**, **Always sync this host** or **Not now** (hosts that follow are synced without asking). It copies this computer's `host.json` (without machine-only values), its registry plugins (same signed registry and version, never downgraded) and goatty's tools there, and uninstalls nothing.

## Applying host settings: generations

Host settings compile into shell configuration. `goatty_shell::generation`:

1. Render the startup files from the settings (`zsh::render`: `settings.zsh`, `starship.toml`, static `.zshenv/.zprofile/.zshrc/integration.zsh`).
2. If the active generation has identical files *and* the same settings snapshot, do nothing.
3. Otherwise write `generations/.build-<pid>/` with `zsh/`, `host.json` (the snapshot, without env overrides) and `info.json`.
4. Validate with `zsh -n` on every startup file. On failure, discard the build: nothing changes.
5. Rename the build to `generations/<n>` and switch `current` to it by renaming a new symlink over the old one (atomic).
6. Keep the newest 10.

Sessions get `ZDOTDIR=~/.local/share/goatty/current/zsh`. Paths written into the config go through `current`, so the files don't depend on the generation number. Builders lock `generations/.lock` (`File::lock`), so goattyd, `goatty --local` and the CLI can't race.

**What each generation changed** (#55, `goatty_shell::history`): `info.json` records the generation that was active when it was built (its *base*; after a rollback that isn't `n-1`), what changed against it and an optional name. The changes are the settings that differ between the two `host.json` snapshots, compared with every default filled in (so `history.size 100000 → 5000` shows whether or not either file spelled the value out; unknown keys don't count), plugins whose files came or went, how many generated files differ, and the goatty version when another one built the base. They're computed at build time, so they survive the base being pruned. Generations from before #55 get theirs computed on the fly against `n-1` while it's kept.

The one-line summary stays short on purpose: one or two short changes are listed (`history.size 100000 → 5000`, `starship off`), anything more is counted with where it happened (`5 changes: history, aliases, eza`). `From 3: …` marks a generation built after rolling back to 3. Nothing changed but files: `2 generated files changed`. The full list and the generated-file diff against the base are one click away.

**Names** (`generations/<n>/info.json` `name`, at most 60 characters) make rollback targets recognizable ("before trying fish"). Naming rewrites `info.json` atomically under the build lock and touches nothing else; a rolled-back-to generation keeps its name.

**Rollback** switches `current` to an older generation *and* restores its `host.json` snapshot as the settings file (backing up the current one). Without restoring the settings, the next session would rebuild from the newer settings and undo the rollback.

**Apply order** (`HostService::set`): parse leniently → compute the diff against the active generation → build + validate + activate → save `host.json`. A configuration that doesn't validate is rejected before the file is touched.

## Protocol (v4, shared config v18)

| Request | Reply | Notes |
|---|---|---|
| `GetHostSettings` | `HostSettings { json, issues, env_overrides, generation }` | `json` is the stored document |
| `SetHostSettings { json, apply }` | `HostSettingsApplied { issues, diff, applied, generation }` | `apply: false` = validate + preview only |
| `ListGenerations` | `Generations { list }` | |
| `Rollback { generation }` | `HostSettings` | `None` = the previous one |
| `SetPalette { session, colors }` | – | 21 `0xRRGGBB`: ANSI 16, fg, bg, cursor, selection fg/bg |
| `ReloadShells` | `ShellsReloaded { count }` | v4: ask the running managed shells to restart with the active generation |
| `Shell` `{"op": "generations"}` | `{"kind": "generations", "list": [Entry]}` | v9 JSON (`goatty_shell::setup`): number, age, active, name, changes. The GUI falls back to `ListGenerations` for an older goattyd and then shows numbers and ages only |
| `Shell` `{"op": "name_generation", number, name}` | `{"kind": "done"}` | `name: null` or blank removes it |
| `Shell` `{"op": "generation_diff", number}` | `{"kind": "diff", "files": [FileDiff]}` | unified diffs against the generation's base |
| `Shared` `{"op": "status"}` | `{"kind": "status", …}` | v18 (#313, `goatty_shell::shared::api`): host id and name, version vector, member, roots and trusted devices, untrusted devices, local changes, plugins needing review, last apply |
| `Shared` `{"op": "pull", "have"}` | `{"kind": "entries", "entries", "have"}` | the entries newer than the version vector `have` |
| `Shared` `{"op": "push", "entries"}` | `{"kind": "status", …}` | merged; when that changed something and the host follows, applied before the reply |
| `Shared` `{"op": "trust", "device", "name"}` | `{"kind": "done"}` | the connecting client's device becomes a trust root there |
| `Shared` `{"op": "apply"}` | `{"kind": "status", …}` | resolve and apply now |

Settings travel as JSON documents rather than typed structs, so a schema change doesn't need a protocol bump. The daemon's parser handles versions and unknown keys.

`SetPalette` fixes #36: the daemon's terminal is authoritative and answers OSC 4/10/11 color queries, so it needs the colors the user actually sees. Clients send their theme after attaching and on every theme change, and resend it after a reconnect. With several clients on one session, the last one wins.

## The app

- `settings::AppSettings` (GPUI global) holds the loaded file, the effective value (file + env, with the font families resolved against the installed fonts), the installed font list and problems. `AppSettings::update` edits, validates, saves and replaces the global. Every view observes the global, so terminal and interface font, size, line height, padding, renderer, cursor shape/blink and theme apply live. The file is polled every 500 ms, so edits in an editor apply live too.
- Keybindings: `goatty_config::keys` holds the action table and defaults. `actions::apply_keybindings` rebuilds every binding with `KeyBinding::load`, so an invalid keystroke is reported instead of panicking.
- Keystrokes are stored canonically (`keys::canonical_keystroke`): lowercase, modifiers ordered `ctrl-alt-shift-super-fn`, aliases like `plus` resolved, and no `shift` in front of a symbol or digit. GPUI on Linux names a symbol key by the character it types and never reports Shift with it (Ctrl+Shift+= is `ctrl-+`, Ctrl+Shift with the German + key is `ctrl-*`), so `ctrl-shift-+` could never fire. Loading rewrites old spellings and drops overrides that repeat a default.
- Theme: `ThemeSettings { name, bold_is_bright, overrides }` resolves to `ThemeColors`. The terminal palette is swappable at runtime (`Terminal::set_palette`), and goatty's own UI colors derive from it (`ui::style::Ui`).
- Ctrl with + / - (Shift optional; on German layouts Ctrl+Shift++ types `*`, also bound) zooms on top of the configured size until Ctrl+0 resets it. Changing the size in settings keeps the zoom offset.

### The settings window

`Ctrl+,` (or `goatty --settings[=page]`) opens it. The sidebar is grouped by topic, not by where a setting is stored (#528): **Look** (Appearance, Prompt), **Behavior** (Keyboard, Mouse & clipboard, Tabs & panes, Notifications), **Shell** (Shell, Dotfiles, Environment, History, Plugins), **Commands** (Aliases, Expansions, Snippets, Custom commands), **Connections** (Hosts, Network, Sync), then Troubleshooting, Backup & reset and About under a divider. Whether a page edits this computer or a host shows in its header (the host pill, or the "Applies to" picker where shared settings are), and in a host section's heading on a page for this computer (Tabs & panes › After a reboot). Below 920 px the sidebar becomes a navigation rail with a divider between the groups. **Search settings** at the top finds any setting (by label, what it does, or the old name of its page), page or shortcut, and jumps to it. `goatty://settings/<page>` and `--settings=` take the page's title or a slug of it (`tabs-and-panes`), an old name (`workspace`, `terminal`, `shortcuts`, `path`, `profile`, `diagnostics`) or another word for it (`Page::from_name`). Pages:

| Page | Edits | Applies |
|---|---|---|
| Appearance | live preview; theme gallery (one theme, or light + dark following the desktop), import, color editor (folded); font and interface font (searchable pickers, monospace/proportional or all; monospace is measured from the font files in the background), size, line height, ligatures, bold-is-bright; cursor shape (visual) and blink; tabs: style (visual), tab bar, the vertical sidebar's width and folding, program icons; padding (all sides or each side), background opacity (+ blur, + tabs and title bar see-through too) | live, saved immediately |
| Prompt | live preview; Starship, rich/minimal style, own starship.toml (off by default), two-line, blank line, duration threshold | staged |
| Keyboard | how keys behave (`keyboard.ctrl_backspace`, `keyboard.ctrl_delete`, Option as Meta on a Mac) above a table of every action: grouped or sorted by name or keys, search by name or keys (typed, or pressed with the keyboard button), filters for changed and unbound; per action: keycaps (× removes), + records a keystroke, reset; custom commands show with their keys and a link to Custom commands; plugin command placement; warnings when a recorded key took over another action's key, when a key you added is one the shell uses, and when a keystroke doesn't parse | live |
| Mouse & clipboard | copying: copy when you select (`selection.auto_copy`), unselect after copying (`selection.clear_after_copy`), share what you select with other apps (`selection.primary`, Linux), when a program copies (`clipboard.programs`); pasting: what a middle click pastes (`paste.middle_click`: what you selected / what you copied / nothing), when to ask before pasting; links: how they open, file opener command, remote file link mode (`links.remote_files`), remote editor command (`links.remote_file_opener`), max remote download size (`links.remote_max_size_mb`); mouse: what a right click does (`mouse.right_click`: goatty's menu / always the menu / copy or paste / nothing; Shift+right-click does the other thing), lines per mouse-wheel notch (`mouse.scroll_lines`, 1–20, default 3) | live |
| Tabs & panes | what a new window shows (`workspace.on_launch`); tabs: switching with the wheel, marking bell and activity; panes: fading inactive panes, floating pane size, asking before closing a running program; **after a reboot** (a host section: `restore` in the host's `host.json`, staged like a host page): reopen tabs, resume coding agents, programs to start again, the agents' hooks | live / next launch; after a reboot: staged → apply |
| Notifications | in goatty and on the desktop (each never / when not looking / when unfocused / always); events (an agent waits, an agent finishes, a program asks); plugin updates (`plugins.notify_updates`) and a link to About's new releases | live |
| Shell | managed zsh/PowerShell, program, shell integration, command typo suggestions (`shell.correct_commands`), the editor (`shell.editor`: installed editors, or a command line), built-in plugins link, links to Dotfiles and Environment | staged → preview → apply |
| Dotfiles | importing what your shell sets up (on/off, zsh or bash; the PATH folders and variables the last check found, each switchable, "Check again"), a link to copying your aliases, running `~/.zshenv`/`~/.zprofile` and (guarded) `~/.zshrc` | staged |
| Environment | the PATH folders goatty adds (`shell.path`) and the PATH a new shell gets, each folder with where it came from (variables follow in #529) | staged |
| History | size, duplicates, leading space, sharing, fzf history search, fzf-tab completion and its previews | staged |
| Plugins | installed and built-in plugins, each with its own page (settings by the manifest's groups, advanced folded; tools; permissions; aliases); browse the registries; install review with progress and Cancel; a link to Notifications for update notifications | staged / installs right away |
| Aliases | yours first, then each plugin's (folded); suffix aliases (`*.md`, #480) in their own section; filters All / Mine / From plugins; add/edit in a dialog (group completes existing groups) | staged |
| Expansions | the `shell.expansions` switch and "Try it"; yours by group, then each plugin's (folded), every row with its switch (`plugins.<id>.disabled_expansions` for a plugin's); filters; add/edit/customize in a dialog (where it expands, placeholder types, `{cursor}`, a preview of Space) ([`snippets.md`](snippets.md)) | staged |
| Snippets | yours, then each plugin's (folded, "customize a copy"); filters; the editor (`{name}` in the line adds an input row; preview with blanks; safety) | staged |
| Custom commands | your commands (`commands.custom`: run a program, or send keys), each with its shortcut; add/edit in a dialog, delete; their keys are set on Keyboard | live |
| Hosts | your hosts: add (`user@host` or an ssh alias, optional name), plain SSH per host, connect; list the hosts in `~/.ssh/config`; connecting: open hosts in a new window or tab (`ssh.open_in`), show typing before the host echoes it (`ssh.local_echo`: auto/always/never) | saved immediately |
| Network | the active tab's host on the tailnet: Tailscale's state, make it available (port), allow a new device (confirm codes), paired devices; this computer: list tailnet computers (`tailnet.discover`, `tailnet.all_devices`), forget paired hosts | host side: right away through goattyd (`Net`); client switches: saved immediately |
| Sync | the shared shell config (#313, #534): whether this computer syncs and Sync now; conflicts to resolve; every known host with its status, last sync, waiting changes, plugins needing review, a switch to follow the shared config; waiting for you: Share / Keep for changes made on a host, devices waiting to be trusted | through the hosts |
| Troubleshooting | a summary ("Everything works" or how many problems); problems in the settings files (show, copy all); the active tab's host's shell: program, configuration, startup time, features and where they came from, install/update missing tools, startup errors; `GOATTY_*` overrides | – |
| Backup & reset | export/import a profile; earlier versions of the shell settings (generations: name, one-line summary; click for every change, the file diff and naming) with "Go back to this version"; where the files are (copy, open folder); reset this computer's settings | – |
| About | version, updates (`updates.mode`, `updates.channel`, Check for updates, Restart into an installed release), what the window is connected to, links, a summary to copy into bug reports | client: saved immediately |

Host edits collect in a draft. A floating bar at the bottom offers **Discard**, **Preview** (the host computes the diff of the generated files, shown colored) and **Apply** (a new generation, validated first); the sidebar marks the pages with unapplied changes. When an apply or a rollback changed the shell configuration, the bar offers **Reload running shells** (or **Not now**); see below. Short results (a theme saved or imported, a profile exported, shells reloaded) are toasts in the settings window's own corner, above the bar; the bar keeps what needs room or a decision. Calls to the daemon run off the UI thread. With `--local` there is no daemon, and the window uses `goatty_shell::HostService` in-process: same code path, same files.

**Export** writes `{ "goatty_profile": 1, "client": {...}, "host": {...} }` with non-default values only, minus machine-specific ones (`HostSettings::MACHINE` such as `host.shell.program` and `host.shell.path`, `client.debug`). **Import** applies the client part right away and stages the host part as a draft to preview and apply.

### Reloading running shells (#56)

New sessions start from the active generation. Shells that are already running keep the configuration they started with until they reload. After an apply or a rollback, the settings window offers **Reload running shells**. `goattyd shell reload` does the same from the command line, and `goatty-reload` reloads only the current shell.

- The daemon (or `HostService` in-process with `--local`) remembers the pid of every session it started with goatty's managed zsh (`HostService::track_shell`), and forgets it when the session exits. Plain zsh, other shells and `GOATTY_SHELL_MANAGED=0` sessions aren't tracked.
- `ReloadShells` sends each one `SIGURG`. The signal is ignored by default, so a process that isn't goatty's zsh (after `exec bash`, or a reused pid) is unaffected.
- The managed `.zshrc` traps it (`TRAPURG`). At an idle, empty prompt the shell reloads right away: the trap runs `zle .send-break`, which returns to the top level at once. From a trap, `accept-line` would only take effect on the next keypress. If the signal lands while the prompt is still being drawn (after precmd, before zle reads input), `zle` isn't active yet; a `zle-line-init` hook sees the pending request and does the same as soon as the line editor starts. The precmd hook then runs `goatty-reload` (`exec`, so the pid and the session stay). While a command runs, or with something typed on the line, the reload waits for the next prompt.
- A shell with jobs doesn't reload, since `exec` would lose the jobs. It prints a reminder to run `goatty-reload` instead.
- Reloading loses shell state that isn't in the startup files (variables, functions, `dirstack`). The working directory is kept.

## Themes

`ThemeSettings`: `name` (the theme when not following the system), `follow_system`, `light` / `dark` (used by the desktop's appearance when following), `bold_is_bright`, and `overrides` (per-theme color overrides keyed by theme id, applied only when that theme is active).

**Color values** (#71) in `settings.json`, theme files and `goatty settings set theme.overrides.<theme>.* VALUE` are read with `Color::parse`: hex (`#rrggbb`, `rrggbb`, `#rgb`, an alpha is ignored) or a CSS function (`rgb()`, `hsl()`, `hsv()`/`hsb()`, `oklch()`, `oklab()`; `goatty_config::colorspace::parse_css_color`). Bare numbers aren't accepted there, since they could mean any model. Colors are always written back as `#rrggbb`. A value that loses something (an alpha below 1, a channel out of range, an `oklch()` outside sRGB, which is gamut-mapped by lowering chroma) loads without an issue, but `goatty settings validate` lists it with the `#rrggbb` it reads as, and `settings set` prints a note.

**User themes** are files in `~/.config/goatty/themes/<id>.json`: `{ "name": …, "colors": { "foreground", "background", "cursor", "selection_foreground", "selection_background", "ansi": [16] } }`. `goatty_config::ThemeLibrary` lists built-ins plus user themes. A user file with a built-in's id replaces that built-in. An unknown theme name falls back to the default and is reported as a problem. Broken theme files are skipped and reported too. The app polls the folder, so dropping a file in makes it appear in the gallery.

**Importing** (`goatty_config::theme_import`, format detected from the content):

| Format | Notes |
|---|---|
| base16, YAML or JSON (classic `base00…base0F`, or tinted-theming's nested `palette:`) | base16-shell's terminal mapping (bg = base00, fg = base05, selection = base02, ANSI from base08–base0E, bright black = base03, bright white = base07) |
| iTerm2 `.itermcolors` | `Ansi 0–15`, foreground, background, cursor, selection, selected text; components 0–1. `Color Space` `P3` (recent iTerm2) is converted from Display P3 to sRGB (out-of-gamut colors lose chroma, keeping lightness and hue); `sRGB`, `Calibrated`, `Device` and none are read as sRGB (#63) |
| Windows Terminal | one scheme object, a list, or a whole `settings.json` (`schemes`); `#RRGGBBAA` ignores alpha, CSS colors are read too |
| goatty theme file | as above |

Imports get a fresh id when the name is taken (`name`, `name-2`, …).

**Editor** (Appearance page): the gallery shows every theme with `mine`, `light` and `dark` badges, and "Create custom theme" above the gallery creates a new user theme from the current colors and opens the color editor. With "Follow the system", a Light/Dark selector decides which side a click assigns. Below the gallery are the 22 color swatches (● = overridden for the active theme). Clicking one opens it in the color picker (below), and "Revert …" drops that override. "Reset all colors" clears the active theme's overrides (other themes keep theirs). "Save as theme" writes the colors on screen to a new user theme and switches to it. For an active user theme there are also "Save into …" (overwrite) and "Delete". Deleting a theme the settings point at falls back to the defaults.

**Color picker** (`ui/color_picker.rs`, used by the editor; any other color setting can embed it): a hue ring with a saturation/value square, or (switch below it, #68) an OKLCH disc: hue around, chroma outwards, at the color's OKLCH lightness, which the bar under the disc sets. On the disc evenly bright colors sit on one circle; colors sRGB can't show are drawn faded at the most chroma it can, and dragging past the gamut's edge stays on it. The disc is a bitmap generated per lightness (`disc_pixels`, cached, the replaced one dropped from the atlas). Sliders per model (RGB, HSL, HSV, OKLCH; the OKLCH chroma track is gamut-limited) each with a number field, "Previous → New" (click Previous to go back), **Darker**/**Lighter** (a 4 % step of OKLCH lightness, so steps look even; hue and chroma are kept, and chroma lost at the gamut's edge comes back on the way back), and a field that takes whatever you paste: `#rgb`, `#rrggbb` (`#rrggbbaa`, alpha ignored), `0x…`, `rgb()`, `hsl()`, `hsv()`/`hsb()`, `oklch()`, `oklab()` in CSS syntax (commas or spaces, `%`/`deg`/`turn`, `/ alpha`), or three bare numbers read in the selected model. Ctrl+V pastes a color from the clipboard anywhere in the picker, Ctrl+C copies the hex. Out-of-gamut OKLCH/OKLab values are mapped into sRGB by lowering chroma. The picker keeps float state, so dragging doesn't round to 8 bits and hue/saturation/chroma survive passing through gray, black and white. Changes preview live (`AppSettings::preview`, no file write); the file is written when the mouse is released, on Enter, or 600 ms after the last typed change. Colors you settle on (release, Enter, paste, history click, Previous) go into the **history** (24 colors, newest first), kept in `$XDG_STATE_HOME/goatty/color-history.json`: state, not a setting, so it stays out of `settings.json` and exported profiles. Color math and parsing: `goatty_config::colorspace`; history: `goatty_config::color_history`. Colors are opaque sRGB, like the themes.

Keyboard (#67): the ring, the square, the disc, the lightness bar and each slider are tab stops with a focus ring. Arrows move them (Shift: 10 steps): the ring's hue by 1°, the square's saturation (left/right) and brightness (up/down) by 1 %, the disc's hue (left/right) by 1° and chroma (up/down) by 0.002, sliders by one unit of their channel; sliders also take PageUp/PageDown (10 steps) and Home/End. Keys and nudges preview live and join the history once they stop for 700 ms.

Contrast (#70): under "Previous → New" the picker shows the WCAG 2 contrast ratio against the colors the slot is drawn with (`ColorSlot::contrast_checks`: text, selected text and cursor against their backdrop and the other way round, ANSI colors against the background), with an "Aa" sample. Text and its backdrop warn below 4.5:1; the chromatic ANSI colors and the cursor below 3:1 (many good themes keep their ANSI colors between 3 and 4.5); black, white, the bright pair and the accent only show the ratio.

**Following the desktop** (#51): GPUI reports the window appearance (on Linux from the XDG portal's `org.freedesktop.appearance color-scheme`, live). `Workspace` observes it and calls `AppSettings::set_system_dark`, which re-resolves the theme. The terminal palette, goatty's UI colors and the palette sent to the daemon (`SetPalette`) all follow. At startup the portal answer arrives a moment after the window opens, so goatty switches once right away, through the same path a later desktop toggle takes.

## Command line (#52)

Everything works without a window: scripts, SSH sessions, dotfile setups.

```
goatty settings path                     # settings.json, host.json, themes/
goatty settings show [KEY] [--all]       # stored values, every value, or one dotted key
goatty settings validate [FILE]          # exit 1 on problems (values, themes, keystrokes)
goatty settings set KEY VALUE            # e.g. font.size 15, theme.follow_system true
goatty settings unset KEY
goatty settings export FILE|- [--ssh HOST [--remote-daemon PATH] | --via CMD]         # profile: these settings + the host's shell settings
goatty settings import FILE|- [--yes] [--ssh HOST [--remote-daemon PATH] | --via CMD]  # host part goes to that host (default: local goattyd / host.json)

goatty theme list | import FILE… [--name N] | export ID [FILE] | set ID [--for light|dark] | delete ID

goattyd settings path | show [KEY] [--all] | validate [FILE] | set KEY VALUE [--shared|--host] | unset KEY [--shared|--host]
goattyd shell generations | name N [NAME…] | diff [N] | rollback [N]
goattyd sync status [--json] | apply      # the shared shell config on this host (#313)

goatty sync [HOST…] [--join [--keep] | --separate] [--trust DEVICE]   # exchange it with SSH hosts, record choices
```

`goatty sync` only writes to hosts that opted in: a host gets pushed entries automatically only when it reports membership itself and is in this computer's group. Adopting with `--trust DEVICE` on a computer that doesn't sync yet writes only to the hosts whose group trusts a named signer; members of other groups stay read-only, and signers from two different groups are refused as ambiguous.

On a host that follows the shared config, `goattyd settings set` makes the change that host's override (`--host`, the default); `--shared` changes the shared config, signed by this host, which counts wherever this host's device is trusted (a GUI computer's own goattyd).

`shell generations` prints one line per generation: `* 8  2h ago  "before trying fish"  history.size 100000 → 5000`. `shell name N` without a name removes it. `shell diff N` prints the generated-file changes of generation N (without N: what the current settings would change).

`set` takes a dotted key and reads the value as JSON when it parses (`5000`, `true`, `null`, `"#ff00ff"`), otherwise as a string (`minimal`, `/bin/zsh`). Unknown keys and invalid values are errors, and nothing is written (`store::set_key`). Entries of open maps (`keybindings.ctrl-k`) are allowed. `goattyd settings set` applies like the settings window's Apply: a validated new generation, then the save. Client changes made with `goatty settings set` reach a running app within half a second, through the file polling. `import` asks for confirmation, and without a terminal it needs `--yes`.
