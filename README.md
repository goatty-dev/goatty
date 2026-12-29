<a href="https://goatty.leon-goett.workers.dev/">
  <img src=".github/assets/banner.png" alt="goatty: a terminal that's ready when you open it" width="100%">
</a>

<p align="center">
  <a href="https://github.com/goatty-dev/goatty/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/goatty-dev/goatty?style=for-the-badge&labelColor=16161b&color=ff5a00&label=release"></a>
  <a href="https://github.com/goatty-dev/goatty/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/goatty-dev/goatty/ci.yml?branch=main&style=for-the-badge&labelColor=16161b&color=ff5a00&label=ci&logo=githubactions&logoColor=white"></a>
  <a href="https://aur.archlinux.org/packages/goatty-bin"><img alt="AUR" src="https://img.shields.io/aur/version/goatty-bin?style=for-the-badge&labelColor=16161b&color=ff5a00&label=aur&logo=archlinux&logoColor=white"></a>
  <a href="https://github.com/goatty-dev/goatty/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/goatty-dev/goatty/total?style=for-the-badge&labelColor=16161b&color=ff5a00&logo=github&logoColor=white"></a>
  <br>
  <img alt="Linux, macOS, Windows" src="https://img.shields.io/badge/linux%20%C2%B7%20macos%20%C2%B7%20windows-ff5a00?style=for-the-badge&labelColor=16161b&label=runs%20on">
  <a href="https://www.rust-lang.org"><img alt="Written in Rust" src="https://img.shields.io/badge/rust-ff5a00?style=for-the-badge&labelColor=16161b&label=built%20with&logo=rust&logoColor=white"></a>
  <a href="#license"><img alt="License: MIT OR Apache-2.0" src="https://img.shields.io/badge/MIT%20%2F%20Apache--2.0-ff5a00?style=for-the-badge&labelColor=16161b&label=license"></a>
  <a href="https://goatty.leon-goett.workers.dev/"><img alt="Website" src="https://img.shields.io/badge/goatty.leon--goett.workers.dev-ff5a00?style=for-the-badge&labelColor=16161b&label=website&logo=data:image/svg%2bxml;base64,PHN2ZyB3aWR0aD0iMjU2IiBoZWlnaHQ9IjI1NiIgdmlld0JveD0iMCAwIDI1NiAyNTYiIGZpbGw9Im5vbmUiIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyI+PHBhdGggZD0iTTg4IDgzQzY2IDgwIDUzIDY1IDU4IDQ5QzYyIDM1IDc5IDMxIDg4IDQxQzkyIDQ1IDkxIDUxIDg3IDU1IiBzdHJva2U9IiNmZjVhMDAiIHN0cm9rZS13aWR0aD0iMTciIHN0cm9rZS1saW5lY2FwPSJyb3VuZCIgLz48cGF0aCBkPSJNMTY4IDgzQzE5MCA4MCAyMDMgNjUgMTk4IDQ5QzE5NCAzNSAxNzcgMzEgMTY4IDQxQzE2NCA0NSAxNjUgNTEgMTY5IDU1IiBzdHJva2U9IiNmZjVhMDAiIHN0cm9rZS13aWR0aD0iMTciIHN0cm9rZS1saW5lY2FwPSJyb3VuZCIgLz48cGF0aCBkPSJNNjEgMTA2QzQ5IDk3IDMyIDk1IDIwIDk5QzEzIDEwMSAxNyAxMTAgMjMgMTE3QzMzIDEzMCA0NiAxMzYgNjEgMTI5VjEwNloiIGZpbGw9IiNmZjVhMDAiIC8+PHBhdGggZD0iTTI5IDEwN0MzOCAxMDYgNDggMTEwIDU0IDExN0M0MyAxMTggMzUgMTE0IDI5IDEwN1oiIGZpbGw9IiM4ZjMyMDAiIC8+PHBhdGggZD0iTTE5NSAxMDZDMjA3IDk3IDIyNCA5NSAyMzYgOTlDMjQzIDEwMSAyMzkgMTEwIDIzMyAxMTdDMjIzIDEzMCAyMTAgMTM2IDE5NSAxMjlWMTA2WiIgZmlsbD0iI2ZmNWEwMCIgLz48cGF0aCBkPSJNMjI3IDEwN0MyMTggMTA2IDIwOCAxMTAgMjAyIDExN0MyMTMgMTE4IDIyMSAxMTQgMjI3IDEwN1oiIGZpbGw9IiM4ZjMyMDAiIC8+PHBhdGggZD0iTTExMyAyMDFIMTQzQzE0MiAyMTUgMTM3IDIyNCAxMjggMjMwQzExOSAyMjQgMTE0IDIxNSAxMTMgMjAxWiIgZmlsbD0iI2ZmNWEwMCIgLz48cGF0aCBkPSJNOTAgNzNIMTY2QzE4OS4xOTYgNzMgMjA4IDkxLjgwNCAyMDggMTE1VjE2N0MyMDggMTkwLjE5NiAxODkuMTk2IDIwOSAxNjYgMjA5SDkwQzY2LjgwNCAyMDkgNDggMTkwLjE5NiA0OCAxNjdWMTE1QzQ4IDkxLjgwNCA2Ni44MDQgNzMgOTAgNzNaIiBmaWxsPSIjMTYxNjFiIiBzdHJva2U9IiMyZjJmMzgiIHN0cm9rZS13aWR0aD0iNiIgLz48cGF0aCBkPSJNODMgMTA5TDEwNiAxMzBMODMgMTUxIiBzdHJva2U9IiNmMmYyZjAiIHN0cm9rZS13aWR0aD0iMTMiIHN0cm9rZS1saW5lY2FwPSJyb3VuZCIgc3Ryb2tlLWxpbmVqb2luPSJyb3VuZCIgLz48cGF0aCBkPSJNMTQ2IDEzM0gxNzQiIHN0cm9rZT0iI2YyZjJmMCIgc3Ryb2tlLXdpZHRoPSIxMyIgc3Ryb2tlLWxpbmVjYXA9InJvdW5kIiAvPjxwYXRoIGQ9Ik0xMTUgMTg4LjVIMTQzQzE0NS4xNjcgMTg4IDE0OS43IDE4NiAxNTAuNSAxODIiIHN0cm9rZT0iI2YyZjJmMCIgc3Ryb2tlLXdpZHRoPSI4IiBzdHJva2UtbGluZWNhcD0icm91bmQiIC8+PC9zdmc+Cg=="></a>
