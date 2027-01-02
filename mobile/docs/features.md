# goatty mobile: features and settings

Tracks every goatty feature, action, setting and protocol message, and what happens to it on a phone. The design behind it is in [`architecture.md`](architecture.md).

Taken from goatty `4413cec` (0.4.6-rc.2, protocol v20) on 2026-12-21.

## How to read this

| Mark | Meaning |
|---|---|
| **Same** | Works like on the desktop, with a touch layout |
| **Adapted** | Same purpose, different on a phone. The note says how |
| **New** | Only on mobile |
| **Later** | Wanted, but not for 1.0 |
| *Desktop only* | Makes no sense on a phone. No checkbox, because there is nothing to build |
| *Left out* | Possible, but not worth its place on a phone. A value set on the desktop stays as it is |

- `M3` is the milestone in the plan. Tick a box when it works on **Android** and its check passes. iOS has its own list at the end, because the shared core brings most of it along.
- M4 and M5 were ticked on 2026-12-22 after trying them on an **emulator** (Android 16, phone, foldable and tablet sizes) against the test host. A real phone on a real cellular network has not had its say yet. What is still open for it stands at the item and in `architecture.md`, M5.6.
- Desktop-only values are kept in the settings file and never deleted.

## Contents

1. [Terminal](#1-terminal)
2. [Touch and typing](#2-touch-and-typing)
3. [Start, tabs, panes, workspaces](#3-start-tabs-panes-workspaces)
4. [Connections and hosts](#4-connections-and-hosts)
5. [Agents and notifications](#5-agents-and-notifications)
6. [Shell features](#6-shell-features)
7. [App security](#7-app-security)
8. [Actions](#8-actions)
9. [Client settings (`settings.json`)](#9-client-settings-settingsjson)
10. [Host settings (`host.json`)](#10-host-settings-hostjson)
11. [Mobile settings (`mobile.json`)](#11-mobile-settings-mobilejson)
12. [Settings pages](#12-settings-pages)
13. [Protocol messages](#13-protocol-messages)
14. [Desktop only](#14-desktop-only)
15. [iOS](#15-ios)

---

## 1. Terminal

### Display

- [x] **Same · M2** True color, 256 colors, bold, dim, italic, inverse, hidden, strikethrough
- [x] **Same · M3** Underlines: straight and curly, in the text's color. Double, dotted and dashed ones look straight, as on the desktop, whose frames carry no more
- [x] **Same · M3** Nerd Font icons with any font
- [x] **Same · M3** Box drawing, blocks, Braille, Powerline and sextants without seams
- [x] **Same · M3** Emoji, CJK, wide and combining characters
- [x] **Same · M3** Ligatures (off by default)
- [x] **Same · M2** Cursor: block, bar, underline, blinking
- [x] **Same · M3** Images: kitty (with Unicode placeholders), sixel, iTerm2, `icat`
- [x] **Same · M2** Full-screen programs (alternate screen)
- [x] **Same · M2** Synchronized output, no tearing
- [x] **Same · M2** Colors reported to programs match the theme

### Scrolling and output

- [x] **Same · M2** Scrollback, loaded from the host on demand
- [x] **Adapted · M3** Scrollbar: thin while scrolling, draggable
- [x] **Same · M3** Scroll pill: back to the bottom, new output
- [x] **Same · M3** Jump to previous and next command
- [x] **Same · M3** Output viewer: everything, searched
- [x] **Same · M3** View, copy or share only the last command's output
- [ ] **New · M3** Copy the last output straight from the menu. Built, to be tried on a phone
- [x] **Adapted · M3** Find in output: search field above the keyboard, next and previous

### Links

- [x] **Same · M3** Links from programs (OSC 8), web addresses, file paths
- [x] **Adapted · M3** Tap shows the target first, then Open or Copy
- [x] **Same · M3** Remote file paths are checked on the host before they look like links
- [x] **Adapted · M7** Open a remote file: preview text and images, or share to another app
- [x] **Same · M4** `goatty://` links only navigate, from other apps and from OSC 8 links in a terminal

### Clipboard and paste

- [x] **Same · M3** Bracketed paste
- [x] **Same · M3** Check before pasting: several lines, control characters, hidden characters
- [x] **Same · M3** Offer to join lines when pasting
- [x] **Same · M3** Programs may set the clipboard, with a notice
- [x] **Same · M3** Programs may never read the clipboard

### Speed on slow links

- [x] **Same · M3** Local echo prediction above 30 ms, never at password prompts or in full-screen programs
- [x] **Same · M2** Skips old output and shows the current screen when the link is slower than the program
- [x] **Same · M2** Compressed snapshots and history

## 2. Touch and typing

- [x] **New · M3** Tap, long press, double and triple tap, drag selection with handles and magnifier
- [x] **New · M3** Pinch for text size
- [x] **New · M3** Two-finger tap for the menu, two-finger drag for goatty's history
- [x] **New · M4** Swipe between tabs, which follow the finger like pages
- [ ] **New · M4** Swipe between the panes of a split
- [x] **New · M3** Choose between touching the program and touching the text
- [x] **New · M2** Direct typing: no autocorrect, no learning
- [ ] **New · M3** Composing input for CJK, dead keys and glide typing. Built, and passes with simulated keyboards. Still to be tried with real Japanese, Chinese and Samsung keyboards
- [x] **New · M3** Composer with autocorrect, dictation, undo, several lines
- [x] **New · M3** Composer history and drafts that survive a disconnect
- [x] **New · M3** Key bar with sticky and locked modifiers
- [x] **New · M3** Arrow joystick
- [x] **New · M3** Long-press variants and extra pages (F-keys, navigation)
- [x] **New · M3** Key bar editor, import and export
- [x] **New · M7** Key bar layouts per host
- [x] **New · M7** Extra keys by running program
- [x] **New · M7** Snippets and custom commands as keys
- [ ] **New · M3** Haptic feedback, for keys and never for scrolling. Built, to be tried on a phone
- [x] **Same · M3** Hardware keyboard with goatty's shortcuts
- [x] **Same · M3** Kitty keyboard protocol
- [x] **Same · M3** Mouse reports for programs, hover, wheel, right click
- [ ] **New · M9** Volume keys as modifiers (optional)

## 3. Start, tabs, panes, workspaces

### Start

- [ ] **New · M3** Navigation bar: Home, Hosts, Settings. Built, to be tried on a phone
- [x] **New · M4** Continue the recent session directly
- [x] **New · M4** "Where do you want to jump in?" when there is none
- [x] **New · M4** Section: agents that need you
- [x] **New · M4** Section: workspaces, each with a mark of its own
- [x] **New · M4** Section: still running, not in any workspace
- [x] **New · M4** Section: hosts, with new shell in one tap
- [x] **New · M4** Search everything
- [x] **New · M4** Pin a place as the start
- [x] **Adapted · M4** First-run setup for a phone: scan, SSH
- [x] **New · M4** Offline demo, in debug builds only

### Tabs

- [x] **Adapted · M4** Tab bar that scrolls, with long-press menu
- [x] **Same · M4** Program icons and automatic titles, never a prompt
- [x] **Same · M4** Rename, move, duplicate, close, detach
- [x] **Same · M4** Groups per host with host colors, the same one over SSH and over Tailscale
- [x] **Same · M4** Marks for activity, bell, finished commands
- [x] **Same · M4** Agent state and progress on the tab
- [x] **Same · M4** Reattach detached tabs
- [x] **Adapted · M4** A page with all tabs of a workspace, with search, instead of tab tooltips
- [x] **Adapted · M4** Vertical tab sidebar on wide screens
- [x] **New · M4** A layout for every window: landscape, tablets, foldables, split screen. Half-open folds were tried on an emulator

### Panes

- [x] **Adapted · M4** Phone: one pane at a time with a split map
- [x] **Same · M4** Tablet: real splits with draggable dividers
- [x] **Same · M4** Split in four directions, close, zoom, equalize
- [x] **Adapted · M4** Move, swap and rotate panes from the pane menu
- [x] **Adapted · M4** Floating panes: sheet on phones, floating on tablets
- [x] **Same · M4** Ask before closing a running program
- [x] **Same · M4** Exited panes show the exit code

### Terminal size

- [x] **Same · M4** "Sized by another device", with "Fit to phone" to take over
- [x] **New · M4** Watch at the desktop's size without changing it
- [x] **New · M4** Fit to phone
- [x] **New · M4** Minimum columns with sideways panning

### Workspaces

- [x] **Same · M4** Shared live with every desktop window
- [x] **Same · M4** Simultaneous edits merge without losing tabs
- [x] **Same · M4** Create, rename, close, switch
- [x] **Same · M4** Workspaces that span several hosts. "All tabs" offers a first tab on another host
- [x] **Same · M4** Hosts of a workspace that are not connected appear as tap-to-connect
- [x] **Same · M4** Active tab, focus, zoom and scroll stay on this device

### Command palette

- [x] **Adapted · M4** Full-screen palette with goatty's fuzzy search
- [x] **Same · M4** All actions, tabs, hosts, workspaces, settings
- [x] **Same · M7** Plugin commands and custom commands with their input fields

## 4. Connections and hosts

- [x] **Adapted · M2** goattyd over SSH, with SSH built into the app
- [x] **Same · M6** goattyd over Tailscale with paired devices
- [ ] **New · M6** Refuse a tailnet address outside the tunnel
- [x] **Same · M6** goattyd in the same network, encrypted, without Tailscale
- [x] **Same · M6** Find computers in the same network by themselves
- [x] **New · M6** Find a host again whose address in the network changed
- [x] **Adapted · M6** Plain SSH for hosts without goattyd
- [x] **Same · M2** Detect the host's system and goattyd version
- [x] **Same · M2** Install or update goattyd after consent
- [x] **Same · M6** Update goattyd without SSH (v19)
- [x] **Same · M2** Reconnect by itself and reattach all tabs
- [x] **New · M5** Instant reconnect after a network change or wake-up
- [x] **New · M5** Data saver, data use per host
- [x] **New · M6** Several routes per host
- [x] **Same · M4** Host switcher with search
- [x] **Same · M4** Host names, colors, order
- [x] **Adapted · M6** Hosts from `~/.ssh/config`: import a file
- [ ] **New · M6** Pair by QR code
- [ ] **Same · M6** Pair with several hosts by one code
- [ ] **Same · M6** Next steps after pairing: icon, color, whether this phone may add devices, update. Pairing in both directions is left out: phones aren't hosts
- [ ] **Same · M6** One icon and color per host in every goatty: `ServerMsg::HostLook` (v22)
- [ ] **Same · M6** Add another device to several hosts, for hosts that allow it
- [x] **Same · M6** Pair by six digits, confirmed on both screens
- [x] **Same · M6** Pair by a short code in the same network
- [x] **Adapted · M6** Make a host available on Tailscale and in its network, see and revoke paired devices
- [ ] **Later · M9** Tailscale built into the app
- [ ] **Adapted · M6** Windows hosts over SSH and Tailscale
- [x] **Adapted · M7** WSL distributions behind a Windows host, if goattyd runs in them
- [x] **Same · M6** Jump hosts
- [ ] **Later · M9** Port forwarding, open a host's port in the browser
- [ ] **Later · M9** Send a photo or file to the host
- [x] **Same · M4** List and end sessions on a host

### SSH keys and passwords

- [x] **New · M2** Key in secure hardware that cannot be exported
- [x] **New · M2** "Set up a key for me"
- [x] **New · M2** Encrypted passwords
- [x] **New · M6** Import OpenSSH, PEM and PuTTY keys
- [x] **New · M6** SSH certificates
- [x] **New · M2** Keyboard-interactive login (one-time codes)
- [x] **New · M2** Check host keys, block changed ones
- [x] **New · M6** Import and export `known_hosts`
- [x] **New · M6** Agent forwarding, off by default, confirmed per use
- [ ] **Later · M9** FIDO security keys

## 5. Agents and notifications

- [x] **Same · M4** Agent logo, working, blocked, done and failed on tabs
- [x] **Same · M4** Kind of question: permission, question, login
- [x] **Same · M4** Progress line
- [x] **Same · M4** Ring and pill on the pane that waits
- [x] **New · M4** List of all agents across hosts
- [x] **Same · M4** Toasts in the app. A tap goes to the tab, the cross dismisses
- [x] **Same · M4** Recent notifications
- [x] **Same · M5** System notifications for agents and programs. Permissions are answered in the terminal, not from the notification
- [x] **New · M5** Ask for the phone's permission when the first host's terminal is open, or when a switch is turned on
- [x] **New · M5** Tap opens the exact tab
- [x] **New · M5** Private text on the lock screen
- [ ] **Later · M9** Push while not connected
- [ ] **Later · M9** Live Activity, widgets
- [x] **Same · M7** Install agent hooks on the host (Claude Code, Codex, Copilot CLI, Antigravity, OpenCode)

## 6. Shell features

These run on the host. The app shows and edits them.

- [ ] **Same · M2** Managed zsh and PowerShell work without any setup in the app. zsh does; PowerShell needs a Windows host to check
- [x] **Same · M7** Shell setup and import of existing startup files
- [x] **Same · M7** Prompt editor with live preview
- [x] **Same · M7** Snippets: picker with input fields and suggestions
- [x] **Same · M7** Save the current command as a snippet
- [x] **Same · M7** Aliases, suffix aliases, expansions
- [x] **Same · M7** Plugins: browse, review permissions and code, install, settings, update, remove
- [x] **Same · M7** Shared shell config: join, conflicts, per-host overrides
- [x] **Same · M7** Review changes before trusting a device
- [x] **Same · M7** Reload running shells after a change
- [x] **Same · M7** Earlier generations and rollback

## 7. App security

- [x] **New · M5** App lock with biometrics or device code. Tried with a PIN, not with a finger
- [x] **New · M5** Hide content in the app switcher
- [x] **New · M5** Block screenshots (optional)
- [x] **New · M5** Encrypted last screen, deleted on detach
- [x] **New · M2** Secrets excluded from backups, logs and exports

## 8. Actions

All 96 actions from `goatty-config`. Actions keep their names, so shortcuts and custom key bar keys work with the same ids.

### Clipboard

- [x] **Same · M3** `copy` Copy the selection
- [x] **Same · M3** `copy_or_interrupt` Copy, or interrupt when nothing is selected
- [x] **Same · M3** `paste` Paste

### Command line

- [x] **Same · M7** `copy_command_line` Copy the command typed at the prompt
- [x] **Same · M7** `save_command_line` Save it as a snippet
- [x] **Same · M7** `toggle_sudo` Put sudo in front, or take it away
- [x] **Adapted · M7** `edit_command_line` Edit in `$EDITOR`
- [x] **Same · M3** `clear_command_line` Clear the typed command
- [x] **Same · M3** `clear_screen` Clear the terminal, keep the typed command
- [x] **Same · M3** `clear_all` Clear both

### Scrolling and output

- [x] **Same · M3** `scroll_page_up` Back one screen
- [x] **Same · M3** `scroll_page_down` Forward one screen
- [x] **Same · M3** `previous_prompt` Previous command
- [x] **Same · M3** `next_prompt` Next command
- [x] **Same · M3** `find` Find in the output
- [x] **Same · M3** `view_last_output` The last command's output

### Text size

- [x] **Same · M3** `increase_font_size` Bigger
- [x] **Same · M3** `decrease_font_size` Smaller
- [x] **Same · M3** `reset_font_size` Reset

### goatty

- [x] **Same · M4** `open_settings` Settings
- [x] **Same · M4** `command_palette` Command palette
- [x] **Same · M4** `connect_to_host` Connect to a host
- [x] **Same · M7** `snippets` Find and fill in a snippet
- [x] **Same · M4** `list_sessions` Sessions on this host
- [x] **Same · M7** `reload_shells` Reload running shells
- [x] **Adapted · M3** `context_menu` Terminal menu: two-finger tap or key. A phone's own choice of entries, not the desktop's list
- `open_folder` Open in the file manager. *Desktop only*

### Notifications

- [x] **Same · M4** `dismiss_notifications` Dismiss all
- [x] **Same · M4** `press_notification_button` Go to what the newest one is about
- [x] **Same · M4** `show_recent_notifications` Recent notifications

### Workspaces

- [x] **Adapted · M4** `switch_workspace` Opens the start screen
- [x] **Same · M4** `next_workspace` Next
- [x] **Same · M4** `previous_workspace` Previous
- [x] **Same · M4** `new_workspace` New
- [x] **Same · M4** `rename_workspace` Rename
- [x] **Same · M4** `close_workspace` Close

### Tabs

- [x] **Same · M4** `new_tab` New tab
- [x] **Same · M4** `close_tab` Close
- [x] **Same · M4** `detach_tab` Detach, keep running
- [x] **Same · M4** `next_tab` Next
- [x] **Same · M4** `previous_tab` Previous
- [x] **Same · M4** `move_tab_left` Move left
- [x] **Same · M4** `move_tab_right` Move right
- [x] **Same · M4** `select_tab_1`, `select_tab_2`, `select_tab_3`, `select_tab_4`, `select_tab_5`, `select_tab_6`, `select_tab_7`, `select_tab_8` Go to a tab by number
- [x] **Same · M4** `select_last_tab` Last tab
- [x] **Same · M4** `rename_tab` Rename
- [x] **Same · M4** `duplicate_tab` New shell in the same folder
- [x] **Same · M4** `close_other_tabs` Close the others
- [x] **Same · M4** `detach_other_tabs` Detach the others
- [x] **Same · M4** `detach_host` Detach from this host
- [x] **Same · M4** `reattach_detached` Reattach what was detached last
- [x] **Same · M4** `merge_tab` Bring another tab into this one
- [x] **Adapted · M4** `toggle_tab_sidebar` Fold the sidebar (wide screens)
- [x] **Adapted · M4** `toggle_vertical_tabs` Vertical or horizontal tabs (wide screens)
- [x] **Same · M4** `next_host` Next host's tabs
- [x] **Same · M4** `previous_host` Previous host's tabs
- [x] **Same · M4** `show_only_this_host` Fold the other hosts
- [x] **Same · M4** `show_all_hosts` Show every host
- [ ] **Later · M8** `new_window` New window (iPad, tablets)
- [ ] **Later · M8** `move_tab_to_new_window` Move the tab to a new window (iPad, tablets)

### Panes

- [x] **Same · M4** `close_pane` Close
- [x] **Same · M4** `detach_pane` Detach, keep running
- [x] **Same · M4** `split_right`, `split_down`, `split_left`, `split_up` Split
- [x] **Same · M4** `focus_pane_left`, `focus_pane_right`, `focus_pane_up`, `focus_pane_down` Focus by direction. Phones also use the split map
- [x] **Same · M4** `take_session_size` Fit to phone
- [x] **Adapted · M4** `resize_pane_left`, `resize_pane_right`, `resize_pane_up`, `resize_pane_down` Move the divider (wide screens)
- [x] **Adapted · M4** `toggle_pane_zoom` Always zoomed on phones
- [x] **Same · M4** `equalize_panes` Same size for all
- [x] **Same · M4** `swap_pane_left`, `swap_pane_right`, `swap_pane_up`, `swap_pane_down` Swap
- [x] **Same · M4** `move_pane_to_new_tab` Move to a new tab
- [x] **Same · M4** `move_pane_to_tab` Move to another tab
- [x] **Same · M4** `rotate_panes`, `rotate_panes_back` Rotate
- [x] **Same · M4** `toggle_floating_panes` Show or hide floating panes
- [x] **Same · M4** `new_floating_pane` New floating pane
- [x] **Same · M4** `minimize_floating_pane` Minimize
- [x] **Same · M4** `toggle_pane_floating` Float or embed

### From other sources

- [x] **Same · M7** `plugin.<id>.<command>` Plugin commands
- [x] **Same · M7** `custom.<id>` Your commands

## 9. Client settings (`settings.json`)

Defaults are goatty's unless the note says otherwise.

### Text and cursor

- [x] **Same · M3** `font.family` Font. Bundled or imported on phones
- [x] **Same · M3** `font.fallbacks` Fallback fonts
- `font.ui_family` Interface font (Inter). *Left out*: the app's own look is fixed
- `font.ui_fallbacks` Interface fallbacks. *Left out*: the app's own look is fixed
- [x] **Adapted · M3** `font.size` 6 to 48. Mobile default 12 instead of 14, to be checked on real phones
- [x] **Adapted · M3** `font.line_height` 1 to 2. Mobile default 1.15 instead of 1.25, to be checked
- [x] **Same · M3** `terminal.renderer` `glyphs` or `shaped` (ligatures)
- [x] **Same · M2** `terminal.cursor_shape` `block`, `bar`, `underline`
- [x] **Adapted · M2** `terminal.cursor_blink` On, but stops after a few idle seconds to save power
- [x] **Adapted · M3** `terminal.padding` 0 to 48, default 6. Notch and rounded corners are added

### Theme

- [x] **Same · M7** `theme.name` Theme (`goatty-night`)
- [x] **Same · M7** `theme.follow_system` Follow light and dark mode
- [x] **Same · M7** `theme.light` Light theme (`goatty-day`)
- [x] **Same · M7** `theme.dark` Dark theme
- [x] **Adapted · M7** `theme.overrides` Single changed colors. Those there are count; changing a color makes a theme of its own
- `theme.bold_is_bright` Bold text in bright colors. *Left out*: rarely changed
- [x] **Same · M7** Theme picker, editor, contrast check
- [x] **Same · M7** Theme files and import from other terminals

### Tabs and panes

- [x] **Adapted · M4** `tabs.style` `modern`, `compact`, `vertical`. Vertical only on wide screens
- [x] **Same · M4** `tabs.show` `always` or `multiple`
- [x] **Same · M4** `tabs.icons` Program icons
- [x] **Same · M4** `tabs.mark_bell` Mark the bell
- [x] **Same · M4** `tabs.mark_activity` `finished`, `output`, `off`
- [x] **Same · M4** `tabs.host_colors` Color per host
- [x] **Adapted · M4** `tabs.sidebar_width` 140 to 480, wide screens
- [x] **Adapted · M4** `tabs.sidebar_collapsed` Wide screens
- [x] **Adapted · M4** `panes.dim_inactive` 0 to 0.6, wide screens
- [ ] **Adapted · M7** `panes.focus_follows_mouse` For a mouse on wide screens. Came to goatty after `4413cec`
- [x] **Same · M4** `panes.close_running` `ask`, `detach`, `close`
- [x] **Adapted · M4** `panes.floating_width` Wide screens
- [x] **Adapted · M4** `panes.floating_height` Wide screens
- [x] **Adapted · M4** `workspace.on_launch` `reattach`, `reattach_local`, `new`. Replaced by `start.*` on phones
- `tabs.scroll_to_switch` Mouse wheel on the tab bar. *Desktop only*

### Clipboard, mouse, links

- [x] **Same · M3** `paste.confirm` `never`, `suspicious`, `multiline`
- [x] **Adapted · M3** `paste.middle_click` With a mouse. `primary` acts like `clipboard`
- [x] **Same · M3** `selection.auto_copy` Copy when selecting
- [x] **Same · M3** `selection.clear_after_copy` Unselect after copying
- `selection.primary` Linux primary selection. *Desktop only*
- [x] **Same · M3** `clipboard.programs` `notify`, `quiet`, `deny`
- [x] **Adapted · M3** `mouse.right_click` `menu`, `always`, `paste`, `off`. Also for the two-finger tap
- [x] **Same · M3** `mouse.scroll_lines` 1 to 20, for a mouse wheel
- [x] **Adapted · M3** `mouse.touchpad_speed` 25 to 400, for a trackpad
- [x] **Adapted · M3** `links.open_on` `ctrl_click`, `click`, `off`. For a mouse. Touch uses `link_tap`
- `links.file_opener` Program for local files. *Desktop only*
- [ ] **Adapted · M7** `links.remote_files` `auto`, `fetch`, `remote_opener`, `copy`. `auto` previews
- [ ] **Same · M7** `links.remote_file_opener` Program on the host
- [ ] **Adapted · M7** `links.remote_max_size_mb` 1 to 60, default 10. Asks first on metered networks

### Keyboard and commands

- [x] **Same · M7** `keybindings` Shortcuts, with a recorder for hardware keyboards
- [x] **Same · M3** `keyboard.ctrl_backspace` `esc_backspace`, `ctrl_w`, `ctrl_h`
- [x] **Same · M3** `keyboard.ctrl_delete` `standard`, `alt_d`
- [ ] **Adapted · M8** `keyboard.option_as_meta` iPad keyboards
- [x] **Same · M7** `commands.custom` Your commands (`title`, `run`, `open_in`, `send_keys`, `when_program`, `keywords`)
- [x] **Same · M7** `commands.open_in` Where plugin commands open

### Connections, notifications, updates

- [x] **Adapted · M6** `ssh.discover` Desktop reads `~/.ssh/config`. Phones import it
- [x] **Adapted · M2** `ssh.hosts` Host, name, plain. Login details are stored beside it in `mobile.json`
- [x] **Adapted · M4** `ssh.open_in` Always a tab on phones
- [x] **Adapted · M7** `ssh.merge_routes` "Show each computer once" under "Host list", kept on the phone
- [x] **Adapted · M7** `ssh.first_routes` "Try first" on a host's page
- [ ] **Later · M7** `ssh.prefer_route` Which kind of connection to prefer everywhere
- [ ] **Later · M7** `ssh.background_sync` Bring shared shell config changes to hosts without a tab. The apps sync the hosts they connect to
- [x] **Same · M3** `ssh.local_echo` `auto`, `always`, `never`
- [ ] **Later · M9** `tailnet.discover` Needs built-in Tailscale
- [x] **Adapted · M6** `tailnet.discover_lan` No switch: the app only looks around in "Add a host", and for a saved host that isn't reached
- [ ] **Later · M9** `tailnet.all_devices` Needs built-in Tailscale
- [x] **Same · M4** `notifications.in_app` `never`, `unfocused`, `background`, `always`
- [x] **Adapted · M5** `notifications.system` Android channels and iOS permission apply on top
- [x] **Same · M5** `notifications.agent_waiting` An agent waits
- [x] **Same · M5** `notifications.agent_done` An agent finished
- [x] **Same · M5** `notifications.programs` A program asks to notify
- `plugins.notify_updates` Plugin updates. *Left out*: the plugins page shows updates
- `updates.mode` Stores update the app. *Desktop only*
- `updates.channel` Use the store's beta track. *Desktop only*
- [x] **Adapted · M7** `debug.stats` Frame and network numbers on screen. Here it is `show_stats`

### Window

- `window.roundness` Corner roundness, 0 to 200. *Left out*: the app's own look is fixed
- `window.title_bar` *Desktop only*
- `terminal.opacity` *Desktop only*
- `terminal.blur` *Desktop only*
- `terminal.translucent_chrome` *Desktop only*

## 10. Host settings (`host.json`)

Edited on the phone, applied on the host through the protocol. All are **Same** and land in M7, except where noted.

### Shell

- [x] **Same · M7** `shell.program` Shell
- [x] **Same · M7** `shell.managed` Use goatty's setup
- [x] **Same · M7** `shell.zsh.integration` Shell integration
- [x] **Same · M7** `shell.zsh.highlight_paste` Highlight pasted text
- [x] **Same · M7** `shell.zsh.user_env` Run `~/.zshenv` and `~/.zprofile`
- [x] **Same · M7** `shell.zsh.user_rc` Also run `~/.zshrc`
- [ ] **Same · M7** `shell.powershell.integration` PowerShell integration. Built, needs a Windows host to try
- [ ] **Same · M7** `shell.powershell.user_profile` Run your PowerShell profile. Built, needs a Windows host to try
- [x] **Same · M7** `shell.path` Extra folders on PATH
- [x] **Same · M7** `shell.import.enabled` Import existing setup
- [x] **Same · M7** `shell.import.from` Files to read
- [x] **Same · M7** `shell.import.skip_vars` Variables to leave out
- [x] **Same · M7** `shell.expansions` Expand as you type
- [x] **Same · M7** `shell.expansion_hint` Show what was expanded
- [x] **Same · M7** `shell.correct_commands` Suggest a fix for mistyped commands
- [x] **Same · M7** `shell.editor` Editor

### Prompt

- [x] **Same · M7** `prompt.style` `rich`, `lean`, `classic`, `rainbow`
- [x] **Same · M7** `prompt.symbols` Symbols
- [x] **Same · M7** `prompt.show` How much to show
- [x] **Same · M7** `prompt.two_line` Input on its own line. Suggested when the host is mostly used from a phone
- [x] **Same · M7** `prompt.newline_before` Empty line before
- [x] **Same · M7** `prompt.transient` Shrink old prompts
- [x] **Same · M7** `prompt.duration_threshold_ms` Show how long commands took
- [x] **Same · M7** `prompt.separator` Separators
- [x] **Same · M7** `prompt.heads` Segment end
- [x] **Same · M7** `prompt.tails` Segment start
- [x] **Same · M7** `prompt.frame` Frame
- [x] **Same · M7** `prompt.connection` Line across the gap
- [x] **Same · M7** `prompt.time_format` Clock format
- [x] **Same · M7** `prompt.icons_elsewhere` Icons in other terminals
- [x] **Adapted · M7** `prompt.modules` Modules (`enabled`, `side`). `symbol` and `color`, for example the directory color in `prompt.modules.directory`, are left out: the look sets them
- [x] **Same · M7** `prompt.order` Order, by buttons
- [x] **Same · M7** `prompt.directory.truncation_length` Folders shown
- [x] **Same · M7** `prompt.directory.truncate_to_repo` Start at the repository
- [x] **Same · M7** `prompt.directory.abbreviate` Shorten folders
- `prompt.directory.truncation_symbol` Mark for cut folders. *Left out*: rarely changed
- `prompt.directory.home_symbol` Home folder. *Left out*: rarely changed
- [x] **Same · M7** `prompt.directory.read_only` Lock on read-only folders
- [x] **Same · M7** `prompt.directory.repo_root` Highlight the repository
- `prompt.directory.substitutions` Path replacements. *Left out*: rarely changed
- `prompt.character.success` Prompt character. *Left out*: rarely changed
- `prompt.character.error` After a failure. *Left out*: rarely changed
- `prompt.character.vicmd` In vi command mode. *Left out*: rarely changed
- `prompt.character.success_color` Color. *Left out*: comes with the look and its colors
- `prompt.character.error_color` Color after a failure. *Left out*: comes with the look and its colors
- [x] **Same · M7** `prompt.colors.follow_theme` Match the terminal theme
- [x] **Same · M7** `prompt.colors.palette` Segment colors
- `prompt.colors.accent` Accent. *Left out*: comes with the look and its colors
- `prompt.colors.accent_text` Text on the accent. *Left out*: comes with the look and its colors
- `prompt.colors.segment` Segment background. *Left out*: comes with the look and its colors
- `prompt.colors.segment_text` Segment text. *Left out*: comes with the look and its colors
- `prompt.colors.surface` Second segment. *Left out*: comes with the look and its colors
- `prompt.colors.separator` Separator. *Left out*: comes with the look and its colors
- `prompt.colors.frame` Frame and line. *Left out*: comes with the look and its colors
- [x] **Same · M7** Starship: on or off (`plugins.starship.enabled`), own file (`plugins.starship.settings.prefer_user_config`)

### History

- [x] **Same · M7** `history.size` Commands to keep
- [x] **Same · M7** `history.ignore_duplicates` Skip duplicates
- [x] **Same · M7** `history.ignore_space` Skip commands that start with a space
- [x] **Same · M7** `history.share_between_sessions` Share between shells
- [x] **Same · M7** Fuzzy search (`plugins.fzf.enabled`), fuzzy Tab completion (`plugins.fzf-tab.enabled`), previews (`plugins.fzf-tab.settings.previews`)

### Your additions

- [x] **Same · M7** `aliases` Aliases (`command`, `group`, `description`, `enabled`)
- [x] **Same · M7** `suffix_aliases` Aliases by file type
- [x] **Same · M7** `snippets` Snippets
- [x] **Same · M7** `expansions` Expansions

### Plugins

- [x] **Same · M7** `plugins.<id>.enabled` On or off
- [x] **Same · M7** `plugins.<id>.settings` The plugin's settings, secrets included
- [x] **Same · M7** `plugins.<id>.disabled_aliases` Aliases turned off
- [x] **Same · M7** `plugins.<id>.disabled_suffix_aliases` Suffix aliases turned off
- [x] **Same · M7** `plugins.<id>.disabled_expansions` Expansions turned off

### After a reboot, WSL

- [x] **Same · M7** `restore.sessions` Reopen tabs
- [x] **Same · M7** `restore.agents` Continue agents
- [x] **Same · M7** `restore.programs` Programs to start again
- [ ] **Same · M7** `wsl.release_when_idle` Let WSL stop when idle. Built, needs a Windows host to try
- [ ] **Same · M7** `wsl.idle_minutes` Wait before stopping. Built, needs a Windows host to try

## 11. Mobile settings (`mobile.json`)

New. Names of later milestones are proposals. Built ones have the name they have in the file.

- [x] **New · M4** `start.resume` `never`, `1h`, `12h` (default), `1d`, `always`
- [x] **New · M4** `start.pinned` A place to open instead of asking
- [x] **New · M3** `keys` (rows, further rows, rows for programs) and `key_height` Key bar
- [ ] **New · M7** `keybar.per_host` Layouts by host. Rows for programs are there already
- [x] **New · M3** `haptics`, `key_repeat_ms` Feel
- [x] **New · M3** `input_mode` `direct` (default), `composing`, `composer`
- [x] **New · M3** `incognito_keyboard` Off by default: with it Gboard hides its clipboard. Android only
- [x] **New · M3** `composer_enter` Send with or without Enter
- [x] **New · M3** `composer_for_agents` Off by default
- [x] **New · M3** `link_tap` `ask` (default), `open`, `off`
- [x] **New · M4** `touch.swipe_panes` Swipe between panes
- [x] **New · M3** `pinch_zoom` Pinch for text size
- [x] **New · M3** `swipe_sessions`, `volume_keys_resize`, `hide_bar_with_keyboard`, `keep_screen_on`, `show_stats` Small switches
- [x] **New · M4** `size.on_open` `watch` (default) or `take`
- [x] **New · M4** `size.min_columns` Off (default), 80, 100, 120
- [x] **New · M5** `network.data_saver` `auto` (default), `on`, `off`
- [x] **New · M5** `network.background` 15 min, 1 h (default), 4 h, until disconnected
- [x] **New · M5** `security.app_lock` Off, on open, after 1, 5 or 15 min
- [x] **New · M5** `security.hide_in_switcher`, `security.block_screenshots`
- [x] **New · M5** `security.lock_screen_text` Hidden (default) or shown
- [x] **New · M2** `hosts.json` Address, user, key id, jump host. Never a secret. Several routes come with M6
- [x] **New · M6** `hosts.<id>.on_connect` Command for plain SSH
- [ ] **New · M9** `push.<host>` Off by default

## 12. Settings pages

The desktop's names and search words, so people find things. The groups are made for a phone: fewer rows per page, and only pages that have something on them.

- [x] **New · M3** Pages in groups, live preview, sliders with single steps
- [x] **Same · M7** Search over all settings, at the top of the list
- [x] **Adapted · M7** Problems in the host's file are shown on top of its pages
- [x] **Same · M7** "Applies to" picker for shared and single-host settings
- [x] **Adapted · M7** Host settings are saved at once, with Undo. No Apply and Discard

The desktop's pages, and where they go:

| Group | Pages |
|---|---|
| Look | Appearance, Prompt |
| Behavior | Keyboard, Mouse & clipboard, Tabs & panes, Notifications |
| Shell | Shell, Environment, History, Plugins |
| Commands | Aliases, Expansions, Snippets, Custom commands |
| Connections | Hosts, Network, Sync |
| Maintenance | Troubleshooting, Backup & reset, About |

- [x] **Adapted · M7** Appearance (without window opacity, blur and title bar)
- [x] **Same · M7** Prompt
- [x] **Adapted · M7** Keyboard (shortcuts for hardware keyboards)
- [x] **Adapted · M7** Mouse & clipboard becomes three pages: Touch and screen, Copy and paste, Mouse and trackpad
- [x] **Adapted · M7** Tabs & panes, including agent hooks and size
- [x] **Adapted · M7** Notifications
- [x] **Same · M7** Shell
- [x] **Same · M7** Environment
- [x] **Same · M7** History
- [x] **Same · M7** Plugins
- [x] **Same · M7** Aliases
- [x] **Same · M7** Expansions
- [x] **Same · M7** Snippets
- [x] **Same · M7** Custom commands
- [x] **Adapted · M7** Hosts, with routes and keys
- [ ] **Adapted · M7** Network, with paired devices and route state
- [x] **Same · M7** Sync
- [ ] **Adapted · M7** Troubleshooting: overrides, startup time, configuration, problems of phone and host, connection log
- [x] **Adapted · M7** Backup & reset: export and import a profile through the share sheet
- [x] **Adapted · M7** About: app, core and protocol versions, licences
- [x] **New · M3** Key bar
- [x] **New · M5** Security and privacy
- [x] **New · M5** Data and background

## 13. Protocol messages

What the app must send and understand. `goatty-client` already handles these, so a tick means the app uses it and a test covers it.

### Client to daemon

- [x] **M1** `Hello`, `Ping`, `Rtt`, `Compress`
- [x] **M1** `ListSessions`, `Create`, `Attach`, `Detach`
- [x] **M1** `Input`, `Resize`, `Ack`
- [x] **M2** `FetchHistory`, `SetPalette`
- [x] **M4** `TakeSize`, `Kill`
- [x] **M4** `ListWorkspaces`, `JoinWorkspace`, `LeaveWorkspace`, `CreateWorkspace`, `SaveWorkspace`, `RenameWorkspace`, `CloseWorkspace`, `GetWorkspace`, `SetWorkspacePeers`
- [x] **M3** `StatPath`
- [x] **M7** `ReadFile`
- [ ] **M7** `Run`
- [x] **M6** `Net`, `Platform`, `InstallDaemon`, `Restart`
- [x] **M7** `GetHostSettings`, `SetHostSettings`, `ListGenerations`, `Rollback`, `ReloadShells`
- [x] **M7** `Plugin`, `Shell`
- [x] **M7** `Shared`
- [x] **M5** `SetStreamMode`, `SetStreamPolicy`, `InputV2`, `AttachResume`, `StateAck`, `EvictConnection`, `WatchSessions`
- [ ] **M6** `WatchLook`
- `SendInput`, `Shutdown` Used by the command line tool. Not used by the app
- `RetiredSaveLayout`, `RetiredClaimLayout`, `RetiredListLayouts`, `RetiredClaimLayoutId`, `RetiredReleaseLayout` Retired. Never sent

### Daemon to client

- [x] **M1** `Hello`, `Pong`, `Ok`, `Error`, `FlowWindow`, `Zstd`
- [x] **M1** `Sessions`, `Attached`, `Output`, `Resync`, `Exited`
- [x] **M2** `TopLine`, `History`, `Process`, `Cwd`
- [x] **M4** `SizeControl`
- [x] **M4** `Workspaces`, `Joined`, `WorkspaceSaved`, `WorkspaceLayout`, `LayoutChanged`, `WorkspacesChanged`
- [x] **M3** `PathStat`
- [x] **M7** `FileData`
- [x] **M6** `Net`, `Platform`, `Installed`
- [ ] **M6** `HostLook`
- [x] **M7** `HostSettings`, `HostSettingsApplied`, `Generations`, `ShellsReloaded`
- [x] **M7** `Plugin`, `Shell`
- [x] **M7** `Shared`
- [x] **M5** `ConnectionToken`, `StreamPolicy`, `InputAck`, `ScreenPatch`, `Resumed`, `TermEvent`, `SessionsChanged`
- `RetiredLayout`, `RetiredLayouts` Retired. Ignored

## 14. Desktop only

Besides the settings and actions marked above:

- A goattyd on the device itself, and system service setup
- The `goatty` command line tool and `goatty open`
- App updater, installers and system packages
- Window effects, title bar styles, global menu
- Opening files in local programs and folders in a file manager
- Dropping files from a file manager (phones get "Send a file" in M9)
- Starting WSL through `wsl.exe`

## 15. iOS

Everything here but push, Live Activity and several windows is built and works in the simulator. A tick means it has the level of Android on a real iPhone or iPad.

- [ ] Terminal display (section 1)
- [ ] Touch, keyboard, IME, key bar (section 2)
- [ ] Start screen and resume (section 3)
- [ ] Tabs, panes, workspaces (section 3)
- [ ] SSH, Tailscale, plain SSH (section 4)
- [ ] Secure Enclave keys, Keychain (section 4)
- [ ] Suspend, clean detach, fast resume (architecture, section 12)
- [ ] Agents and in-app notifications (section 5)
- [ ] Push and Live Activity, M9 (section 5)
- [ ] Shell features (section 6)
- [ ] App lock and privacy (section 7)
- [ ] All actions and settings (sections 8 to 12)
- [ ] iPad: splits, windows, keyboard, pointer
