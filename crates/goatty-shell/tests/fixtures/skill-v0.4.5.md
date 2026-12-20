---
name: goatty
description: >-
  Control and configure the Goatty terminal: launch persistent dev servers or
  commands in visible tabs, splits, or floating panes; create toggleable
  snippets, expansions, aliases, custom commands, shortcuts, and personal
  plugins with scripts that sync to the user's other hosts;
  and inspect or adjust Goatty client/host settings, themes, and managed shell.
  Use when working inside Goatty or when the user asks to run a dev server in
  Goatty, save reusable shell helpers, bind a shortcut, or troubleshoot Goatty.
---
<!-- goatty-managed-skill -->

# Goatty

Goatty splits configuration into two CLIs:
- **`goatty`** (client, `settings.json`, live-reloaded): themes, fonts, UI, custom commands, keybindings, opening panes/links.
- **`goattyd`** (host, `host.json` + validated generations + `shared.json` sync): managed shell (zsh/PowerShell), aliases, expansions, snippets, plugins, sessions.

**Rules:**
1. **Never hand-edit `host.json`.** Always use `goattyd` subcommands so configs are validated, versioned as rollbackable generations, and signed for shared sync.
2. On synced hosts, host edits default to this host only (`--host`); pass **`--shared`** when the user wants the change across all synced hosts.
3. After changing aliases, expansions, or shell/plugin settings, run `goattyd shell reload` (snippets and client settings apply immediately).
4. **Never pass `--yes` to `goattyd plugin install`** for third-party registry plugins unless the user explicitly asked—open `goatty open goatty://plugins/<id>` so the user reviews permissions first.

## Run persistent commands in visible panes

Use `goatty run` instead of a hidden background shell for dev servers, watchers, tunnels, or long logs so the user can see output and Ctrl+C it:

```sh
# Floating pane over the current tab (stays open if it exits/crashes)
goatty run --float --keep-open --title "Dev server" -- npm run dev

# Split right or new background tab (prints the numeric session id)
SID=$(goatty run --tab --no-focus --keep-open --title "API" -- cargo watch -x run)
goattyd kill "$SID"    # stop it later
```

Flags: `--tab` (default) | `--split right|down|left|up` | `--float`, `--cwd DIR` (default: current dir), `--title TITLE`, `--keep-open`, `--no-focus`. Omit the command to open an interactive shell. Inside a Goatty session, `GOATTY_SESSION_ID` automatically targets the current tab/window.

## Choose the right helper primitive

| Need | Use | Discoverable in |
|---|---|---|
| Short command alias (`gs` → `git status`) | `goattyd alias add` | Settings → Aliases |
| Open file by extension (`README.md`) | `goattyd alias add --suffix` | Settings → Aliases |
| Expand while typing on Space (`gc`, `\| top 20`) | `goattyd expansion add` | Settings → Expansions |
| 1-line command with interactive blanks (`ffmpeg`, `docker`) | `goattyd snippet import -` | `Ctrl+Shift+S`, Settings → Snippets |
| Command palette action / keyboard shortcut / send keys | `goatty command add` | `Ctrl+Shift+P`, Settings → Custom commands |
| Multi-line helper script (several lines, a loop, a function others call) | Personal plugin with `[[script]]` (`goattyd plugin create`) | Settings → Plugins (Personal) |
| Bundled tool + settings UI + shell code + commands | Personal plugin (`plugin.toml`) | Settings → Plugins |

Don't cram multi-line logic into an alias or snippet: put it in a script of a personal plugin. It's reviewed once, lands on PATH in goatty shells (so `xargs`, subshells and custom commands can run it), and syncs to the user's other hosts.

## Personal plugins (scripts on PATH, synced)

```sh
# Write the script somewhere temporary, then:
goattyd plugin create my-tools --script ./upload --summary "My upload helpers"
#   → ~/.config/goatty/plugins/my-tools/ (Windows: %APPDATA%\goatty\plugins\my-tools\), installed
# Later: edit scripts/ or plugin.toml there, bump `version`, then
goattyd plugin reload my-tools        # shows the diff and asks; the user approves
goattyd plugin share my-tools         # every synced host gets it (each reviews it once)
```

