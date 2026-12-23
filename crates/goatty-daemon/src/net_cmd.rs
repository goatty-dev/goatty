//! `goattyd net …`: this host on the user's tailnet, through the running
//! daemon (it owns the gateway and the pairing window).

use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use goatty_client::Control;
use goatty_config::cli_style::{self as st, eprintln, print, println};
use goatty_net::api::{NetStatus, Request, RouteStatus};
use goatty_net::identity::short;
use goatty_net::pairing::spaced;

#[derive(Subcommand)]
pub enum NetCmd {
    /// Tailscale's state, whether this computer is available, the pairing window, paired devices.
    Status,
    /// Make this computer available to your other devices on your tailnet (adds one `tailscale serve` route).
    Enable {
        /// The tailnet port (default: 7422, or the one used before).
        #[arg(long)]
        port: Option<u16>,
    },
    /// Remove goatty's Serve route. Paired devices stay paired.
    Disable,
    /// Allow a new device: enables tailnet access if needed, prints a one-time pairing code, and waits for a device.
    Pair {
        /// How long the window stays open, in seconds.
        #[arg(long, default_value_t = 300)]
        secs: u64,
        /// The tailnet port (default: 7422, or the one used before).
        #[arg(long)]
        port: Option<u16>,
        /// Print the pairing code and return immediately, leaving the pairing window open in goattyd.
        #[arg(long)]
        no_wait: bool,
        /// Print only the raw `goatty-pair:…` pairing code and return immediately (for scripts).
        #[arg(long, conflicts_with = "qr")]
        token_only: bool,
        /// Also draw the pairing code as a QR code, to scan with a phone.
        #[arg(long)]
        qr: bool,
    },
    /// Authorize a device's public key directly (64 hex characters).
    Authorize {
        /// The client device's ed25519 public key (hex).
        key: String,
        /// Friendly name for the device.
        #[arg(default_value = "goatty")]
        name: String,
    },
    /// The devices paired with this computer.
    Devices,
    /// Forget a paired device (the first 8 or more characters of its key, from `devices`).
    Revoke { key: String },
    /// Turn availability off and forget every paired device.
    Leave,
}

fn request(control: &mut Control, req: &Request) -> Result<NetStatus> {
    let reply = control.net(serde_json::to_string(req)?)?;
    serde_json::from_str::<goatty_net::api::Reply>(&reply)?.into_result()
}

/// Connect to the running local `goattyd`, starting it first if needed.
fn connect_or_start(client: &str) -> Result<Control> {
    if let Ok(c) = Control::connect_local(client) {
        return Ok(c);
    }
    let _stream = goatty_client::connect_or_spawn_daemon(std::env::current_exe().ok())?;
    Control::connect_local(client)
}

fn enable(c: &mut Control, port: Option<u16>) -> Result<NetStatus> {
    match request(c, &Request::Enable { port }) {
        Ok(s) => Ok(s),
        Err(e) => {
            if let Ok(s) = request(c, &Request::Status)
                && let RouteStatus::Permission(p) = &s.route
            {
                eprintln!("{} Tailscale doesn't let goatty add its Serve route yet. {}", st::warn_mark(), st::rich(p.advice()));
                eprintln!("    {}", st::literal(&p.direct));
                std::process::exit(1);
            }
            Err(e)
        }
    }
}

