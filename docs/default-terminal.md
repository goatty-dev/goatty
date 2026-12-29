# goatty as the default terminal

Launchers, file managers and scripts start a terminal with a program in it. goatty takes the options they use, on Linux, macOS and Windows (#697).

```sh
goatty -e htop                                  # a window for htop, closes with it
goatty --hold -e make test                      # stays open after make ends
goatty -d ~/code                                # a fresh tab in ~/code
goatty --title Notes --app-id org.me.notes -e nvim notes.md
goatty -o font.size=16 -e btop                  # a setting for this run only
```

## The options

| goatty | Also as | What it does |
|---|---|---|
| `-e COMMAND [ARG…]` | `--command` | Run COMMAND in a window of its own. Everything after it belongs to COMMAND, so goatty's own options go before it |
| `--hold` | `--keep-open`, `--wait-after-command` | With `-e`: keep the window open after COMMAND ends |
| `-d`, `--working-directory DIR` | `--directory`, `--cwd` | Where COMMAND runs, or without `-e` where the fresh tab's shell starts |
| `-T`, `--title TITLE` | | The window's title, in place of the one its programs set |
| `--app-id ID` | `--class` | Wayland app id and X11 window class, for window rules (no effect on macOS and Windows) |
| `--maximized`, `--fullscreen` | `--maximize` | How the window opens |
| `-o`, `--option KEY=VALUE` | `--override` | A setting for this run, not saved (repeatable). The keys are those of `goatty settings show --all` |

## What `goatty -e` does

- **The window is COMMAND's alone.** It joins no workspace, isn't restored later, and closing it ends COMMAND: the program runs in goatty itself, not in `goattyd`. For a command that keeps running in a tab, use `goatty run -- COMMAND`.
- **COMMAND gets the caller's directory and environment**, with goatty's tools added to `PATH`. It is started directly, without a shell. A single argument with spaces (`-e 'htop -d 5'`) runs as a command line if no program has that name.
- **goatty waits for COMMAND and exits with its status**, so scripts can use it. It exits with 0 if the window is closed first. With `--hold` it waits until the window closes.
- **A running goatty opens the window**, which saves starting another process. With `-o`, or if no goatty runs, the new process shows it and ends with it.

## Linux

Desktops that follow the [default terminal proposal](https://github.com/Vladimir-csp/xdg-terminal-exec) (`xdg-terminal-exec`) read goatty's options from its desktop file (`X-TerminalArgExec` and the like). Choose goatty with:

```sh
echo dev.goatty.goatty.desktop > ~/.config/xdg-terminals.list
```

Elsewhere, set the terminal command to `goatty`, e.g. `TERMINAL=goatty`, or `goatty -e` where a program follows. goatty never sets any of this itself.

## macOS and Windows

The options are the same in every shell: `goatty -e lazygit`, and on Windows `goatty -d C:\src -e pwsh -NoLogo`. On Windows `-e` finds `.cmd` and `.bat` programs through `PATHEXT`. goatty can't be Windows' *default terminal application*, the setting that decides which window opens for a console program: that needs a COM server that takes consoles over, which goatty doesn't have.
