# goatty over LAN and Tailscale (#15)

**Status:** implemented (protocol v12, `goatty-net`). Local-network (LAN) autodiscovery via mDNS (`_goatty._tcp.local.`), end-to-end ChaCha20-Poly1305 encryption, and short pairing codes work without SSH or Tailscale; Tailscale Serve extends the same pairing model across the internet.

Another computer on your local network (LAN) or your Tailscale network that runs `goattyd` is discovered automatically in goatty (desktop and mobile) and can be paired with a code and opened like any host, with zero SSH config. When using Tailscale, goatty uses **the Tailscale the user installed and logged in to** — it never installs, logs in, updates or runs a node of its own, and it never runs sudo. SSH stays the way in for servers without LAN or Tailscale pairing.

## Using it

### Local network (LAN) — no SSH, no Tailscale, works with the phone app

On the computer you want to open:
- Open **Settings → Network**, turn on **Discoverable on local network (LAN)**, and click **Show pairing code**, or
- Run `goattyd net pair --lan` from a terminal (once LAN sharing is enabled, plain `goattyd net pair` also reuses it).

It's off by default: it opens a port and announces the computer to everyone in the network, which isn't for every network. So that people know about it, the last step of the welcome view asks ("Allow local network", off, with **Pair a phone** below it).

`goattyd` binds an encrypted TCP gateway (default port `7422`), advertises `_goatty._tcp.local.` over standard mDNS / DNS-SD (native to Linux, macOS, Windows, Android `NsdManager`, and iOS `NWBrowser` / Bonjour), and opens a 5-minute pairing window showing:
- a single-use **short pairing code** (`XXXX-XXXX`, 8 unambiguous Crockford Base32 characters, easy to type on a phone or laptop), and
- a full single-use **`goatty-pair:…`** code (v2 carries LAN IP + port alongside Tailscale info if running).

On your laptop, desktop, or phone:
- Open the host switcher (`Ctrl+Shift+H` / `Cmd+Shift+H`) or **Settings → Network** — the machine appears automatically under **Discovered** / **Your computers** (`LAN · ready to pair`).
- Click **Pair**, enter the short code `XXXX-XXXX` (or leave it blank to confirm a 6-digit code on both screens), and connect.
- From the CLI: `goatty net list` (alias `discover`), `goatty net pair <code|host>`, `goatty net pair <host> --code XXXX-XXXX`, and `goatty --net HOST` (alias `--tailnet`).

### Headless server or VPS (fastest — one-time pairing code)

On the headless server (no GUI required):

```sh
goattyd net pair
```

`goattyd net pair` starts `goattyd` if needed, adds the `tailscale serve` TCP route if it isn't enabled yet (or, when Tailscale wants root for that, prints the exact `sudo tailscale serve …` command to run once), opens a 5-minute pairing window, and prints a single-use `goatty-pair:…` pairing code (carrying the host's MagicDNS/IP, exact port, pinned public key, and a 128-bit single-use secret). The code sits alone on its line, and in a terminal it's also sent to your clipboard with OSC 52 (it works over SSH; goatty's "When a program copies" setting applies). While it waits, `c` + Enter copies it again.

On your laptop/desktop:
- Paste the `goatty-pair:…` code into **Settings → Network → Add a computer**, or **Ctrl+Shift+P → Tailnet: Pair with a host or code…**, or
- Run `goatty net pair` from a terminal and paste the code when it asks (or pass it: `goatty net pair <code…>`). A pasted line that holds more than the code, like the whole command, works too.

Non-interactive / scripted form: `goatty net pair "$(ssh vps goattyd net pair --token-only)"`.

### A phone

On the computer to open, click **Settings → Network → Pair a phone** (or run **Network: Pair a phone…** from the command palette) and scan the QR code with goatty's app: tap **Scan a code** there. That's all: the app pairs as soon as it read the code. If neither way in was on yet, the button turns on the local network, and Tailscale too when it's running and lets goatty, so the phone gets in with or without Tailscale. If only Tailscale is on, that choice is kept, and the panel offers the local network in one click, next to the code, for a phone without Tailscale. Nothing new goes over the wire: the QR code is the pairing window's one-time `goatty-pair:…` code (`goatty-app/src/ui/qr.rs`), so it also works for a remote host whose settings are open.