pub fn run(cmd: NetCmd, client: &str) -> Result<()> {
    match cmd {
        NetCmd::Status => {
            let mut c = Control::connect_local(client)?;
            print_status(&request(&mut c, &Request::Status)?);
        }
        NetCmd::Enable { port } => {
            let mut c = connect_or_start(client)?;
            let s = enable(&mut c, port)?;
            println!("{}", route(&s));
            println!("{}", st::rich("Pair a device with `goattyd net pair` here (or Settings → Network)."));
            maybe_print_service_tip();
        }
        NetCmd::Disable => {
            let mut c = Control::connect_local(client)?;
            let s = request(&mut c, &Request::Disable)?;
            println!("{}", route(&s));
        }
        NetCmd::Pair { secs, port, no_wait, token_only, qr } => {
            let mut c = connect_or_start(client)?;
            pair(&mut c, secs, port, no_wait, token_only, qr)?;
        }
        NetCmd::Authorize { key, name } => {
            let mut c = connect_or_start(client)?;
            let s = request(&mut c, &Request::AuthorizeDevice { key: key.clone(), name: name.clone() })?;
            println!(
                "{} {} {}. {} paired device(s) total.",
                st::good("Authorized"),
                st::name(&name),
                st::dim(format!("({})", short(&key))),
                s.devices.len()
            );
        }
        NetCmd::Devices => {
            let mut c = Control::connect_local(client)?;
            print_devices(&request(&mut c, &Request::Status)?);
        }
        NetCmd::Revoke { key } => {
            let mut c = Control::connect_local(client)?;
            let s = request(&mut c, &Request::Revoke { key })?;
            println!("{} {} paired device(s) left.", st::good("Revoked."), s.devices.len());
        }
        NetCmd::Leave => {
            let mut c = Control::connect_local(client)?;
            request(&mut c, &Request::Leave)?;
            println!("This computer isn't available on the tailnet any more, and no device is paired.");
        }
    }
    Ok(())
}

fn maybe_print_service_tip() {
    #[cfg(unix)]
    if std::env::var_os("GOATTY_SOCKET").is_none() && !goatty_client::service::installed() {
        println!(
            "{} {}",
            st::heading("Tip:"),
            st::rich("on a headless server, run `goattyd service install` so goattyd stays available across restarts.")
        );
    }
}

/// The route's state, green when this computer is reachable, yellow when not.
fn route(s: &NetStatus) -> String {
    let text = s.route.describe(s.port);
    match s.route {
        RouteStatus::Active => st::good(text).to_string(),
        RouteStatus::Off => text,
        _ => st::warn(text).to_string(),
    }
}

fn print_status(s: &NetStatus) {
    let mode = s.tailscale.running().map(|r| if r.tun { " (TUN)" } else { " (userspace networking)" }).unwrap_or_default();
    let ts = s.tailscale.describe();
    let ts = if s.tailscale.running().is_some() { st::good(ts).to_string() } else { st::warn(ts).to_string() };
    println!("{} {ts}{}", st::label("Tailscale", 10), st::dim(mode));
    if matches!(s.tailscale, goatty_net::tailscale::State::NotInstalled) {
        println!(
            "{} {}",
            st::label("", 10),
            st::dim("goatty reaches your other computers through Tailscale when you have it: https://tailscale.com/download")
        );
    }
    if s.available {
        println!("{} {}", st::label("Here", 10), route(s));
    } else {
        println!("{} {}", st::label("Here", 10), st::rich("not available on the tailnet (`goattyd net enable` or `goattyd net pair`)"));
    }
    println!("{} {}", st::label("Key", 10), st::name(short(&s.key)));
    match &s.pairing {
        Some(w) => {
            println!("{} {}", st::label("Pairing", 10), st::good(format!("open for {}:{:02}", w.secs_left / 60, w.secs_left % 60)));
            if let Some(tok) = &w.token {
                println!("{} {}", st::label("Code", 10), st::literal(tok));
            }
        }
        None => println!("{} {}", st::label("Pairing", 10), st::dim("closed")),
    }
    println!();
    print_devices(s);
}

fn print_devices(s: &NetStatus) {
    if s.devices.is_empty() {
        println!("{}", st::dim("No paired devices."));
        return;
    }
    println!("{}", st::heading("Paired devices:"));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    for d in &s.devices {
        println!(
            "  {} {}  {}",
            st::name(format!("{:<24}", d.name)),
            &d.key[..16.min(d.key.len())],
            st::dim(format!("paired {}", ago(now.saturating_sub(d.paired_unix))))
        );
    }
}

