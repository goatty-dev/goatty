---
paths:
  - "crates/goatty-app/**"
---
# goatty-app (GPUI client)

- Shortcuts are GPUI actions (`actions.rs`, `Terminal` key context), never `match` arms in `on_key`. Bound actions run before the raw key handler. Unbound keys go to the shell through `terminal/keys.rs`.
- macOS has its own default shortcuts (`goatty_config::keys::MACOS_DEFAULT_BINDINGS`, Cmd-based, leaving Ctrl and Option to the terminal); a new default binding goes into both tables. Fixed in-widget keys use `ui::platform_key` (`k("ctrl-a", "cmd-a")`), never gpui's `secondary-` in `KeyBinding::new`: it only parses through `KeyBinding::load` and panics at startup otherwise. A new fixed table goes into the `fixed_bindings_parse` test in `actions.rs`. Labels and tooltips show the user's binding through `context_menu::shortcut_hint`/`shortcut_or`, never a hard-coded "Ctrl+…" (`docs/macos.md`).
- Every new user-facing action gets a `Command` in `command_palette::registry::builtins` with a stable `area.name` id (ids are stored in the recently-used list). Bindable actions also go through `goatty_config::keys::ACTIONS` and `actions::action_by_name` so the palette shows their shortcut.
- Anything that finishes without a visible result reports through `toast`:
  - `toast::show(cx, Toast::success("…"))` for a plain result
  - `Toast::loading` and then `toast::update` for background work
  - `key` for feedback that replaces itself
  - `.action(…)` for buttons
- Right-click menus are `ui::context_menu` entries (icon, label, the action's shortcut via `Item::action`), opened by `Workspace` (`workspace/menu.rs`); a pane adds its part through `TerminalView::menu_entries`. A new action that fits a pane's or tab's context belongs in that menu too, kept short: group with separators, hide what can't apply here, disable (with a reason) what can't apply right now.
- Workspaces (`workspace/sync.rs`, `workspace/store.rs`, `workspace/multi.rs`, `docs/workspaces.md`): what goes into the shared layout (`saved::Layout`) is shared by every window showing it; per-window state (active tab, focus, zoom, window size) never goes there (`reopen::WindowRecord` keeps what a window needs back, while `store::Store` keeps the app-global multi-host workspace catalog). Change a host's tabs through the window's tabs and `save_layout`, or through `reconcile` with a target layout; panes that leave a window call `Session::release_view`, never `detach` (another window may show the session). A window's workspace is a `WorkspaceUid` across hosts (`saved::Join::current`): switch, rename and close through `switch_workspace_uid`/`rename_workspace_uid`/`close_workspace_uid` so every host follows, never one host's slice alone.
- A computer can have several routes (`routes.rs`, `docs/remote-architecture.md` §5a). Never compare endpoints to tell hosts apart: use `routes::same_host`. `Connection::endpoint()` is the host's name and identity, `Connection::route()` is how the link goes right now (is it SSH, where to install goattyd). Lists show `hosts::listed`, not `hosts::current`.
- Panes don't touch the window. `TerminalView` emits `TerminalEvent`s, and `Workspace` owns titles, closing, tabs and splits.
- Read client settings from the `AppSettings` global and change them only through `AppSettings::update`. Host settings go through the daemon (`HostLink`/`HostService`); never write another host's file.
- Never toggle `display` from a hover style (`.hidden().group_hover(…, |s| s.flex())`): gpui decides it from different hover state in prepaint and paint and panics ("must call prepaint before paint") when they disagree. For something that shows on hover and takes no room otherwise, use `ui::controls::reveal_on_group_hover`; otherwise toggle visibility or opacity.
- Floating surfaces (menus, popovers, toasts, dialogs) start from `Elevation::X.card(ui)` and put a band along their bottom edge in `Elevation::X.footer(ui)`, as the last child. gpui's `overflow_hidden` clips to a rectangle, so anything else that fills an edge of a rounded card paints square corners past it: keep it off the corners with padding. The level radii are private to `ui::style` so cards can't round by hand; `palette_footer_corners` (`--features ui-snapshots -- --ignored`) checks the pixels.
- Reuse the widgets in `ui/` (controls, text_input, color_picker, and icons, whose SVGs are in `assets/icons/`) before writing new ones. Settings pages are built from `settings_window/kit.rs`; the look is in `settings-ui.md`.
- `cargo test` can't check GUI behaviour. Tell the user in your reply what to try by hand; don't file an issue for it.