In a terminal, `goattyd net pair --qr` also draws the pairing code as a QR code. It is always black on white, whatever the terminal's theme, and keeps its colors when piped (`ssh vps goattyd net pair --qr`). `--token-only` prints only the code and can't be combined with it.

A computer without Tailscale: `goattyd ssh-code` (`--qr`) prints a `goatty-ssh:…` code to reach it over SSH, see [`remote-architecture.md`](remote-architecture.md) §5.

### Host currently reachable over SSH (one click)

If the headless server is reachable over SSH right now (for example on your local LAN before you leave home, or while SSH is open):

- From an active SSH tab in goatty: **Ctrl+Shift+P → Tailnet: Pair this SSH host over Tailscale**, right-click the host's tab group → **Pair over Tailscale**, or open **Settings → Network** → **Open HOST without SSH** → **Pair**.
- From anywhere: **Settings → Network → Add a computer → Reach it with SSH instead?**, **Ctrl+Shift+P → Tailnet: Pair an SSH host over Tailscale…**, or `goatty net pair --ssh HOST`.

goatty enables Tailscale Serve on the remote host over the already-authenticated SSH link, authorizes this computer's device key there, pins the host locally, and verifies Tailscale reachability. From then on it connects directly over Tailscale without SSH (`Ctrl+Shift+H` or `goatty --tailnet HOST`). The SSH host and the paired one are one computer in goatty's lists, and SSH stays as the fallback ([`remote-architecture.md`](remote-architecture.md) §5a, "One computer, several routes").

### Two computers with screens (6-digit code)

On the host: Settings → Network → **Show pairing code** (it turns sharing on; or `goattyd net pair`). On the other computer: pick it in **Ctrl+Shift+H** or **Settings → Network** (or enter its Tailscale name/IP with optional `:port`), compare the 6-digit code, and confirm on both. If the digits differ, cancel on either side: when the other device cancels (or its app dies), the host stops asking within a second and says so.

What a paired device may do afterwards, pairing in both directions, codes for several hosts and the host's icon: [`pairing.md`](pairing.md).