/// `today`, `yesterday`, `5 days ago`.
pub fn ago(secs: u64) -> String {
    match secs / 86_400 {
        0 => "today".into(),
        1 => "yesterday".into(),
        n => format!("{n} days ago"),
    }
}

fn pair(c: &mut Control, secs: u64, port: Option<u16>, no_wait: bool, token_only: bool, qr: bool) -> Result<()> {
    let current = request(c, &Request::Status)?;
    if !current.available || port.is_some_and(|p| p != current.port) || current.route != RouteStatus::Active {
        enable(c, port)?;
    }
    let before: BTreeMap<String, u64> = request(c, &Request::Status)?.devices.into_iter().map(|d| (d.key, d.paired_unix)).collect();
    let s = request(c, &Request::OpenPairing { secs: Some(secs) })?;
    if !s.available {
        bail!("this computer isn't available on the tailnet: `goattyd net enable` first");
    }
    let token = s.pairing.as_ref().and_then(|w| w.token.clone());
    if token_only {
        let tok = token.context("couldn't build a pairing code (is Tailscale running?)")?;
        println!("{tok}");
        return Ok(());
    }

    let tty = std::io::stdout().is_terminal();
    let mins = secs.div_ceil(60);
    let host_name = s.tailscale.running().map(|r| r.me.name.as_str()).filter(|n| !n.is_empty()).unwrap_or("this host");
    let interactive = !no_wait && std::io::stdin().is_terminal();
    print!("{}", pair_instructions(host_name, &token, &short(&s.key), mins, tty, qr));
    if qr {
        crate::qr::print(token.as_deref().context("couldn't build a pairing code (is Tailscale running?)")?)?;
        println!();
    }
    if let Some(tok) = token.as_deref().filter(|_| tty) {
        copy_to_clipboard(tok);
    }

    if !interactive {
        println!("{}", st::dim(format!("Pairing stays open in goattyd for {mins} minute(s).")));
        return Ok(());
    }

    let copy_hint = if token.is_some() && tty { "c + Enter copies the code again · " } else { "" };
    println!("{} {}", st::heading("Waiting for a device…"), st::dim(format!("({copy_hint}Ctrl+C cancels)")));
    // Lines from stdin, read on their own thread so the window can be
    // watched meanwhile (`c` copies the code again; a pairing request asks y/N).
    let (tx, lines) = flume::unbounded::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut seen = HashSet::new();
    let result = loop {
        match lines.recv_timeout(Duration::from_millis(500)) {
            Ok(line) if line.trim().eq_ignore_ascii_case("c") => {
                if let Some(tok) = token.as_deref().filter(|_| tty) {
                    copy_to_clipboard(tok);
                    println!("{}", st::good("Copied the pairing code again."));
                }
            }
            Ok(_) | Err(flume::RecvTimeoutError::Timeout) => {}
            // stdin closed: keep watching at the same pace.
            Err(flume::RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(500)),
        }
        let s = match request(c, &Request::Status) {
            Ok(s) => s,
            Err(e) => break Err(e),
        };
        if let Some(added) = s.devices.iter().find(|d| before.get(&d.key).is_none_or(|&prev| d.paired_unix > prev)) {
            println!("{} {} {}", st::good("Paired with"), st::name(&added.name), st::dim(format!("({}).", short(&added.key))));
            break Ok(());
        }
        let Some(window) = s.pairing else {
            println!("{}", st::warn("The pairing window closed."));
            break Ok(());
        };
        let Some(p) = window.pending.into_iter().find(|p| seen.insert(p.id)) else { continue };
        print!(
            "\n{} {} wants to pair. Does its screen show {}? {} ",
            st::name(&p.name),
            st::dim(format!("({})", short(&p.key))),
            st::literal(spaced(&p.code)),
            st::dim("[y/N]")
        );
        std::io::stdout().flush()?;
        let answer = lines.recv().unwrap_or_default();
        let accept = matches!(answer.trim(), "y" | "Y" | "yes");
        match request(c, &Request::Decide { id: p.id, accept }) {
            Ok(_) if accept => {
                println!("{} {}.", st::good("Paired with"), st::name(&p.name));
                break Ok(());
            }
            Ok(_) => println!("{}", st::warn("Rejected.")),
            Err(e) => println!("{} {e:#}", st::error("error:")),
        }
    };
    let _ = request(c, &Request::ClosePairing);
    result
}

