# After pairing: access, both directions, icons

How a second, third or tenth device joins the user's hosts without a walk to each of them, and what a paired device may do. The handshakes, codes and transports are in [tailnet.md](tailnet.md).

## What it's for

Pairing gives one device one host. With several of both, the user had to open the pairing window on every host (at its screen, or with `goattyd net pair` over SSH) and carry each code to the new device. Now:

1. **Pairing ends with a question.** Right after a pairing, while the host answers, goatty shows *Next steps*: the host's icon and color, whether it may open this computer too, whether this device may add more devices to it, and an update if the two run different versions. Everything is off until chosen, "Done" without a choice changes nothing, and the same dialog opens later from the host's row.
2. **A device that may share a host hands out its codes.** *Add a device* on the Network page (and in the apps) lists the hosts this device may share that answer right now, asks each for a pairing code, and shows them as one QR code and one text. The new device pairs with all of them in one go.
3. **A host has one look.** Its icon and color live on the host. Every goatty connected to it shows them, and hears about a change at once.

## Access

Each entry in a host's `devices.json` has `share` (default `false`, also for devices paired before it existed) and `shared_by` (the device whose code it used, if another device handed it out).

| | local socket, SSH | paired device | paired device with `share` |
|---|---|---|---|
| use the host's sessions | yes | yes | yes |
| see and open the pairing window, confirm a request, authorize a key | yes | no | yes |
| let a device share, or stop that | any device | itself: stop always, start only in the setup window | same |
| add itself to the host's own computers (both directions) | any | only itself | only itself |
| unpair a device, set the host's look | yes | yes | yes |

The host decides (`Host::request_from`), from the key that authenticated the connection, never from what the client says. The client only hides what it may not do (`NetStatus::access`).

**Setup window.** For ten minutes after pairing, the new device may turn on `share` for itself: that's the question in *Next steps*. Whoever held the pairing code was given it by the host's user moments ago. A device that used a code from *another device* doesn't get this window, so the right can't travel from device to device without the host's user. Afterwards it's changed on the host: Settings, Network, or `goattyd net access DEVICE --share on`.

**Both directions.** The new computer makes itself reachable (the local network, or Tailscale if that's how the host was reached), authorizes the host's pinned key in its own goattyd, and tells the host its address (`Introduce`). Both keys were already exchanged and checked by the pairing, so no second code is needed. The host takes only an entry with the key of the connection it came over, and never replaces a computer it knows under another key. It's started on the computer that opens itself up, because that's the one giving something away; the host can't ask for it. Phones and tablets aren't hosts, so the apps don't offer it.

### What this protects, and what it doesn't

- A paired device has a shell as the host's user. Someone who controls it can run `goattyd net` there, or add an SSH key. `share` keeps the apps and windows from handing out access by accident, or by someone borrowing an unlocked phone for a moment. It's **not a sandbox** against a device that was taken over: unpair that.
- Pairing codes stay what they were: 128 bits (or a short code with five tries), one use, five minutes. A QR code for several hosts holds one such code for each, and each is used up on its own.
- Codes are never in the status a device without `share` gets, nor are the six digits of waiting requests.
- `shared_by` is shown in the host's device list, so its user sees who let a device in.
- Both directions double what a stolen computer can open. That's why it's off by default and says so.
- The look is cosmetic and changes no rights. Names of icons are checked against the list a goatty has; an unknown one shows as the default.

## The look

`HostLook { icon, color, updated_ms }` in `tailnet/look.json` on the host, the newest change wins as a whole. It's set with `Net` `set_look` and pushed as `ServerMsg::HostLook` (protocol v22): to every connection that asked with `ClientMsg::WatchLook`, and to those again when it changes.

Clients keep the last look of each host (`host-looks.json`, by host key), so lists show icons for hosts that are off. A change made while the host is away is sent with the next connection, if nobody made a newer one.

Color: the host's own, else what this goatty had in `tabs.host_colors` before, else the automatic one. Icon: the host's own, else one for its system: the Mac's for macOS, a monitor for Windows, a server for the rest. A host with an older goattyd keeps the choice on this device only, until it's updated.

## Codes for several hosts

Several `goatty-pair:` codes separated by line breaks, at most six (a QR code with more is hard to scan). `PairToken::find_all` reads them. A goatty from before this takes the first and pairs with that one host.