Settings → Network is written for someone who just wants two computers connected. An intro card explains pairing in two steps (on the computer to open: **Show pairing code**; on the one you're using: **Add a computer** and paste it) and becomes a Tailscale setup checklist while Tailscale isn't usable. **Your computers** is one list: pairing is one-way, so each computer says which way it works ("You can open it from here", "It can open this computer", "Paired both ways"), merging the hosts this computer paired with, the devices paired with it (by key) and the computers discovery found; one **Unpair** removes both directions on this computer. The sharing switch, the port and discovery are folded under **Advanced**. When the window shows a remote SSH host, **Open HOST without SSH** pairs it in one click.
- Host CLI: `goattyd net status|enable [--port N]|disable|pair [--port N] [--no-wait] [--token-only|--qr]|authorize KEY [NAME]|devices|access DEVICE --share on\|off|icon [NAME]|revoke KEY|leave`.
- Client CLI: `goatty net list|pair <code|host[:port]|--ssh HOST>|forget HOST`, and `goatty --tailnet HOST`.

## How it works

```text
 client                                              host
 GUI ── Endpoint::Tailnet ──► tailscaled ═WireGuard═► tailscaled ── serve --tcp ──► goattyd gateway socket
        TCP to the peer's tailnet IP                  (the user's own)               (0600, next to goattyd.sock)
        (or `tailscale nc` in userspace mode)                                         handshake, then the protocol
```

- **Only Tailscale's public CLI** (`goatty_net::tailscale`): `status --json`, `serve`, `serve status --json`, `nc`. Not the LocalAPI, since goatty doesn't pin a Tailscale version.
- **Inbound.** `tailscale serve --bg --tcp=<port> unix:<runtime dir>/goatty/goattyd.gateway.sock`. tailscaled runs as root, so it can open the user's 0600 socket in its 0700 directory. goattyd listens there only while the host is available (`goatty_net::host`).
- **Inbound on Windows.** Serve can't forward into a Unix socket or a named pipe on Windows, so the gateway listens on a loopback port instead and the route is `tailscale serve --bg --tcp=<port> tcp://127.0.0.1:<local port>` (`tailscale::Target::Loopback`). The local port is saved in `state.json` and bound again on start, so the route stays valid across restarts. If something else took it, the gateway moves to a new port and repoints its route (a route to the old port still counts as goatty's). A second goattyd with the same device key that finds the port answering with its own key refuses to listen. Each authenticated connection is bridged into a named pipe pair and served by `client::handle` like any other (`goatty-daemon/src/net.rs`). This is the one network socket goattyd binds, and only on Windows: any local process can connect to it, but none gets past the gateway handshake without a paired device key, so the security gates below are unchanged. A local process could at most read the probe answer (host name, goatty version).
- **Outbound.** With a TUN device (`status --json` has `TUN: true`) the client opens a `TcpStream` to the peer's tailnet IPv4. In userspace-networking mode it runs `tailscale nc <addr> <port>` (`goatty_net::link`).
- **Wire.** The main protocol is unchanged. Every gateway connection starts with the gateway handshake (`goatty_net::gateway`, newline-delimited JSON), then carries the normal protocol and is served by `client::handle` like any other connection. The GUI asks a goattyd about its availability with `Net` (protocol v12, JSON in `goatty_net::api`, like `Shell` in v9), so new operations need no bump. Over an SSH or tailnet link, the settings window manages the *remote* host's availability.
- **Updates** (protocol v19). A host whose goattyd is older than this goatty but still in its protocol range is updated on connect, as over SSH ([`remote-architecture.md`](remote-architecture.md) §5a), without SSH: the client asks for the host's build (`Platform`), uploads this goatty's bundled goattyd for it in 1 MiB parts (`InstallDaemon`), and the daemon pipes it into the same install script an SSH install runs (size and `--version` checks, `~/.local/share/goatty/bin`, old builds cleaned up; `goatty-daemon/src/install.rs`). The client then sends `Restart` with the new path, so the sessions carry over, and the tab says "Updated goattyd on …". A paired device can already run any program there, so this adds no access. Daemons before v19 can't take an upload and stay as they are until updated once over SSH or on the host itself; Windows hosts are skipped, as goattyd doesn't restart in place there.
- **LAN gateway & encryption (`goatty_net::lan`, `goatty_net::crypto`).** Opt-in on the host (`lan` in `state.json`, toggled in Settings → Network or via `goattyd net enable --lan` / `goattyd net pair --lan`). Binds only active private RFC 1918 / link-local LAN IPv4 interfaces (never `0.0.0.0` or public IPs, skipping Docker/bridge/VPN virtual interfaces, with default-route IP ranked first; falls back to an available port if the default `7422` is busy) and advertises `_goatty._tcp.local.` over standard mDNS (`224.0.0.251:5353` with `SO_REUSEADDR`/`SO_REUSEPORT` so it coexists with Avahi/Bonjour/systemd-resolved). Every LAN TCP connection **must** pass Ed25519 device-key authentication AND negotiate ephemeral X25519 + HKDF-SHA256 + ChaCha20-Poly1305 end-to-end encryption (`goatty_net::crypto::SessionCipher`, with both ephemeral public keys signed into the Ed25519 auth transcripts for forward secrecy and MITM resistance). Short pairing codes use balanced CPace-Ristretto255 PAKE with mutual key confirmation so an impostor on the LAN cannot trick a client into pinning it or mount an offline dictionary attack. New builds also negotiate E2E encryption automatically over Tailscale (stickily remembered in `KnownHost::encrypted` to prevent downgrade) while staying backward-compatible with older daemons over WireGuard.
- **Clients without the `tailscale` command** (goatty's mobile apps). There the system's VPN app is Tailscale, the device key lives encrypted in a vault, and the app must open the socket itself to bind it to the VPN's network (or dial a LAN host directly). `TailnetTarget::embedded(identity, host, dialer)` takes the key (`Identity::from_secret`), the pinned `KnownHost` and a `TailnetDialer` instead of `Paths` and `Tailscale`; behind `Endpoint::Tailnet` everything else (handshake, E2E encryption, LAN fallback on dual hosts, reconnects, errors, updates) is the same code. `goatty_client::tailnet::embedded` pairs (`pair_with_token`, `pair_with_short_code`, or `Pairing` with six digits) and probes through the same dialer and returns the `KnownHost` for the app to store. It runs no program and touches no file. The dialer gets ordered candidates (`DialTarget::candidates_for_host` / `candidates_for_token`) and picks. `goatty_client::tailnet` also exposes `discover_lan`, `pair_with_short_code_direct`, `Pairing::start_direct`, and `connect_direct` for direct LAN use without a `tailscale` CLI subprocess, compiling cleanly for `aarch64-linux-android` and iOS (note: mobile apps should prefer native Bonjour `NWBrowser` on iOS or acquire a Wi-Fi `MulticastLock` / use `NsdManager` on Android for `_goatty._tcp.local.` discovery).
- **IPv6 & LAN in version 1 pairing codes.** Mobile carriers use 100.64.0.0/10 themselves, so a phone may only reach the host's `fd7a:115c:a1e0::/48` address. Version 1 decoders (every goatty before 0.4.6) refuse extra bytes and other versions, but drop control characters from the text fields. So optional LAN IPv4+port (`\u{1e}` + 12 nibbles) and tailnet IPv6 (`\u{7f}` + 16 × 5 bits) follow the host name as control characters: released v1 clients read dual Tailscale + LAN codes as before, and version 2 is emitted only for LAN-only hosts.
- **Discovery** (`goatty_net::discovery`, `goatty_net::lan`, `goatty_client::tailnet::discover_all`) runs when the switcher, the palette or the Network page opens: LAN mDNS (`_goatty._tcp.local.`, verified with a fast gateway probe) and Tailscale peer probes (`tailscale status --json`, up to 16 online peers at once across Linux, macOS, Windows, and BSDs) run in parallel and merge by Ed25519 public key so a dual-homed host appears once. Nothing polls in the background. From a tagged node (which belongs to the tailnet, not a person) every peer counts. `tailnet.discover_lan` controls LAN discovery (default on), `tailnet.discover` controls Tailscale discovery (default on), and `tailnet.all_devices` includes other people's and tagged Tailscale devices.

### Rules for the user's Serve config

It is per node and shared with whatever else the user publishes.

- goatty adds **one route on one port** and removes **only that route** (`serve --tcp=<port> off`). It never runs `serve reset`.
- A route is goatty's if it forwards to goatty's gateway (its socket, or on Windows its loopback port). A port serving anything else is left alone. The settings page says so, and the port can be changed there. Discovery probes the default port (7422), while pairing by one-time code (`goatty-pair:…`), direct address (`host:port`), or SSH (`--ssh`) carries the host's actual port automatically.
- Changing the port adds the new route first, then removes the old one. If the new port is taken, nothing changes.
- On start, goattyd serves again if the host was available (the route still points at the same socket path). Otherwise it removes a leftover route of its own. A route that disappeared from outside (`serve reset`) shows as a problem on the page.
- **Permission.** Serving a *Unix socket* needs root on Tailscale 1.106+ ("must be root to serve a path or Unix socket"; the operator doesn't count). Older versions also accepted the operator if tailscaled's own `sudo -l tailscale` check passed for them, but goatty doesn't offer that: it always shows the exact `sudo tailscale serve …` line to run once, which works on every version, and waits. It doesn't read Tailscale's refusal for the operator either: a tailscaled that wasn't restarted after a package upgrade still answers like its old version (the CLI warns `client version != tailscaled server version`). goattyds before 0.4.6 still offer `tailscale set --operator`, so clients drop it (`Permission::current`). The route stays in tailscaled's Serve config, and goatty recognizes it as its own from then on. While goatty's Unix route exists, any Serve change on that node needs the same permission, because Tailscale checks the whole config. On Windows there is no sudo: Serve belongs to the Windows user signed in to Tailscale (or an Administrator), so goatty says that instead, plus the `tailscale serve …` line to run in an Administrator terminal.
- Turning availability off removes the route and closes the gateway socket. `goattyd net leave` also forgets every paired device.

## Security

Two independent gates:

1. **Tailnet reachability**: the user's own ACLs decide who can reach the port at all.
2. **A goatty device key**: each install has an ed25519 key (`$XDG_DATA_HOME/goatty/tailnet/device.key`, 0600, never in `settings.json`, which can be exported). A key file that belongs to another user or that others can read is refused, and without `$HOME` the tailnet is off (never a shared temporary directory). The gateway accepts only a client that signs a fresh challenge with a paired key. The client accepts only a host that signs with the key it pinned at pairing. Every signature covers both keys and both nonces, so nothing can be replayed.

**Pairing** is possible only while the host's user has the window open. Otherwise the gateway answers probes and paired devices only. The code comes from both keys, the host's pairing nonce and the client's nonce. The host **commits** to its pairing nonce in the greeting (a SHA-256 over its key and the nonce) and reveals it only after the client sent its own, and the client checks the reveal against the commitment. Neither side can pick its nonce after seeing the other's, so a device in the middle, which must swap in its own keys, gets matching codes on both screens only by luck (one in a million per attempt). Without the commitment it could search about a million nonces until the codes matched. The host adds the device only after its user confirmed. The client pins the host only after its own user confirmed and the host said yes. `Leave` voids approvals that haven't been saved yet. Every change to `devices.json` happens under one lock.

**Cancelling.** A device cancels a pairing with six digits by closing its connection. Until the host's answer it says nothing, so there is no message for it and older clients cancel the same way. While a request waits, the host looks at the connection four times a second (`ClientStream::hung_up`: a peek that never blocks, takes nothing off the stream and ignores its timeouts) and again on a decision. When the client is gone, or sends something out of turn, the request leaves `PairingWindow::pending` for `withdrawn`, which the settings page and `goattyd net pair` show as cancelled. A human wait has no limit but the window, and a living client is never dropped for being slow.

- A confirmation only counts if the client is still there after it, just before `devices.json` is written, and just before `Paired` is sent. If it left in between, or `Paired` can't be sent, the file goes back to what it was, under the lock that authentication also takes. The user who confirmed is told that the device cancelled.
- What remains: the host can't know whether the client read `Paired`. If the connection breaks after it went out, the host lists a device that doesn't know it's paired. Only the holder of the key the user just confirmed could use that entry. Pairing again replaces it and Unpair removes it.
- A connection that dies without a word (no power, no network) isn't noticed until the operating system or tailscaled gives up on it, or the window closes.
- A device in the middle can keep its own connection to the host open after the real one cancelled. The host can't tell that from a slow user, so the digits remain the protection there: they differ.

Limits: 3 waiting requests and 10 attempts per window. A withdrawn request frees its waiting slot at once, but its attempt still counts: each one is a chance at matching digits, so cancelling must not buy more. After 20 failed authentications in a minute, further failures are refused for the rest of that minute (with a delay), but a paired device's valid signature always gets in, so nobody can lock paired devices out. Revoking deletes the key and closes the device's open connections at once; `leave` does so for every device. Its sessions stay on the host. A device that revokes itself over its own connection therefore gets no answer, only the end of the connection.

**Encryption:** Connections between builds that support `eph` negotiate ephemeral X25519 + HKDF-SHA256 + framed ChaCha20-Poly1305 end-to-end encryption (mandatory on LAN TCP, automatic and stickily enforced on Tailscale once seen). Legacy Tailscale-only daemons that do not send `eph` remain supported over WireGuard. `serve --proxy-protocol` (which would have let the gateway `whois` the peer) is refused by Tailscale for Unix socket targets.

## Files

| Where | What |
|---|---|
| `$XDG_DATA_HOME/goatty/tailnet/device.key` | this install's key (0600) |
| `…/tailnet/devices.json` | devices paired with this host |
| `…/tailnet/look.json` | this host's icon and color, for every goatty ([`pairing.md`](pairing.md)) |
| `…/tailnet/hosts.json` | hosts this computer paired with (MagicDNS name, address, port, key) |
| `…/tailnet/state.json` | whether this host is available, and its port (state mirroring the Serve route, not a setting) |
| `$XDG_RUNTIME_DIR/goatty/goattyd.gateway.sock` | the gateway socket (only while available; on Windows a loopback port, `local_port` in `state.json`) |
| `settings.json` `tailnet.discover`, `tailnet.all_devices` | discovery in the switcher (client settings) |

## Findings from building it (phase 0, from Tailscale's source, v1.104.7)

- `serve --tcp` forwards to `unix:` targets since **1.102** (`ipn/ipnlocal/serve.go`: `dialServeUnixSocket`). Older versions show as "too old" (`tailscale::MIN_VERSION`).
- `--tcp` needs no HTTPS certificates or MagicDNS. Only `--https` asks to enable certificates.
- `--proxy-protocol` is refused with Unix targets, so the "same Tailscale user" check by `whois` isn't possible. The device key is the gate.
- Serving a Unix socket needs root (`authorizeServeConfigForGOOSAndUserContext` → `Actor.IsLocalAdmin`, which on Unix is root only; older releases also accepted the operator with sudo rights for `tailscale`). Reading the Serve config and `tailscale nc` need neither.
- tailscaled refuses to forward to its own socket (it would hand out a root LocalAPI). goatty's gateway socket is unrelated.

## Tests

- `goatty-net`: unit tests (status and Serve config parsing, routes, codes, signatures, key files others could read, the handshake: pairing, rejection, a window that runs out, revocation, a host with another key, a reveal that doesn't match its commitment, a decision kept for its own connection, a client that hangs up while it waits, with the confirmation, or while it's saved, `Leave` voiding an approval in flight, rate limits that don't lock out paired devices) and `tests/host.rs` against a fake `tailscale` (`tests/fake-tailscale.sh`: routes come and go without touching others, port changes, missing permission, logged out, pairing and authentication through the gateway and through the fake `tailscale nc`).
- `goatty-daemon/tests/tailnet.rs`: a sandboxed goattyd with the fake on `PATH` enables, opens pairing over `Net`, a second "computer" with its own key discovers it, pairs over `tailscale nc`, runs a command in a real session over `Endpoint::Tailnet`, gets refused after a revoke, and availability survives `goattyd restart`.
- `goatty_client::tailnet::embedded` (unit tests, all platforms): connect, both pairings, cancelling, refusals and probing through a test dialer against a real `Gateway` on loopback. `goatty-daemon/tests/embedded_tailnet.rs`: the same as a phone against a real goattyd, with a session, a dropped link, and an update and restart over the link, and a phone that cancels while the host (over `Net`, and `goattyd net pair` in a terminal) asks about it.
- Windows: `goatty-net` unit tests cover the loopback gateway (listens and answers probes, keeps its port across restarts, moves when the port is taken, refuses to run twice). The fake `tailscale` is a shell script, so `tests/host.rs` and the daemon test run on Unix only.
- Nothing touches the user's Tailscale or daemon. The fake `nc` needs python3 (the test skips without it).
- `cargo run -p goatty-net --example tailscale_status` prints what goatty sees of the real Tailscale (read-only: `status` and `serve status`).

## Performance

Not measured yet: it needs two machines on a tailnet. Measure with

```sh
cargo run --release -p goatty-daemon --example netbench -- tailnet HOST.TAILNET.ts.net   # a paired host
cargo run --release -p goatty-daemon --example netbench -- ssh HOST                      # the same path over SSH
```

and record direct and relayed paths, in TUN and userspace mode, here. Budget from #15:

| Path | Target |
|---|---|
| Echo, direct path | ≤ SSH over the same path + 1 ms |
| Flood, direct path | ≥ SSH over the same path (256 KiB window) |
| Connect to first byte | Below SSH's handshake time |
| Idle | 1 ping per 5 s; no extra process in TUN mode |

## Not done

- No QUIC and no tokio (decided in #15): per-pane streams without head-of-line blocking are the only thing lost, and skip-and-resync bounds that. Several TCP connections per host would be the follow-up if `netbench` over `tc netem` shows a need.
- "Also reach it over your tailnet" from the connect screen of an SSH host: the Network page already manages the active tab's host over its link, so enabling it there works for an SSH host that has Tailscale. There is no separate button on the connect screen.
- No one-command install for a fresh machine: the other computer must already run goatty.