/// What `goattyd net pair` prints: the code on a line of its own (nothing
/// else on that line, so a triple-click copies just the code), then where it
/// goes. `tty` says the code was sent to the clipboard, `qr` that it's drawn
/// below. Styled: print it
/// through `cli_style`, which drops the colors without a terminal.
fn pair_instructions(host_name: &str, token: &Option<String>, key: &str, mins: u64, tty: bool, qr: bool) -> String {
    let host = st::name(host_name);
    let mut out = format!("{} on {host} for {mins} minute(s).\n\n", st::heading("Pairing is open"));
    if let Some(tok) = token {
        let copied = if tty { " (copied to your clipboard, if your terminal allows it)" } else { "" };
        out.push_str(&format!("{}{}:\n\n    {}\n\n", st::heading("Pairing code"), st::dim(copied), st::literal(tok)));
        out.push_str("Paste it on the computer you want to use:\n");
        out.push_str(&format!("  {} in goatty: {}\n", st::dim("•"), st::bold("Settings → Network → Add a computer")));
        out.push_str(&format!(
            "  {} {}\n",
            st::dim("•"),
            st::rich("or in a terminal there: run `goatty net pair` and paste it when asked")
        ));
        let phone = if qr { "on a phone: scan the QR code below" } else { "on a phone: scan it, `goattyd net pair --qr` draws it" };
        out.push_str(&format!("  {} {}\n\n", st::dim("•"), st::rich(phone)));
        out.push_str(&format!(
            "{} there, you can also pick \"{host}\" in goatty's host switcher and confirm its 6-digit code here {}.\n\n",
            st::heading("No code needed:"),
            st::dim(format!("(key {key})"))
        ));
    } else {
        out.push_str(&format!(
            "On the computer you want to use, pick \"{host}\" in goatty's host switcher and confirm its 6-digit code here {}.\n\n",
            st::dim(format!("(key {key})"))
        ));
    }
    out
}

/// Put `text` on the clipboard of the computer whose terminal shows this
/// (OSC 52; it works over SSH, and goatty asks the user's setting first).
pub fn copy_to_clipboard(text: &str) {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(text);
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "\x1b]52;c;{b64}\x07");
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_is_alone_on_its_line() {
        let tok = Some("goatty-pair:AbC-_d".to_string());
        let out = st::plain(&pair_instructions("devbox", &tok, "ab12cd34", 5, false, false));
        let lines: Vec<&str> = out.lines().filter(|l| l.contains("goatty-pair:")).collect();
        assert_eq!(lines, ["    goatty-pair:AbC-_d"], "{out}");
        assert!(!out.contains("copied"), "{out}");
        assert!(pair_instructions("devbox", &tok, "ab12cd34", 5, true, false).contains("copied to your clipboard"));
        // Phones: how to get the QR code, or that it's there.
        assert_eq!(out.lines().filter(|l| l.contains("goattyd net pair --qr")).count(), 1, "{out}");
        let drawn = st::plain(&pair_instructions("devbox", &tok, "ab12cd34", 5, false, true));
        assert!(drawn.contains("QR code below") && !drawn.contains("--qr"), "{drawn}");
        // Without a code, it still says how to pair.
        assert!(pair_instructions("devbox", &None, "ab12cd34", 5, false, false).contains("6-digit code"));
    }
}
