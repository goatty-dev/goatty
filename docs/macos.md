# goatty on macOS

goatty runs on macOS 11 (Big Sur) or newer, on Apple silicon and Intel. The GUI uses gpui's native macOS backend (Metal). Releases ship one universal `goatty.app` (docs/releasing.md); this page is for building and testing it on your own Mac, and for what's different on a Mac.

## Build and run

You need:

- **Xcode**, not only the Command Line Tools: gpui's build script compiles its Metal shaders with `xcrun metal`, which only Xcode has. After installing it, select it once: `sudo xcode-select -s /Applications/Xcode.app`, and accept its license (`sudo xcodebuild -license accept`). `xcrun --find metal` should print a path.
- **Rust** through [rustup](https://rustup.rs). The nix dev shell is Linux-only.

Cross-compiling from Linux doesn't work (the shader step needs Apple's tools), so CI builds and tests the Mac app on `macos-latest` (`.github/workflows/macos.yml`: every night, and in pull requests that change macOS code).

```sh
cargo run --release -p goatty-app --bin goatty    # = just run
cargo test -p goatty-app -p goatty-config          # what CI runs on the Mac, plus the daemon crates
```

`cargo run` starts the bare binary, which works but isn't an app: no Dock icon of its own, no notifications (they need a bundle id). To try it as users get it:

```sh
just app                  # = scripts/package-macos.sh --profile release --no-dmg, then open dist/goatty.app
just app --universal      # Apple silicon and Intel in one app (needs both Rust targets; the script adds them)
scripts/package-macos.sh  # what a release does: dist profile, .dmg and .zip
```

`scripts/package-macos.sh --help` lists the options. Without `MACOS_SIGN_IDENTITY` it signs ad hoc: the app runs on the Mac that built it. If you copy it to another Mac and Gatekeeper says it can't be opened, remove the quarantine flag: `xattr -dr com.apple.quarantine goatty.app`. Signing with a Developer ID and notarizing is in [releasing.md](releasing.md#macos-signing).

To bundle the static Linux goattyds that goatty installs on remote hosts, put them into `remote/` (download `goattyd-x86_64-linux` and `goattyd-aarch64-linux` from a release) before running the script. Without them, goatty can't install goattyd on a Linux host: it explains how to install it there by hand, or connects with plain SSH. For remote Macs, `--universal` puts one goattyd per CPU into the app; a single-CPU build uploads its own goattyd to Macs with the same CPU.