</p>

<p align="center">
  <a href="https://goatty.leon-goett.workers.dev/"><b>Website</b></a> ·
  <a href="#install"><b>Install</b></a> ·
  <a href="#features"><b>Features</b></a> ·
  <a href="#-goatty-on-your-phone"><b>Mobile app</b></a> ·
  <a href="#keyboard-shortcuts"><b>Shortcuts</b></a> ·
  <a href="#documentation"><b>Docs</b></a> ·
  <a href="https://github.com/goatty-dev/goatty-registry"><b>Plugins</b></a> ·
  <a href="https://github.com/goatty-dev/goatty/releases"><b>Releases</b></a>
</p>

---

**goatty** is a fast, GPU-rendered terminal for Linux, macOS and Windows that comes **ready to use**. Open it and you get a shell with autosuggestions, syntax highlighting, fuzzy history search, smart completion and a prompt that shows your git branch, with no dotfiles to write and no plugin manager to learn. Every setting is in a settings window, written in plain words.

Your shells don't belong to the window. They live in **`goattyd`**, a small daemon that runs in the background like a built-in tmux. Close the window or let the laptop sleep, and your programs keep running. Open goatty again and every window, tab and split comes back where you left it. The same daemon runs on your other computers and servers (Linux, macOS or Windows), so goatty connects to them **over your local network, Tailscale or SSH** and shows remote sessions as ordinary tabs that also survive a dropped connection. With the [mobile app](#-goatty-on-your-phone), scan one QR code and the same sessions are on your phone.

goatty is opinionated about the defaults and careful about your system: it never edits your dotfiles, changes your login shell, touches the global `PATH` or asks for root.

