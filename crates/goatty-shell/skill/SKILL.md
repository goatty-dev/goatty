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
4. **Never pass `--yes` to `goattyd plugin install|create|reload|update`** unless the user explicitly asked: plugins run code, so the user approves them. Run `goatty open goatty://plugins/<id>` instead: it shows the user the review in goatty, where they approve it with one click.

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

You can do all of this yourself. The user only approves the result in goatty, and never has to type a command.

1. **Write the scripts** somewhere temporary. The file name without its extension is the command, so first check that the name is free: `command -v NAME` must print nothing. `create` refuses a name that another program already has on PATH, because the script would never run by that name.
2. **Create the plugin:**
   ```sh
   goattyd plugin create my-tools --script ./upload --script ./upload-link --summary "My upload helpers"
   ```
   This writes `~/.config/goatty/plugins/my-tools/` (Windows: `%APPDATA%\goatty\plugins\my-tools\`): `plugin.toml` and `scripts/`. Without a terminal it prints the plan and stops before the install with "not installed yet". That is expected, not an error.
3. **Add settings, variables, commands and snippets** by editing `plugin.toml` there (example below). After each edit, check it:
   ```sh
   goattyd plugin validate my-tools     # the daemon's own checks and the plan the user will see; installs nothing
   ```
   Use this, not `goatty-plugin validate`: that is a separate build, which may be older than the user's goattyd. Read the ⚠ warnings in the plan (a name hidden on PATH, a missing `#!` line).
4. **Let the user approve it:**
   ```sh
   goatty open goatty://plugins/my-tools  # opens the review in goatty: the user clicks Install (or Reload after changes)
   goattyd plugin list                    # shows the plugin once it's installed
   ```
   Later edits work the same way: bump `version`, run `goattyd plugin validate my-tools`, then `goatty open goatty://plugins/my-tools`, which opens the review of what changed. In a terminal, the user can approve with `goattyd plugin reload my-tools` instead.
5. **It syncs by default.** On a host that follows the shared config, the install shares the plugin with the user's other hosts. That happens whether the user clicks Install in goatty (with "Applies to" on all synced hosts) or runs `create`/`reload`/`install --path` in a terminal. The other hosts install it the next time they sync, without asking again. Don't turn that off on your own:
   - Keep it on this host only when the user asks for that, or when it can't work elsewhere (it drives hardware or paths only this machine has). In a terminal that is `--host` on `create`/`reload`/`install --path`. For a plugin that's already shared, use `goattyd plugin share my-tools --remove`, or the "Share with your other hosts" switch on the plugin's page. Tell the user you did it and how to undo it.
   - The shared config only carries text files, at most 48 KiB together, and no `[[package]]` downloads. If the plugin needs more, the install says it stays on this host: tell the user.
   - If it was installed without sharing (an older goattyd, or `--host`), `goattyd plugin share my-tools` shares it, and so does the switch on the plugin's page. `goattyd plugin reload my-tools` also shares it when nothing changed, unless the user took it out of the shared config.

```toml
schema = 1
id = "my-tools"
name = "my-tools"
version = "0.2.0"                  # bump it on every change
summary = "My upload helpers"
publisher = "me"

[compat]
shells = ["zsh", "powershell"]
os = ["linux", "macos"]            # every OS that one of the scripts below runs on

[[script]]                         # put on PATH in goatty shells
name = "upload"                    # the command name
file = "scripts/upload"            # the file in the plugin (Unix: no extension, needs a #! line)
os = ["linux", "macos"]            # Windows: a second [[script]] with the same name,
                                   # file = "scripts/upload.ps1", os = ["windows"]
description = "Upload a file"

[[setting]]                        # shown on the plugin's page in Settings → Plugins
id = "server"
label = "Server URL"
type = "string"                    # bool | string | integer | path | list | choice | secret
default = "https://cloud.example.org"

[[setting]]
id = "expire_days"
label = "Link expires after (days)"
type = "integer"
default = 7                        # numbers and bools without quotes
min = 0

[[setting]]
id = "password"
label = "App password"
help = "Create one in your cloud's security settings."
type = "secret"                    # entered on the plugin's page; {password} is the FILE holding it

[[env]]                            # exported in goatty shells, so the scripts read it
name = "MY_TOOLS_SERVER"
value = "{server}"

[[env]]
name = "MY_TOOLS_PASSWORD_FILE"
value = "{password}"

[permissions]                      # one reason for each kind of thing the plugin does
binaries = "My own scripts, put on PATH in goatty shells so I can run them by name."
env = "Tells the upload scripts which server and password file to use."
```

- **Secrets go into a `type = "secret"` setting, never another kind.** Other setting values are stored in plain text in `host.json`, and they travel to the user's other hosts when the plugin is shared. A secret is kept on each host in its own file (mode 600) and never leaves it: in templates `{password}` is that file's path, so export the path (as `MY_TOOLS_PASSWORD_FILE` above) and have the script read the file (`cat "$MY_TOOLS_PASSWORD_FILE"`), with a clear message when it's missing. The user enters it on the plugin's page in goatty, or with `goattyd plugin set ID KEY -` (the value on stdin). **Never ask the user to paste a secret into the chat**, and never put one on a command line. Secret settings need goatty 0.4.6 or newer (`[compat] goatty = ">=0.4.6"`); for older hosts use a `path` setting that points at a file with mode 600.
- **Scripts are per OS, and personal plugins sync to the user's other hosts, which may run Windows or macOS.** On Windows a script is `name.ps1` (or `.cmd`/`.bat`); Unix files (no extension or `.sh`) never run there. When you write a script, **ask the user whether their Windows or macOS machines should get a working version too**, and if so add one `[[script]]` per OS with the same `name`, and every OS in `[compat] os`. Keep macOS in mind for Unix scripts: BSD `sed`/`date`/`readlink` differ from GNU ones.
- Palette commands (`[[command]]`) and snippets (`[[snippet]]`) can run the plugin's scripts by name. A snippet input with `multiple = true` takes several values, each its own quoted word: it works on `choice`, `path` and `folder` inputs and on inputs with a `source`, so `upload {files}` can ask for several files (path/folder need goatty 0.4.6 or newer: set `[compat] goatty = ">=0.4.6"`).
- `docs/plugins.md` in goatty's repository documents every manifest field, and so does the template that the comment at the top of the generated `plugin.toml` links to.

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
goattyd plugin validate ./my-plugin  # check a plugin folder against this goattyd (installs nothing)
goattyd plugin install --path ./my-plugin   # a plugin folder you didn't create with `plugin create` (needs a terminal)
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
