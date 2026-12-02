# goatty

A batteries-included terminal for people new to Linux: a GPU-rendered terminal, a managed Zsh setup, and sessions that survive closing the window.

> **Status: early development.** See [`docs/goatty-project-plan.md`](docs/goatty-project-plan.md) for the vision and decisions, [`docs/architecture.md`](docs/architecture.md) for the code structure, [`docs/remote-architecture.md`](docs/remote-architecture.md) for connecting to goattyd on other machines, and [GitHub issues](https://github.com/goatty-dev/goatty/issues) for open work.

## Layout

```
crates/
  goatty-term/    terminal engine: rio-vt wrapper, frame snapshots, input encoding, PTY, reattach snapshots
  goatty-proto/   goatty ⇄ goattyd wire protocol (transport-independent)
  goatty-client/  connection to a goattyd: local socket, ssh, tailnet, any stdio command; reconnect
  goatty-config/  settings: client and host documents, themes, keys, the prompt model
  goatty-shell/   the managed zsh, tool installs, plugins on a host, diagnostics
  goatty-plugin/  plugin format, permissions, signed registry index
  goatty-net/     the tailnet: device keys, pairing, gateway
  goatty-daemon/  goattyd library + binary: owns PTYs, sessions and workspaces
  goatty-app/     GPUI desktop client (bin: goatty)
docs/             vision, architecture, findings, remote design
scripts/          smoke.sh (visual test), perf.sh + bench.sh (throughput)
```

See [`docs/architecture.md`](docs/architecture.md) for how the crates and modules fit together and where new work goes.

## Run

```sh
cargo build --release --workspace

./target/release/goatty            # attach to newest detached session (auto-starts goattyd)
./target/release/goatty --new      # new session
./target/release/goatty --local    # no daemon, PTY owned by the window
./target/release/goatty --ssh host # goattyd on another machine (goatty offers to install it there)
./target/release/goatty --via 'docker exec -i box goattyd proxy'
./target/release/goatty --help

./target/release/goattyd icat photo.jpg   # show an image (in goatty's shell just `icat photo.jpg`)
./target/release/goattyd list      # sessions
./target/release/goattyd send 1 'htop\r'
./target/release/goattyd stop
```

To try reattaching: run something in goatty, close the window, start `goatty` again. Over `--ssh`, the client also reconnects by itself when the link drops (title shows `(reconnecting…)`).

## Install with one command

On Linux (x86_64, glibc 2.35+) or macOS 11+, without root:

```sh
curl -fsSL https://raw.githubusercontent.com/goatty-dev/goatty/main/scripts/get-goatty.sh | sh
```

On Windows 10/11, in PowerShell, without administrator rights:

```powershell
irm https://raw.githubusercontent.com/goatty-dev/goatty/main/scripts/get-goatty.ps1 | iex
```

Both download the latest release, check it against the release's `SHA256SUMS` and install it for your user: on Linux the release archive's `install.sh` (below), on a Mac `goatty.app` into `/Applications`, on Windows the MSI. Run them again to upgrade. Pick a release with `sh -s -- --version 0.4.0` (Linux) or `& ([scriptblock]::Create((irm <url>))) -Version 0.4.0` (Windows).

## Install a Linux release

[Releases](https://github.com/goatty-dev/goatty/releases) have packages for x86_64. Each release page lists the exact install commands:

- Arch Linux: `paru -S goatty-bin` (or `yay -S goatty-bin`) from the AUR, or `sudo pacman -U goatty-<version>-1-x86_64.pkg.tar.zst`
- Ubuntu 22.04+ / Debian 12+: `sudo apt install ./goatty_<version>-1_amd64.deb`
- Fedora: `sudo dnf install ./goatty-<version>-1.x86_64.rpm`

The packages install into `/usr`, with a launcher, an icon and shell completions. On any other distro, or without root, download and extract the release archive (`goatty-<version>-x86_64-linux.tar.gz`), then run `./install.sh` from its directory. It installs `goatty` and `goattyd` into `~/.local/bin`, the bundled remote daemons into `~/.local/lib/goatty/remote`, and a Goatty launcher and SVG icon in your XDG data directory. The launcher should appear in your desktop application menu. Add `~/.local/bin` to `PATH` to start Goatty from a terminal.

## Install on Windows (preview)

Releases also have Windows 10/11 x86_64 builds. `goatty-<version>-x86_64-windows.msi` installs goatty for your user only, without administrator rights: into `%LOCALAPPDATA%\Programs\goatty`, on your `PATH`, and in the Start Menu. Uninstall it from *Settings → Apps*. Or extract `goatty-<version>-x86_64-windows.zip` anywhere and run `goatty.exe`. The builds aren't code-signed yet, so SmartScreen may warn about the installer (*More info → Run anyway*).

## Install on macOS (preview)

Releases have one `goatty.app` for Apple silicon and Intel Macs (macOS 11 or newer): open `goatty-<version>-universal-macos.dmg` and drag goatty to Applications, or use the one-line installer above, which also puts `goatty` and `goattyd` into `~/.local/bin`. On macOS the shortcuts use Cmd (Cmd+C, Cmd+V, Cmd+T, Cmd+W, Cmd+, …), so Ctrl and Option keep reaching the terminal; Option types characters unless you turn on *Settings → Terminal → Use Option as Meta*. Building and testing it on your own Mac: [docs/macos.md](docs/macos.md).

Environment variables: `GOATTY_FONT`, `GOATTY_FONT_SIZE`, `GOATTY_SHELL`, `GOATTY_SOCKET`, `GOATTY_STATS=1` (prints per-second frame stats to stderr), `GOATTY_RENDER=shaped` (ligature-capable line shaping instead of the glyph cache).

Keys (Linux and Windows; macOS uses Cmd instead, see above): `Ctrl+C` copies when text is selected and sends an interrupt otherwise. `Ctrl+V` / `Ctrl+Shift+V` paste, `Ctrl+Shift+C` copies, `Shift+PgUp/PgDn` scroll back, `Ctrl` with `+`/`-` (with or without Shift, on US and German layouts) changes the font size, `Ctrl+0` resets it. `Ctrl+Shift+P` opens the command palette (fuzzy search over every command), `Ctrl+,` opens settings.

Tabs and panes: `Ctrl+Shift+T` new tab (right-click the `+` for a tab on another host, detached tabs or a new window), `Ctrl+Shift+N` new window, `Ctrl+Shift+R` reattaches what was detached last on this host (detach toasts have an Undo too), `Ctrl+Shift+W` closes the pane (and the tab with its last pane), `Ctrl+Tab` / `Ctrl+PgDn` and `Ctrl+Shift+Tab` / `Ctrl+PgUp` switch tabs, `Alt+1`…`Alt+8` go to a tab (`Alt+9` the last), `Ctrl+Shift+PgUp/PgDn` move it. `Ctrl+Shift+E` splits right, `Ctrl+Shift+O` down; `Alt+arrows` move between panes, `Alt+Shift+arrows` resize, `Ctrl+Shift+Z` zooms a pane. Tabs come in two styles (Settings → Workspace): modern browser-like tabs or a compact one-line bar, both with Nerd Font icons for the running program. Closing a window keeps its shells running; the next `goatty` reopens every window with its tabs on every host, this computer and your SSH and tailnet hosts alike.

## Development environment

With [nix](https://nixos.org) (flakes enabled), `nix develop` (or [direnv](https://direnv.net) with the checked-in `.envrc`) provides the Rust toolchain, [`just`](https://just.systems) and the system libraries GPUI needs. Run `just` to list the common tasks (`just build`, `just run`, `just test`, `just ci`). Without nix, install the libraries with `scripts/ci-deps.sh` and Rust with rustup. On a Mac you need Xcode and rustup instead ([docs/macos.md](docs/macos.md)).

## Test & benchmark

```sh
cargo test --workspace                                   # unit + daemon reconnect tests
cargo run --release -p goatty-term --example vtbench     # headless VT throughput
cargo run --release -p goatty-daemon --example netbench  # client⇄daemon echo latency + flood (args: proxy | slow 2m | ssh HOST)
GOATTY_SHELL=$PWD/scripts/smoke.sh ./target/release/goatty --local
FLOOD=/path/to/big.txt scripts/bench.sh goatty ./target/release/goatty --local
```

**Note:** gpui comes from Zed's git repo, pinned to a revision in the root `Cargo.toml`. To upgrade, change the `rev` and run `cargo update -p gpui`.