> [!NOTE]
> goatty is in **early development** and moves fast. Linux and Windows are fully supported, and the macOS build is a preview. Expect rough edges, and please [report them](https://github.com/goatty-dev/goatty/issues).

## At a glance

<table>
  <tr>
    <td width="33%" valign="top">
      <h3>⚡ Fast on the GPU</h3>
      <p>Rendered with <a href="https://github.com/zed-industries/zed/tree/main/crates/gpui">GPUI</a>, Zed's GPU UI framework, with its own glyph cache. True color, images (kitty, sixel, iTerm2) and a bundled Nerd Font.</p>
    </td>
    <td width="33%" valign="top">
      <h3>🧵 Sessions that survive</h3>
      <p><code>goattyd</code> keeps every shell running in the background. Close the window and reopen it: every window, tab and split comes back with its scrollback.</p>
    </td>
    <td width="33%" valign="top">
      <h3>🐚 A shell, set up</h3>
      <p>Autosuggestions, syntax highlighting, fzf history and completion, and a Starship prompt work from the first command. On Windows, PowerShell gets the same care.</p>
    </td>
  </tr>
  <tr>
    <td width="33%" valign="top">
      <h3>🌐 Every computer, and your phone</h3>
      <p>Open another machine like a local tab. Pair it with a short code on your network or over Tailscale, or use SSH. Your phone pairs by scanning a QR code.</p>
    </td>
    <td width="33%" valign="top">
      <h3>📋 Keys you already know</h3>
      <p><kbd>Ctrl</kbd>+<kbd>C</kbd> copies when text is selected and interrupts otherwise. <kbd>Ctrl</kbd>+<kbd>V</kbd> pastes. Every shortcut can be rebound.</p>
    </td>
    <td width="33%" valign="top">
      <h3>🧩 One-click plugins</h3>
      <p>eza, bat, zoxide, ripgrep, lazygit and more, set up from the settings window without root. Downloads and permissions are shown before anything installs.</p>
    </td>
  </tr>
</table>

## Install

**Linux and macOS** (no root needed):

```sh
curl -fsSL https://goatty.leon-goett.workers.dev/install.sh | sh
```

**Windows 10/11**, in PowerShell (no administrator rights needed):

```powershell
irm https://goatty.leon-goett.workers.dev/install.ps1 | iex
```

The installers download the latest [release](https://github.com/goatty-dev/goatty/releases), check it against the release's `SHA256SUMS` and install it for your user only. goatty then updates itself: it installs new releases in the background and you restart it when it suits you (on Windows it asks first, since the installer ends the sessions). `goatty update` does it right away, and **About** in the settings turns it off. Linux needs x86_64 or aarch64 (64-bit ARM) with glibc 2.35 or newer, macOS needs version 11 or newer. Then start **goatty** from your application menu, or run `goatty`.

goatty's shell runs on **zsh**, so install it first (`sudo apt install zsh`, `sudo dnf install zsh`, `sudo pacman -S zsh`, …; macOS has it). Without it goatty starts your login shell as is, without the plugins, suggestions, highlighting and prompt. On Windows goatty's shell is made for **PowerShell 7.6** or newer (`winget install --id Microsoft.PowerShell --source winget`); in WSL distributions it runs on zsh, so install zsh there too. The installers and the welcome window check this and tell you what to run.

<details>
<summary><b>Arch Linux</b></summary>

<br>

From the AUR:

```sh
paru -S goatty-bin     # or: yay -S goatty-bin
```

For release candidates too (the **Pre-releases** channel in **About**), install `goatty-prerelease-bin` instead; it replaces `goatty-bin`.

Or download the package from the [latest release](https://github.com/goatty-dev/goatty/releases/latest) and install it with `sudo pacman -U goatty-<version>-1-x86_64.pkg.tar.zst` (`-aarch64.pkg.tar.zst` on aarch64, which the AUR packages don't cover).

</details>

<details>
<summary><b>Omarchy</b></summary>

<br>

Install goatty from the AUR, with zsh, which Omarchy doesn't come with (or pick `goatty-bin` in the Omarchy menu under *Install › AUR*):

```sh
yay -S goatty-bin zsh
```

The AUR package is for x86_64. On other machines (Apple silicon, Snapdragon) use the one-line installer above.

**Theme:** choose **Omarchy** under **Appearance** in goatty's settings, or run `goatty theme set omarchy`. goatty then has the colors of your Omarchy theme and changes with it.

**Clipboard keys and window rules:** tell Omarchy that goatty is a terminal, so <kbd>Super</kbd>+<kbd>C</kbd> sends the terminal's copy shortcut and never interrupts a program. Add this to the end of `~/.config/hypr/hyprland.lua` (Omarchy 4):

```lua
o.window("dev\\.goatty\\.goatty", { tag = "+terminal" })
```

**<kbd>Super</kbd>+<kbd>Return</kbd>:** to open goatty with it, add this to `~/.config/hypr/bindings.lua`:

```lua
o.rebind("SUPER + RETURN", "Terminal", { launch = "goatty" })
```

Keep one of Omarchy's own terminals as the default (*Setup › Defaults › Terminal*): Omarchy opens its updates and terminal apps in the default terminal with options goatty doesn't have yet.

</details>

<details>
<summary><b>Ubuntu 22.04+ / Debian 12+</b></summary>

<br>

Download `goatty_<version>-1_amd64.deb` (`_arm64.deb` on aarch64) from the [latest release](https://github.com/goatty-dev/goatty/releases/latest), then:

```sh
sudo apt install ./goatty_<version>-1_amd64.deb
```

</details>

<details>
<summary><b>Fedora</b></summary>

<br>

Download `goatty-<version>-1.x86_64.rpm` (`.aarch64.rpm` on aarch64) from the [latest release](https://github.com/goatty-dev/goatty/releases/latest), then:

```sh
sudo dnf install ./goatty-<version>-1.x86_64.rpm
```

</details>

<details>
<summary><b>Any other Linux, without root</b></summary>

<br>

Download and extract `goatty-<version>-x86_64-linux.tar.gz` (`-aarch64-linux.tar.gz` on aarch64) from the [latest release](https://github.com/goatty-dev/goatty/releases/latest), then run `./install.sh` in its directory. It installs `goatty` and `goattyd` into `~/.local/bin`, the daemons goatty uploads to remote hosts into `~/.local/lib/goatty/remote`, and a launcher with an icon into your XDG data directory. Add `~/.local/bin` to your `PATH` to start goatty from a terminal.

The distribution packages above install into `/usr` instead, with a launcher, an icon and shell completions.

</details>

<details>
<summary><b>macOS (preview)</b></summary>

<br>

One `goatty.app` runs on Apple silicon and Intel Macs. Use the one-line installer above, which also links `goatty` and `goattyd` into `~/.local/bin`, or open `goatty-<version>-universal-macos.dmg` from the [latest release](https://github.com/goatty-dev/goatty/releases/latest) and drag goatty to Applications.

On a Mac the shortcuts use <kbd>Cmd</kbd> (<kbd>Cmd</kbd>+<kbd>C</kbd>, <kbd>Cmd</kbd>+<kbd>V</kbd>, <kbd>Cmd</kbd>+<kbd>T</kbd>, <kbd>Cmd</kbd>+<kbd>,</kbd> …), so <kbd>Ctrl</kbd> and <kbd>Option</kbd> keep reaching the terminal. <kbd>Option</kbd> types characters unless you turn on *Settings → Keyboard → Use Option as Meta*. Building it yourself: [docs/macos.md](docs/macos.md).

</details>

<details>
<summary><b>Windows</b></summary>

<br>

`goatty-<version>-x86_64-windows.msi` from the [latest release](https://github.com/goatty-dev/goatty/releases/latest) installs goatty for your user only, without administrator rights: into `%LOCALAPPDATA%\Programs\goatty`, onto your `PATH`, into the Start Menu and onto the desktop (`msiexec /i goatty-….msi DESKTOPSHORTCUT=0` skips the desktop shortcut), and offers to start goatty when it's done. Uninstall it in *Settings → Apps*. Or extract `goatty-<version>-x86_64-windows.zip` anywhere and run `goatty.exe`.

The builds aren't code-signed yet, so SmartScreen may warn about the installer (*More info → Run anyway*).

</details>

<details>
<summary><b>A specific version</b></summary>

<br>

```sh
curl -fsSL https://goatty.leon-goett.workers.dev/install.sh | sh -s -- --version 0.4.0
```

```powershell
& ([scriptblock]::Create((irm https://goatty.leon-goett.workers.dev/install.ps1))) -Version 0.4.0
```

</details>

<details>
<summary><b>Build from source</b></summary>

<br>

You need a Rust toolchain and the system libraries GPUI uses. With [nix](https://nixos.org) (flakes enabled), `nix develop` (or [direnv](https://direnv.net) with the checked-in `.envrc`) provides all of it, plus [`just`](https://just.systems). Without nix, install the libraries with `scripts/ci-deps.sh` (Debian/Ubuntu) and Rust with [rustup](https://rustup.rs). On a Mac you need Xcode and rustup ([docs/macos.md](docs/macos.md)).

```sh
git clone https://github.com/goatty-dev/goatty && cd goatty
cargo build --release --workspace
./target/release/goatty
```

</details>

## Features

### 🧵 `goattyd`: a multiplexer that's always there

goatty splits the terminal in two. The window you see only draws. The shells belong to `goattyd`, a small daemon that goatty starts the first time you open it and that keeps running in the background. It's what tmux or screen do, without a prefix key or a config file to learn.

<img src=".github/assets/goattyd.png" alt="One goatty window shows sessions from three goattyd daemons: this computer over a local socket, a server over SSH and a home server over Tailscale" width="100%">

- **Close the window, keep the work.** A long build, an SSH session or a coding agent keeps running after you close goatty. The next `goatty` restores every window with its tabs and splits, on every host.
- **Detach and reattach.** Detach a tab and pick it up later from any window (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>R</kbd> reattaches the last one). Detach toasts have an Undo button.
- **Workspaces.** A workspace is a named set of tabs that the daemon keeps, like a tmux session. Several windows can show the same workspace, and <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>W</kbd> switches between them.
- **Restarts and upgrades.** On Linux and macOS, sessions survive restarts and upgrades of `goattyd`. On Windows an upgrade ends them, so goatty asks first. After that or a reboot, goatty restores the layout and starts fresh shells.
- **Scriptable.** `goatty run -- npm run dev` opens a command in a new tab (`--split right` and `--float` work too), `goatty list` shows your sessions, `goatty send 1 'make\r'` types into one, and `goatty --attach ID` opens it.
- **Works where other terminals do.** `goatty -e htop` opens a window for one program that closes with it, and `--working-directory`, `--title`, `--app-id`, `--hold` and `-o KEY=VALUE` do what they do in kitty, Ghostty and Alacritty. Launchers and scripts can use goatty as their terminal on Linux, macOS and Windows ([how](docs/default-terminal.md)).

### 🐚 A shell that works on the first command

goatty runs zsh (PowerShell on Windows) with a configuration it generates and keeps up to date. None of it needs setting up, and each part can be switched off in *Settings → Shell*.

| | What you get |
|---|---|
| **Autosuggestions** | Grey ghost text from your history as you type. Press <kbd>→</kbd> to take it. |
| **Syntax highlighting** | Typos turn red and real commands turn green, before you press Enter. |
| **Fuzzy history** | <kbd>Ctrl</kbd>+<kbd>R</kbd> finds any command you've run from a fragment, with fzf. |
| **Completion in a list** | <kbd>Tab</kbd> opens a searchable list with previews (fzf-tab) instead of a wall of words. |
| **A prompt that informs** | [Starship](https://starship.rs) shows the folder, git branch and status, the language version and how long the last command took. |
| **Snippets** | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd>: search for what you want to do ("find big files", "extract"), fill in the blanks, read the command, then run it. |
| **Expansions** | Short phrases expand as you type: `\| top 20` becomes `\| head -n 20`. |
| **Shell integration** | goatty knows where each command starts and ends: jump between prompts (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>↑</kbd>/<kbd>↓</kbd>), open the last command's output (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>L</kbd>), and tab titles follow the folder. |

Your own `.zshrc` stays yours: goatty can load it alongside its setup, imports the variables and `PATH` your shell sets up, and has a place for your additions (`~/.config/goatty/zshrc`). If you like the shell, *Settings → Shell → Use goatty's shell in every terminal* makes VS Code's terminal, tmux and SSH logins use it too. It adds one guarded line to `.zshenv` after showing it to you, and removes it when you turn it off.

<details>
<summary><b>How the managed shell works</b></summary>

<br>

goatty generates its startup files into its own directory and starts `zsh` with `ZDOTDIR` pointing there. Those files source your own `.zshenv`, `.zprofile` and (if you want) `.zshrc` at the right moments, so your setup keeps working. Each change of settings builds a new *generation* that's validated before it's activated, so a broken setting can't lock you out of your shell, and generations can be rolled back. Details: [docs/managed-zsh.md](docs/managed-zsh.md) and [docs/profiles.md](docs/profiles.md).

</details>

### 📋 Copy and paste like everywhere else

| Key | What it does |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>C</kbd> | Copies when text is selected, otherwise interrupts the running program as usual |
| <kbd>Ctrl</kbd>+<kbd>V</kbd> | Pastes |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>C</kbd> / <kbd>V</kbd> | Always copy / paste, as in other Linux terminals |

Full-screen programs like vim and htop still get their keys. Copy-on-select and the Linux primary selection are one switch away in *Settings*, and goatty warns before a paste that would run commands right away or hides control characters. On macOS the same keys use <kbd>Cmd</kbd>.

### 🌐 Your other computers, from anywhere

goatty connects to a `goattyd` on another machine as easily as to the local one, whether that runs Linux, macOS or Windows. Remote tabs get everything local tabs have: sessions that survive, the managed shell, plugins and settings. Rendering stays on your GPU, so typing feels local.

**Pair once, then just open it.** Pairing needs no SSH keys and no port forwarding:

1. On the computer you want to open, go to *Settings → Network* and click **Show pairing code**. On a headless server, run `goattyd net pair` (add `--lan` if it doesn't use Tailscale).
2. On the computer you're using, click **Pair** next to it in the same page and type the short code (`XXXX-XXXX`), or click **Add a computer** and paste the long one. In a terminal, `goatty net pair` asks for the code.

After that it's in the host list (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>H</kbd>). A code works once and expires after five minutes.

- **Local network**: computers that share themselves are found on their own. No Tailscale or SSH needed, and the connection is end-to-end encrypted.
- **Tailscale**: the same pairing also works away from home, through the Tailscale you installed. goatty never installs it or logs in for you. If Tailscale wants root to share a computer, goatty shows you the one command to run. See [docs/tailnet.md](docs/tailnet.md).
- **SSH**: `goatty --ssh myserver`, or pick a host from `~/.ssh/config` with <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>H</kbd>. goatty uses your own `ssh`, so keys, the agent, `ProxyJump` and `known_hosts` all work. If the server has no `goattyd`, goatty offers to install one, without root. Password and passphrase prompts appear in the window. To switch such a host to Tailscale, run `goatty net pair --ssh myserver`; no code needed.
- **One computer, several ways in**: a machine you reach over SSH, the local network and Tailscale is listed once, and goatty falls back to another connection when one fails.
- **WSL** (Windows): every WSL distribution is a host in the new-tab menu and the palette (or `goatty --wsl Ubuntu`). goatty installs `goattyd` in the distribution after asking and keeps the distribution running while it has sessions, so they survive closing the window. PowerShell 7 (without goatty's config), Command Prompt and the older Windows PowerShell 5.1 are in the new-tab menu too.
- **Anything else**: `goatty --via 'docker exec -i box goattyd proxy'` reaches a daemon behind any command, such as a container.
- **Bad links**: compressed history, local echo prediction and automatic reconnects. The title shows *(reconnecting…)* while the link is down, and nothing is lost.
- **The same shell everywhere**: your prompt, aliases, snippets and plugins can follow you to every host, with per-host overrides where you need them.

### 📱 goatty on your phone

[**The mobile app**](mobile/README.md) is a native app for Android and iOS that opens the sessions and workspaces of any `goattyd`. Start something at your desk and carry on from the sofa or the train.

1. On your computer, open *Settings → Network → **Pair a phone***. On a headless server, run `goattyd net pair --qr` (with `--lan` if it doesn't use Tailscale).
2. In the app, tap **Scan a code**. That's it, the phone is paired.

On the same Wi-Fi this works without anything else. To connect **from anywhere**, have Tailscale on both devices. A computer you'd rather reach over SSH has a code too: `goatty ssh-code --qr`.

The app is young and not in the app stores yet:

- **Android 10 or newer**: get it with [Obtainium](https://github.com/ImranR98/Obtainium), which installs apps from their GitHub releases and keeps them up to date.
  1. In Obtainium, tap **Add App** and enter `https://github.com/goatty-dev/goatty`.
  2. Turn on **Include prereleases**: for now the app only comes with release candidates.
  3. Tap **Add**, then **Install**.

  Or download the `.apk` from the [releases](https://github.com/goatty-dev/goatty/releases) and open it on the phone. It then doesn't update by itself.
- **iPhone and iPad** (iOS 17 or newer): [install it with your own Apple ID](mobile/docs/ios-testing.md).

You can also [build it yourself](mobile/docs/development.md).

### ⚙️ A GUI for every setting

<kbd>Ctrl</kbd>+<kbd>,</kbd> opens the settings: fonts, themes (follow the system's light/dark mode or your [Omarchy](https://omarchy.org) theme, or import your own), cursor, padding, opacity and blur, shortcuts, tab style, the shell, the prompt, `PATH`, history, aliases and plugins. Every row says in plain words what it does. Settings are saved as plain JSON under `~/.config/goatty`, so you can still read, edit and back them up by hand, or export them as a profile.

<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd> opens the **command palette**, a fuzzy search over every command goatty has.

### 🧩 Plugins without the plugin manager

The **Plugins** page installs command-line tools from the signed [goatty registry](https://github.com/goatty-dev/goatty-registry) in one click and sets them up with sensible defaults: `eza` as `ls` with icons, `bat` with your theme, `zoxide` for jumping between folders, plus ripgrep, fd, lazygit, delta, btop, atuin, yazi and more. Before installing, goatty shows what it downloads and which permissions the plugin needs. Tools go into goatty's own directory and on the `PATH` of goatty's shell only. Nothing needs root. Plugins are declarative manifests, not code loaded into goatty. Writing one: [goatty-plugin-template](https://github.com/goatty-dev/goatty-plugin-template) and [docs/plugins.md](docs/plugins.md).

### 🤖 Made for coding agents

Claude Code, Codex, OpenCode and Antigravity report their state to goatty without any setup. Tabs show which agent runs in them and whether it's working, waiting for you or done, and goatty sends a desktop notification when an agent needs a decision. Combined with `goattyd`, you can start an agent, close the laptop and check on it later from another machine or your phone. See [docs/coding-agents.md](docs/coding-agents.md).

### 🪟 And the rest of what a terminal needs

- **Tabs and splits**: browser-like tabs or a compact one-line bar, a vertical tab sidebar, Nerd Font icons for the running program, splits you can resize and zoom, and floating panes above them (<kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>F</kbd>).
- **Images**: kitty graphics, sixel and iTerm2 images. `icat photo.jpg` shows one.
- **Search** in the scrollback (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd>), clickable links and `goatty://` deep links into the settings.
- **Font size** with <kbd>Ctrl</kbd>+<kbd>+</kbd>/<kbd>-</kbd>, on US and German layouts.

## Keyboard shortcuts

<details>
<summary><b>All default shortcuts</b> (Linux and Windows; macOS uses <kbd>Cmd</kbd>)</summary>

<br>

| Shortcut | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>C</kbd> | Copy the selection, or interrupt |
| <kbd>Ctrl</kbd>+<kbd>V</kbd>, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>V</kbd> | Paste |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>C</kbd> | Copy |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd> | Command palette |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Settings |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> | Snippets |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>H</kbd> | Connect to a host |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd> | Find in the scrollback |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>↑</kbd> / <kbd>↓</kbd> | Previous / next prompt |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>L</kbd> | View the last command's output |
| <kbd>Shift</kbd>+<kbd>PgUp</kbd> / <kbd>PgDn</kbd> | Scroll back |
| <kbd>Ctrl</kbd>+<kbd>+</kbd> / <kbd>-</kbd> / <kbd>0</kbd> | Font size bigger / smaller / reset |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> | New tab (right-click <kbd>+</kbd> for another host, detached tabs or a new window) |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd> | New window |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>W</kbd> | Close the pane (and the tab with its last pane) |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>R</kbd> | Reattach what was detached last |
| <kbd>Ctrl</kbd>+<kbd>Tab</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Tab</kbd> | Next / previous tab (also <kbd>Ctrl</kbd>+<kbd>PgDn</kbd> / <kbd>PgUp</kbd>) |
| <kbd>Alt</kbd>+<kbd>1</kbd> … <kbd>8</kbd>, <kbd>Alt</kbd>+<kbd>9</kbd> | Go to a tab, go to the last tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>PgUp</kbd> / <kbd>PgDn</kbd> | Move the tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> | Toggle the tab sidebar |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd> / <kbd>O</kbd> | Split right / down |
| <kbd>Alt</kbd>+<kbd>arrows</kbd> | Move between panes |
| <kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>arrows</kbd> | Resize the pane |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> | Zoom the pane |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>F</kbd> | Show or hide floating panes (with <kbd>Shift</kbd>: open another one) |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>W</kbd> | Switch workspace |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>PgDn</kbd> / <kbd>PgUp</kbd> | Next / previous workspace |

Change any of them in *Settings → Keyboard*.

</details>

## Command line

<details>
<summary><b><code>goatty</code> and <code>goattyd</code></b></summary>

<br>

`goatty` is the command for everyday use. `goattyd` runs the daemon and holds the settings that belong to a host.

```sh
# open
goatty                      # restore the last windows, or join the last workspace (starts goattyd if needed)
goatty --new                # a fresh tab
goatty --ssh host           # goattyd on another machine (goatty offers to install it there)
goatty --ssh host --plain   # a plain ssh session, nothing installed on the host
goatty --tailnet host       # a paired computer, over the local network or Tailscale
goatty --wsl Ubuntu         # Windows: goattyd in a WSL distribution
goatty --via 'docker exec -i box goattyd proxy'
goatty --local              # no daemon: the window owns the shell (debugging)
goatty --settings plugins   # also open the settings at a page
goatty -d ~/code            # a fresh tab in that directory (--working-directory)
goatty -e htop              # a window for one program: closes with it, exits with its status
goatty --hold -e make       # the same, but the window stays open afterwards
goatty -o font.size=16      # settings for this run only

# this computer's sessions and shell
goatty run -- npm run dev   # run a command in a new tab (--split right, --float)
goatty list                 # sessions (goatty workspaces: workspaces)
goatty send 1 'htop\r'      # type into session 1
goatty kill 1               # end session 1
goatty plugin search        # plugins; also: goatty alias, snippet, expansion, shell
goatty theme --help         # list, import, export and pick themes
goatty icat photo.jpg       # show an image (in goatty's shell: icat photo.jpg)
goatty update               # install the latest release now

# connect computers and phones
goatty net list             # paired computers and the ones found nearby
goatty net pair             # open another computer: asks for its pairing code
goattyd net pair            # let another device open this computer: prints the code (--lan, --qr)
goattyd net devices         # who can open this computer (goattyd net revoke KEY)
goatty ssh-code --qr        # a code for phones to reach this computer over SSH

# the daemon
goattyd service install     # keep goattyd available across restarts, e.g. on a server
goattyd restart             # restart the daemon
goattyd stop                # stop the daemon (ends its sessions)
```

`goatty --help` and `goattyd --help` list everything. `goatty list`, `send`, `plugin` and the like are passed on to this computer's `goattyd`, so on a host without the app you run the same commands as `goattyd list` and so on. `net`, `settings` and `sync` exist in both and differ: `goatty net` opens other computers, while `goattyd net` lets others open this one. Completions for bash, zsh, fish, elvish and PowerShell: `goatty completions SHELL`.

</details>

## Your system stays yours

- goatty writes only to its own directories (`~/.config/goatty`, `~/.local/share/goatty`, …).
- It never changes your login shell, `/etc/shells`, the global `PATH` or the contents of your dotfiles. The two opt-in exceptions, the `.zshenv` line for goatty's shell in every terminal and a session hook in a coding agent's config, are shown to you first and undone when you turn them off.
- Nothing runs as root, and nothing asks for `sudo` without telling you why.
- The daemon's socket is private to your user and never exposed on the network. Other devices get in through your own SSH, or through sharing over Tailscale or the local network, which is off until you turn it on and only lets in devices you paired. Local network connections are end-to-end encrypted.
- Programs can't read your clipboard through the terminal (OSC 52 reads are denied).

## Documentation

| Doc | About |
|---|---|
| [Vision and decisions](docs/goatty-project-plan.md) | Why goatty exists and the choices that shape it |
| [Architecture](docs/architecture.md) | How the crates fit together and where new work goes |
| [Managed zsh](docs/managed-zsh.md) | How the shell is generated and how your dotfiles fit in |
| [Settings and profiles](docs/profiles.md) | Client and host settings, themes, sharing settings between hosts |
| [Remote goattyd](docs/remote-architecture.md) | SSH, WSL and stdio transports, reconnects, auto-install |
| [Local network and Tailscale](docs/tailnet.md) | Pairing computers and phones, and how it's secured |
| [Workspaces](docs/workspaces.md) | Named tab sets that live on the daemon |
| [Plugins](docs/plugins.md) | Plugin format, permissions and the signed registry |
| [Snippets](docs/snippets.md) | Guided commands and expansions |
| [Coding agents](docs/coding-agents.md) | Agent status, notifications and hooks |
| [`goatty://` links](docs/links.md) | Deep links into settings and plugins |
| [Mobile app](mobile/docs/development.md) | Building and testing the Android and iOS app |
| [macOS](docs/macos.md) · [Releasing](docs/releasing.md) | Platform notes and the release process |

## Contributing

Issues and pull requests are welcome. The [issue list](https://github.com/goatty-dev/goatty/issues) is the backlog, and [`docs/architecture.md`](docs/architecture.md) explains where new code goes.

<details>
<summary><b>Development setup, tests and benchmarks</b></summary>

<br>

`nix develop` (or direnv) gives you the toolchain, `just` and the GPUI system libraries. Run `just` to list the common tasks (`just build`, `just run`, `just test`, `just ci`). The first test build compiles GPUI and takes a while.

```sh
cargo test --workspace                                    # unit and integration tests
just ci                                                   # what CI checks
cargo run --release -p goatty-term --example vtbench      # VT parsing throughput
cargo run --release -p goatty-daemon --example netbench   # client⇄daemon latency and flood (args: proxy | slow 2m | ssh HOST)
cargo run --release -p goatty-daemon --example snapbench  # snapshot and history size
FLOOD=/path/to/big.txt scripts/bench.sh goatty ./target/release/goatty --local   # GUI throughput
```

```
crates/
  goatty-term/    terminal engine: rio-vt wrapper, frame snapshots, input encoding, PTY, reattach snapshots
  goatty-proto/   goatty ⇄ goattyd wire protocol (transport-independent)
  goatty-client/  connection to a goattyd: local socket, ssh, paired hosts, WSL, any stdio command; reconnect
  goatty-config/  settings: client and host documents, themes, keys, the prompt model
  goatty-shell/   the managed zsh and PowerShell, tool installs, plugins on a host, diagnostics
  goatty-plugin/  plugin format, permissions, signed registry index
  goatty-net/     local network and Tailscale: device keys, pairing, gateway
  goatty-daemon/  goattyd library and binary: owns PTYs, sessions and workspaces
  goatty-app/     GPUI desktop client (bin: goatty)
```

Environment variables for debugging: `GOATTY_FONT`, `GOATTY_FONT_SIZE`, `GOATTY_SHELL`, `GOATTY_SOCKET`, `GOATTY_STATS=1` (frame stats on stderr) and `GOATTY_RENDER=shaped` (ligature-capable line shaping instead of the glyph cache).

</details>

## License

goatty is dual-licensed under the [MIT License](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at your option. The bundled JetBrains Mono Nerd Font and Inter fonts are under the SIL Open Font License ([JetBrains Mono](crates/goatty-app/assets/fonts/OFL.txt), [Inter](crates/goatty-app/assets/fonts/Inter-OFL.txt)).

<p align="center">
  <br>
  <a href="https://goatty.leon-goett.workers.dev/"><img src="docs/icon.svg" width="56" alt="goatty"></a>
  <br>
  <sub>Made with 🧡 and a lot of zsh. <a href="https://goatty.leon-goett.workers.dev/">goatty.leon-goett.workers.dev</a></sub>
</p>
