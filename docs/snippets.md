# Snippets and expansions (#89, #380)

A guided command helper for people who don't know a command by heart yet.

- **Snippets**: you search for what you want to do ("find big files", "extract", "stop a program"), goatty asks for the missing values one at a time (with suggestions such as your running programs or the repository's branches), shows the finished command and puts it on your prompt to read and run. Nothing runs until you press Enter.
- **Expansions**: short words turn into a command while you type, like fish's abbreviations. `| top 20` followed by Space becomes `| head -n 20`; `gc` at the start of a command can become `git commit -m "▏"` with the cursor between the quotes.

Plugins ship both as data (`[[snippet]]`, `[[expansion]]`); the user keeps their own in `host.json`. goatty comes with the **Basics** pack (`crates/goatty-shell/plugins/basics/plugin.toml`): about 35 everyday snippets and ten expansions, on by default, turned off like any built-in plugin; each of its expansions can be switched off on its own. Commands differ by system, so a snippet or expansion with an `os` line is offered only there: the unix commands on Linux and macOS, and a PowerShell version (its own entry with the same expansion words, or a `-windows` id for a snippet) on Windows. A task with no Windows version (`watch`, `chmod`, `du`) is not offered on Windows.

## Using it

- **Ctrl+Shift+S** (action `snippets`; palette: "Snippets: Find and fill in a command") opens the picker over the panes: fuzzy search over titles (highlighted), descriptions, tags, keywords and the command itself; topic chips (Tab / Shift+Tab step through them); recently used snippets first; snippets whose program the host doesn't have go last, dimmed ("Needs ip, which this host doesn't have"). A row is the title and one line of description; a plugin's snippets name the plugin on the right (yours say "Yours", the Basics nothing), and a snippet that deletes data has a small red trash icon (its tooltip says what that means). Topic tags and the "Makes changes" safety level aren't shown in the list: tags are the chips above it, and nearly every snippet changes something. The selected one's command is shown below with its blanks (`ping -c 4 ‹Computer or website›`, defaults filled in), where it comes from, how many blanks are left and, for a destructive one, "Deletes data, there's no undo".
- **Enter** fills it in, in the command palette's input mode (#91): one field per blank, the finished line above the fields updating as you type (the blank being asked highlighted), Enter next, Esc back (on the first field: back to the picker, where you were), Tab fills in a suggestion. The last Enter puts the line on the prompt of the focused pane, at the cursor, without pressing Enter. It goes through the paste check like any paste, so a `curl … | sh` still asks first. When another program runs in the pane or the tab is on another host than the snippet's, goatty offers to copy the line instead (`typing.rs`, shared with plugin palette commands).
- **A field of several values** (`multiple`) shows the values added so far as chips above it (click one to remove it). Enter adds the text or the suggestion picked with ↑↓, and Enter on an empty field goes on. A `path` or `folder` field (#624) lists the folder you're typing in: Enter (or a click) on a listed folder opens it and lists its files instead of adding it, Enter on a file adds it, and typed text is added as it is, so Enter again after opening a folder adds that folder. `must_exist` is checked for each value, a relative one in the pane's folder.
- **The Commands group** in the settings sidebar has the four ways to save a command, each page starting with one line and an example and a link to the neighbour to use instead (#532): **Aliases** (`gs` runs `git status`; you never see the long command), **Expansions** (`gs` turns into `git status` as you type, so you see and can change it), **Snippets** (a command with blanks to fill in, from the picker) and **Custom commands** (a command in the palette, optionally on a key, run in the active tab).
- **Settings → Snippets**: your snippets (edit, delete), the plugins' grouped and folded (the pencil, "Customize a copy", opens one in the editor). Edits are host settings: they go into the draft and are applied with Preview/Apply like the other shell pages.
- **Settings → Expansions** (in the Commands group, between Aliases and Snippets): the `shell.expansions` switch, "Show what was expanded" (`shell.expansion_hint`, not on Windows hosts) and a "Try it" prompt in one card (the line as Space would leave it, the cursor drawn as `▏`, and which rule did it); then search, All / Mine / From plugins chips, your expansions by group and each plugin's in a folded card, like the Aliases page. Every row, yours or a plugin's, has its switch; a group header switches the whole group and says how many are used ("6 of 7"). A row shows what you type (placeholders as pills, where it expands under it) and what it expands to (`{cursor}` as `▏`), its description and why it isn't used ("Switched off", "Replaced by yours", "Replaces the one from Basics"). With none of your own, starter chips open the dialog filled in (`git a`, `gc`, `dcu`, `serve {port}`, `| line {n}`).
- **The expansion dialog**: You type, Expands to (with "+ Cursor" and "+ {name}" to insert the syntax), a type for each placeholder ("Any word" or "Whole number", guessed from the name: `{n}`, `{count}`, `{port}` … take a number), where it expands ("Start of a command" or "Anywhere", guessed from the words until you pick: words starting with `|`, `-`, `>`, `.` or a digit go anywhere), group (completes yours) and description. A preview shows what Space does in a likely place (`ls -la | top 20` → `ls -la | head -n 20`, `gc` on its own). Problems show under the field they're about; a single plain word set to "Anywhere" gets a warning (it would also expand in `echo test`), not a refusal. The pencil on a plugin's row opens it as "Customize expansion": saving makes it yours, and yours replaces the plugin's.
- **Alias or expansion** is one decision. The alias and expansion dialogs start with "Works as: Alias | Expansion": switching it carries what's typed (name, command, group, description) into the other dialog, and saving there moves the entry between `aliases` and `expansions` (keeping its switch). An expansion with blanks or `{cursor}` can't be an alias, and the dialog says which to take out first. Each of your rows has the same move as a button ("Turn into an expansion" on an alias, "Turn into an alias" on an expansion), which says why when it can't (blanks, the cursor, words that aren't an alias name, the name taken). An alias becomes an expansion at the start of a command, with its braces written twice (`{{`); plugin entries aren't moved (customize a copy). The move is in `settings_window/works_as.rs`.
- **The editor**: title, the command line (typing `{name}` into it adds an input row: question, type, starting value, choices / "yes adds" / a suggestions command, optional), description, tags, and what running it does (goatty's guess, or yours). The finished line with its blanks is shown as you type; problems (a placeholder inside quotes, an unused input) show before saving.
- **"Snippets: Save the last command as a snippet…"** (palette) takes the focused pane's last command line (from the OSC 133 prompt marks, prompt stripped) into a new snippet in the editor, where `{name}`s turn parts of it into blanks.
- **CLI** on the host: `goattyd snippet list | show ID [--plugin P] | add TITLE LINE [-d DESC] [-t TAG]… [--disabled] | enable|disable ID… | rm ID… | export [FILE] | import FILE|- [--force]`, and `goattyd expansion list | add SAY TO [--command|--anywhere] [--number N]… [-g GROUP] [-d DESC] | rm ID… | enable|disable [KEY…] [--plugin P]` (all mutating commands accept `--shared` / `--host`). Export/import use the manifest's format (`[[snippet]]`, `[[expansion]]`), so a pack moves between hosts and into a plugin unchanged. Profile export and the shared shell config (#313) carry `snippets` and `expansions` with the other host settings (each one an entry of its own).

## The format

```toml
[[snippet]]
id          = "switch-branch"             # lowercase letters, digits, - (the key in host.json for your own)
title       = "Switch to a branch"
description = "Moves your working copy to another branch."
tags        = ["git", "branch"]           # topic chips in the picker
keywords    = ["checkout"]                # other words people search for
safety      = "changes"                   # safe | changes | destructive; without it goatty guesses from the line
line        = "git switch {branch}"       # one line of shell text; {input} placeholders are the only variable parts

[[snippet.input]]                          # asked in order; the [[command.input]] fields (#91):
id    = "branch"                           # label, placeholder, help, type (text, integer, number, path,
label = "Branch"                           # folder, choice, flag), default, optional, min/max, pattern
strict = true                              # + pattern_help, choices, must_exist; and:
# multiple = true                          # several values, each its own quoted word (`git add {files}`): choice,
#                                          # path and folder inputs and inputs with a source (path/folder: goatty 0.4.6+)
# type = "flag", on = "-r"                 # yes/no: "yes" inserts the text, "no" nothing

[snippet.input.source]                     # suggestions, run on the tab's host
run     = ["git", "for-each-ref", "--format=%(refname:short)\t%(contents:subject)", "refs/heads"]
split   = "\t"                             # columns: a literal string, or " " for runs of spaces
column  = 1                                # the value (default 1)
# detail = 2                               # shown dimmed (default: the other columns)
# label = 2                                # shown and searched instead of the value (a name for a pid)
# skip = 1                                 # header lines (docker ps)
# cwd = "home"                             # default "pane": the focused pane's directory
on_fail = "Not in a git repository"        # under the field when it fails or prints nothing
# timeout = 2                              # seconds (default 2, at most 10; exit 75 + stderr note to answer "pending" and retry)

[[expansion]]
id          = "top"                        # optional: the key users switch it off by (default: the words of say)
say         = "| top {n}"                  # words and {name} placeholders; starts and ends with a word (or one placeholder last)
to          = "| head -n {n}"              # {cursor}: where the cursor goes (at most once)
description = "Keep only the first n lines"
position    = "anywhere"                   # anywhere (default) | command
input.n.type = "integer"                   # word (default: anything without spaces) | integer
# os / shells = […]                        # only there, like a snippet's
```

Your own in `host.json` have the same shape without `id` (the key is the id), plus a `group` heading: `"snippets": {"find-big": {"title": …, "line": …, "input": [ … ]}}`, `"expansions": {"gc": {"say": "gc", "to": "git commit -m \"{cursor}\"", "position": "command", "group": "Git", "enabled": false}}`. A plugin's expansion you switched off is `plugins.<id>.disabled_expansions` (its key). They may use a shell pipeline as a source, `source = { sh = "git branch | cut -c3-" }` (you wrote it); plugins can't.

### Rendering a line (`goatty_plugin::snippets`)

- `parse_line` is a small shell lexer (quotes, `$'…'`, backslashes, operators). `{name}` is a placeholder only when `name` is an input id: outside quotes it must be an input (else "no input …", a typo), **inside quotes it's an error** ("put {x} outside quotes, goatty quotes it"), and braces around anything else are the shell's (`{}`, `{a,b}`, `${HOME}`, `awk '{print $1}'`). `{{`/`}}` are literal braces. Quotes must balance, the line is one line without control characters, every input must be used, and a `multiple` placeholder must be a word of its own.
- `Snippet::render`: the author's text stays as written; each value becomes **one quoted word** (`zsh::word`), a `multiple` value several; a path's `~/` stays expandable at the start of a word (`"$HOME"` inside one); an empty optional whole-word value drops out with its space. Only `choice` and `flag` values, which come from the author's own list, go in as written. Hostile values run back unchanged through real `sh` and `zsh` (`snippets::tests::hostile_values_survive_a_real_shell`).
- `Snippet::preview`: the same with `‹label›` blanks, for the picker and the fill-in header.
- `guess_safety`: `rm`, `dd`, `mkfs`, `git reset --hard`, `find -delete`, `docker rm` … destructive; `mv`, `cp`, `chmod`, `tar -x`/`-c`, package installs, `kill`, `sudo`, a `>` into a file … changes; everything else safe. Only a guess for snippets that don't say; the editor shows it.
- `programs`: the first word of each command (after `sudo`, `env`, `VAR=…`), for "Needs docker".

### Suggestion sources: the host runs its own definition

```
picker field ── Request::Suggest { owner, snippet, input, values, cwd } ──► goattyd / local HostService
                                                                          looks the snippet up in ITS lock-verified manifest
◄── Reply::Suggestions { items: [{value, label, detail}], note, truncated, pending }   or host.json; runs it (no shell, no stdin)
```

- **A client never sends a command**, only ids (`goatty_plugin::api::Request::Suggest`, no protocol bump; a plugin palette command's `[command.input.source]` goes the same way as `Request::CommandSuggest { plugin, command, input, values, cwd }`, `goatty_shell::snippets::suggest_command`, argv only). The host finds the source in the enabled plugin's verified manifest (`plugins::active`, which reads the lock without taking the install lock) or in the user's `host.json`, puts the earlier answers in as single argv entries, and runs it (`goatty_shell::snippets::suggest`).
- A plugin's `run[0]` must be one of its package executables, `requires.commands` or `requires.optional` (validation), resolved on goatty's managed PATH (import folders, goattyd's PATH, `shell.path`, goatty's `bin/`). `sh` sources are refused for plugins at validation and again at run time.
- The program runs in the pane's directory (on that host; the home directory when it's unknown or gone), in its own process group, with stdin closed, `GIT_TERMINAL_PROMPT=0` and pagers off, killed with its whole group at the timeout (2 s default, 10 s max) and when it finishes. stdout is capped at 64 KiB / 1000 items ("Showing the first ones"), stderr's first line becomes the note when it fails (or the source's `on_fail`).
- **Pending sources** (#649, #652, #657): a slow source (such as a cold Gradle configuration) can keep its work running in the background and exit with status `75` (`EX_TEMPFAIL`, `snippets::PENDING_EXIT_CODE`) and a progress line on stderr. The host replies with `pending: true` and stderr's first non-empty line (never replaced by `on_fail`), and the picker keeps the field open with a spinner and that message, running the source again every 1.5 s until it answers with exit 0, fails for real, or the user leaves the field or presses Esc. A pending answer may carry items: the host parses stdout on exit 75 like on exit 0, and the picker lists them (pickable, filtered by what's typed) while it keeps asking, so a source with a stale cache can print it, refresh in the background and exit 75 ("here's what I have, ask again"); an exit 75 without items leaves the list empty, not "Nothing to suggest". A later answer replaces the items, keeping the text and the item the user moved to when it's still listed. Before #657 hosts dropped the items on exit 75 and clients ignored them (both fields were already in `Suggestions`), so mixed versions show only the spinner until the source answers with exit 0: the right list, just later. A pending source's background work keeps running after exit (the host clears `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` on Windows and skips the process-group kill on Unix); everything else it left on timeouts or ordinary exits is stopped as before. Every run stays within the 10 s limit; older goatty builds see an ordinary non-zero exit with stderr's message, so no new manifest field or `compat.goatty` bump is needed.
- A `{other}` in `run` makes the source depend on an earlier input ("Fill in Branch first" until it's answered); validation refuses a later one.
- In the app a field's suggestions load off the UI thread when it's asked (spinner, cached per field and earlier answers, stale results dropped), are filtered with the palette's fuzzy matcher by label, value and detail, and Tab/Enter fill them in. An older goattyd answers `Suggest` with an error and the field says so and takes typed text.

### Expansions in the shell

- **Where a rule expands** (`position`). `anywhere` (the default, and what every rule did before #380) matches after the start of the line or a space: pipe helpers (`| top {n}`), redirections (`2null`), flags. `command` matches only where a command starts: at the start of the line (after spaces), after `|`, `;`, `&` (so `&&`), `(` (so `$(`) or `{`, and after `sudo`, `doas`, `env`, `time`, `nohup`, `nice`, `command`, `exec`, `builtin`, `noglob`, `xargs`, `watch`. So `gc` expands in `gc`, `sudo gc` and `make && gc`, never in `echo gc` or `vim gc.rs`. That's what lets a rule be one word: the old "at least two words" rule is gone. A single plain lowercase word set to `anywhere` is allowed for your own (the dialog warns), refused in plugins.
- **The cursor and the space.** `{cursor}` in `to` is where the cursor ends up (`git a` → `git add -A && git commit -m "▏"`). Space then adds no space, and neither does a rule whose `to` ends where you go on typing: inside an open quote, after `=` or `/` (`Compiled::no_space`).
- `snippets::compile` turns each rule into data: an ERE for the end of the text left of the cursor and `to` with each placeholder as `\x01N\x01` (its group) and the cursor as `\x02`. Group 1 is what comes before the words and stays as it is: `(^|[[:space:]])` for `anywhere`; for `command` `((^|[;&|({])[[:space:]]*((sudo|doas|…)[[:space:]]+)*)`, whose inner groups push the placeholders to group 5 on. Then the escaped literal words joined by `[[:space:]]+`, `([0-9]+)` / `([^[:space:]]+)` per placeholder, `$`. `render_table` writes `expansions.zsh` into the generation: arrays of quoted strings (`_goatty_exp_re`, `_to`, `_say`, `_nospace`), indexed by each rule's last word (and, for a rule ending in a placeholder, the word before it). No author-written regex or code reaches zsh; hostile `say`/`to` text stays data (`snippets::tests::the_table_is_quoted_data`). `render_table_powershell` writes the same for PowerShell (`[[:space:]]` as `\s`; .NET numbers groups the same way).
- Errors say which field they're about (`ExpansionError { field: Say | To | Input(name) | Id, message }`): the dialog shows the message under "You type" or "Expands to"; manifests and the CLI print `say: …`.
- `goatty-shell/zsh/expand.zsh` (static) binds Space, Enter and Backspace in the emacs and viins keymaps, sourced right after `compinit` (so autosuggestions and syntax highlighting wrap the widgets, and your own `.zshrc` or additions can still rebind the keys). Space looks up the last word (one hash lookup), tries those rules only, replaces the matched words (the text after a cursor mark goes right of the cursor, `RBUFFER`) and inserts the space unless the rule says not to. Enter on a line that ends in a rule expands it and stops with the cursor in place: the command is shown before it runs; Enter again runs it. Backspace right after an expansion undoes it (`zle undo` to the change before), bringing back what you typed on both sides of the cursor. "Right after" is the undo change number (`UNDO_CHANGE_NO`) recorded once the expansion (and its space) is in, not `$LASTWIDGET`: zsh-autosuggestions runs `autosuggest-suggest` from its async handler, which would make every expansion look old. A dim line below the prompt (`%F{8}`) shows `| top 20 → | head -n 20 (Backspace: undo)`: a `list-choices` widget (`goatty-expand-hint`) whose completer only adds the message (`builtin compadd -x`), because `zle -M` prints escape codes as `^[`. `shell.expansion_hint` (default on; the `expansion-hint` feature) turns it off; Backspace undoes either way. Never inside quotes (quote parity of the text left of the cursor), never right after a paste, never in the middle of a word. With no rules the keys stay unbound. `pwsh/expand.ps1` does the same with PSReadLine (`Replace`, `SetCursorPosition`; its undo keeps the whole line and cursor).
- **One table** (`goatty_shell::expansions::table`, like `aliases::table`): the user's groups, then each plugin's expansions in load order; every row has its key, switch (`enabled`), whether new shells use it (`active`) and a note. The user's enabled expansions come first (by id), then the plugins' in load order; the same words twice (`Compiled::key`, placeholders as `{}`): the first wins, and both rows say so. `shell.expansions` (default on) leaves the table empty; `goatty-status` shows `expansions ok <n> rules` or `off`. The settings window and `goattyd expansion list` show this table; `expansions.zsh`/`.ps1` are its active rows.
- **Older clients.** A client older than #380 refuses unknown fields in an expansion, so the host's snippet list sends each rule twice: `expansion` with only the fields those clients know, and `full` with everything (`HostExpansion::rule`).

**Basics.** Each built-in expansion must be shorter to type or easier to remember than what it becomes: `| top {n}` / `| bottom {n}` (head/tail), `| lines` (`wc -l`), `| without {text}` (`grep -v --`), `| biggest` (`sort -rh`), `| unique` (`sort -u`), `| freq` (`sort | uniq -c | sort -rn`), `| json` (`jq .`), `| save {file}` (`tee`), `2null` (`2>/dev/null`; `2>$null` in PowerShell). Shortcuts for the start of a command (`gc`, `dcu`) are the user's to add (the starter chips), so goatty never takes over a short name someone already uses.

## Permissions

- `snippets`: the plugin offers snippets or expansions. Nothing runs; text is only inserted at the prompt or rewritten as you type (shown before it runs, Backspace undoes). No reason needed; the install plan lists every line and every rewrite.
- `snippet-sources`: runs the listed programs with the listed arguments when a field opens, without asking again. Reason required, like `binaries`; the plan lists each program with its arguments.

## Measurements

2026-11-16, dev machine (CachyOS, zsh 5.9.2):

| What | Rules | Cost |
|------|-------|------|
| Space on a plain word (`git log … main`) | 0 / 50 / 300 | 40 / 41 / 42 µs |
| Space when the last word is a rule's key but nothing matches | 50 / 300 | 0.19 / 0.49 ms |
| Space that expands | 50 / 300 | 0.28 / 0.29 ms |
| Sourcing `expand.zsh` + `expansions.zsh` at startup | 0 / 12 (Basics) / 300 | 0.32 / 0.56 / 1.67 ms |

Measured by calling `_goatty_exp_apply` 20 000 times in `zsh -f` with tables generated by `goatty-plugin render` (300 rules over 40 last words), and sourcing the files 200 times. A keypress costs less than a millisecond even with hundreds of rules; plain typing pays one function call.

2026-11-29, same machine but busy (load average ≈ 8, so absolute numbers are about twice the ones above), the #380 widget against the one before it, same two-rule table (`| top {n}` anywhere, `gc` at the start of a command with `{cursor}`), 20 000 calls each:

| What | Before | #380 |
|------|--------|------|
| Space on a plain word | 83 µs | 87 µs |
| Space when the last word is a rule's key but nothing matches (`echo gc`) | 0.28 ms | 0.31 ms |
| Space that expands anywhere (`ls \| top 20`) | 0.43 ms | 0.46 ms |
| Space that expands at the start of a command, with the cursor (`sudo gc`) | 0.49 ms (no cursor) | 0.55 ms |

The cursor split and the longer start-of-command expression add a few percent to an expansion; plain typing is unchanged.

## Later

- Import navi `.cheat` files and tldr pages as packs (`sh` sources for user-imported ones).
- Open the picker from the shell with the half-typed line as the query (a zle widget asking goatty over an OSC request), and an fzf fallback for sessions without the GUI.
- Snippet contexts (`in_project = ".git"`), multi-line and run-immediately snippets.