`goatty` in `goatty.app/Contents/MacOS` finds `goattyd` beside it. A symlink to it (`~/.local/bin/goatty` from `get-goatty.sh`, Homebrew's `bin`) works too: goatty resolves its own path before looking.

## What's different on a Mac

**Shortcuts use Cmd.** The defaults on macOS are a separate table (`MACOS_DEFAULT_BINDINGS` in `crates/goatty-config/src/keys.rs`), so Ctrl and Option keep reaching the terminal: Ctrl+C interrupts, Ctrl+R searches history.

| | macOS | Linux and Windows |
|---|---|---|
| copy, paste | Cmd+C, Cmd+V | Ctrl+Shift+C (or Ctrl+C with a selection), Ctrl+V |
| new tab, new window | Cmd+T, Cmd+N | Ctrl+Shift+T, Ctrl+Shift+N |
| close pane, tab | Cmd+W, Cmd+Shift+W | Ctrl+Shift+W |
| next, previous tab | Cmd+Shift+], Cmd+Shift+[ (or Ctrl+Tab) | Ctrl+Tab, Ctrl+PgDn |
| tab 1…8, last tab | Cmd+1…8, Cmd+9 | Alt+1…8, Alt+9 |
| split right, down | Cmd+D, Cmd+Shift+D | Ctrl+Shift+E, Ctrl+Shift+O |
| move between, resize panes | Cmd+Option+arrows, Cmd+Ctrl+arrows | Alt+arrows, Alt+Shift+arrows |
| settings, palette | Cmd+,, Cmd+Shift+P | Ctrl+,, Ctrl+Shift+P |
| find, text size | Cmd+F, Cmd+= / Cmd+- / Cmd+0 | Ctrl+Shift+F, Ctrl+= / Ctrl+- / Ctrl+0 |
| previous, next prompt | Cmd+Up, Cmd+Down | Ctrl+Shift+Up, Ctrl+Shift+Down |

Settings → Keyboard shows and changes all of them; an override applies on top of the platform's defaults. The settings window, the palette and the text fields use the Mac's keys too (Cmd+A, Option+arrows by word, Cmd+arrows to the line's ends). In code, bind fixed keys with `ui::platform_key` (`k("ctrl-a", "cmd-a")`), not gpui's `secondary-` modifier (`KeyBinding::new` panics on it), and show the user's key with `context_menu::shortcut_hint` instead of writing "Ctrl+…" into a label.

**Option types characters**, as in Terminal.app: Option+L is `@` on a German layout, and dead keys (Option+U, then a vowel) compose through the macOS input method. *Settings → Keyboard → Use Option as Meta* (`keyboard.option_as_meta`) makes Option send Esc-prefixed keys instead, for Emacs and readline. Either way, Option+Left/Right move by word and Cmd+Left/Right/Backspace go to the line's start or end or delete it, like other Mac terminals.

**The title bar** is goatty's by default: the tabs sit in it, beside the traffic lights, and a double-click zooms or minimizes as set in System Settings. *Settings → Appearance → Title bar* switches to the standard one.

**The menu bar** (`crates/goatty-app/src/app_menu.rs`) has the app menu (About, Settings…, Services, Hide, Quit), Shell, Edit, View, Window and Help, running the same actions as the shortcuts. Closing the last window keeps goatty running, like other Mac apps; click the Dock icon or press Cmd+N for a new window, Cmd+Q quits. Your shells keep running in goattyd either way.

**Environment.** An app started from Finder or the Dock gets launchd's minimal environment. goatty adds what a login shell gets from `/etc/paths`, `/etc/paths.d` and Homebrew to `PATH` (`goatty_term::pty::login_path`), for itself and for every pane's shell. goattyd does the same for its own `PATH` when it starts (launchd agent, over SSH), so plugin plans find Homebrew's copies of tools: for eza, which has no macOS build, that copy is the only one. When there's no `LANG`, panes get a UTF-8 locale from the language and region in System Settings (`goatty_term::pty::default_locale`).

**Privacy prompts.** When a program in a pane asks for the camera, the microphone, contacts, or files in Documents, Desktop or Downloads, macOS asks in goatty's name. `packaging/macos/Info.plist` explains each in the prompt, and the hardened runtime's entitlements (`packaging/macos/goatty.entitlements`) allow them. Users can change their answers in *System Settings → Privacy & Security*.

**goattyd** runs as a launchd agent once enabled (`goattyd service install`), otherwise goatty starts it in the background. Its socket is in `~/Library/Caches/goatty` unless `XDG_RUNTIME_DIR` is set.

## Checks on a real Mac

CI builds the app, runs the tests and signs the bundle. Before publishing, release.yml's test-macos also starts the packaged app on an Apple silicon and an Intel runner and checks that its first window draws (`goatty --smoke-test`, [GUI smoke test](releasing.md#gui-smoke-test)): GitHub's macOS runners have a window server and a Metal device. Nothing in CI types into the window or clicks it, so after changing Mac-specific code, try by hand:

- Typing: `@`, `{`, `|` and `~` on a German or French layout; Option+E, then E (é); Japanese or Chinese input (composition shows under the cursor); holding a letter repeats it.
- Option as Meta on and off: Option+B/F in zsh, Option+Left/Right, Cmd+Left/Right, Cmd+Backspace.
- Cmd shortcuts, and that Ctrl+C, Ctrl+R, Ctrl+A still reach the shell.
- The title bar: traffic lights centered in the tab bar in both tab styles, dragging, double-click, full screen; the settings and welcome windows.
- The menu bar items; closing the last window and clicking the Dock icon; Cmd+Q.
- Starting from Finder: `echo $PATH` and `locale` in a pane, `brew` found.
- Settings → Plugins lists the official registry: ripgrep installs its `aarch64-macos` build; eza says to use the package manager until `brew install eza`, then installs using Homebrew's copy (also with goattyd as a launchd agent); on Apple silicon without Rosetta, a plugin with only an Intel build says how to install Rosetta.
- `goatty --ssh host` installs the bundled goattyd on a remote Linux host and on another Mac (a Mac mini: Settings → General → Sharing → Remote Login), and the Mac's sessions are still there after closing the window and connecting again.