- The script's file name (without extension) is the command name. Unix scripts need a `#!` line (`#!/bin/sh`, `#!/usr/bin/env python3`).
- **Scripts are per OS, and personal plugins sync to the user's other hosts, which may run Windows or macOS.** On Windows a script is `name.ps1` (or `.cmd`/`.bat`); Unix files (no extension or `.sh`) never run there. When you write a script, **ask the user whether their Windows or macOS machines should get a working version too**, and if so add one `[[script]]` per OS with the same `name` (`scripts/upload` with `os = ["linux", "macos"]`, `scripts/upload.ps1` with `os = ["windows"]`, and every OS in `[compat] os`). Keep macOS in mind for Unix scripts: BSD `sed`/`date`/`readlink` differ from GNU ones.
- Let the user approve `create`/`reload` themselves (don't pass `--yes` unless they asked): the review shows each script in full.

## Create toggleable snippets (rich typed blanks)

Quick text-only snippet:
```sh
goattyd snippet add "Cut video" 'ffmpeg -i {input} -ss {start} -to {end} -c copy {output}' -d "Trim without re-encoding" -t video
```

For typed inputs (`text`, `path`, `folder`, `integer`, `number`, `choice`, `flag`), defaults, `optional`, `multiple`, or live suggestion sources (`source.run` or user `source.sh`), pipe TOML to **`goattyd snippet import -`**:

```sh
goattyd snippet import - <<'EOF'
[[snippet]]
id = "ffmpeg-convert"
title = "Convert video format"
description = "Transcode a video to MP4, WebM, or GIF."
tags = ["video", "ffmpeg"]
safety = "changes"
line = "ffmpeg -i {input} {scale} {output}"

[[snippet.input]]
id = "input"
label = "Input file"
type = "path"
must_exist = true

[[snippet.input]]
id = "scale"
label = "Scale down to 720p"
type = "flag"
on = "-vf scale=-2:720"

[[snippet.input]]
id = "output"
label = "Output file"
type = "text"
default = "out.mp4"
EOF
```

Keep `{placeholder}` **outside quotes** (Goatty quotes every value safely). Toggle or remove:
```sh
goattyd snippet list
goattyd snippet disable ffmpeg-convert   # or enable / rm
```

## Aliases, expansions, custom commands & shortcuts

```sh
# Aliases & suffix aliases (add --shared for all synced hosts)
goattyd alias add gs git status -g Git -d "Short status"
goattyd alias add --suffix md bat --paging=always

# Expansions ({cursor} places cursor; --command or --anywhere)
goattyd expansion add gc 'git commit -m "{cursor}"' -g Git
goattyd expansion add '| top {n}' '| head -n {n}' --number n

# Custom palette commands & keybindings (live-reloaded in running windows)
goatty command add "Lazygit" --run lazygit --open-in split-right --key ctrl-alt-g
goatty command add "Quit Vim" --keys escape :wq enter --when-program vim --when-program nvim
goatty command list
goatty command rm lazygit

# Keybindings (built-in actions, custom.<id>, or plugin.<plugin>.<cmd>)
goatty keybind list --changed
goatty keybind set custom.lazygit ctrl-alt-g
goatty keybind unset custom.lazygit
```

## Settings, themes, plugins & troubleshooting

```sh
goatty settings show [KEY]             # client settings (settings.json)
goatty settings set font.size 15
goatty theme list && goatty theme set nord [--for light|dark]

goattyd settings show [KEY]            # host settings (host.json)
goattyd settings set history.size 50000 [--shared|--host]
goattyd shell status                   # diagnostics, startup time, missing tools
goattyd shell generations              # list generations
goattyd shell diff [N]                 # preview/inspect generated shell diffs
goattyd shell rollback [N]             # revert to a previous generation
goattyd shell reload                   # reload running managed shells
goattyd sync status                    # shared config status across hosts

goattyd plugin list
goattyd plugin search <query>
goattyd plugin install --path ./my-plugin   # a plugin folder you didn't create with `plugin create`
```

## Show results in the Goatty UI

Deep links are navigate-only and great for showing beginners where to inspect or toggle what you created:
```sh
goatty open goatty://settings/snippets
goatty open goatty://settings/custom-commands
goatty open goatty://settings/aliases
goatty open goatty://settings/expansions
goatty open goatty://settings/keyboard
goatty open goatty://plugins/<id>
```
