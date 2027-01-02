//! `goattyd net …`: this host on the local network (LAN) and/or the user's
//! tailnet, through the running daemon (it owns the gateway and pairing window).

use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use goatty_client::Control;
use goatty_config::cli_style::{self as st, eprintln, print, println};
use goatty_net::api::{NetStatus, Request, RouteStatus};
use goatty_net::gateway::PendingPair;
use goatty_net::identity::short;
use goatty_net::look::ICONS;
use goatty_net::pairing::{Device, spaced};

#[derive(Subcommand)]
pub enum NetCmd {
    /// Local network (LAN) and Tailscale state, pairing window, and paired devices.
    Status,
    /// Make this computer discoverable and reachable on your local network (LAN) and/or Tailscale.
    Enable {
        /// The TCP port (default: 7422, or the one used before).
        #[arg(long)]
        port: Option<u16>,
        /// Enable local network (LAN) discovery and encrypted gateway.
        #[arg(long)]
        lan: bool,
        /// Enable Tailscale Serve route.
        #[arg(long)]
        tailscale: bool,
    },
    /// Stop accepting remote connections (LAN, Tailscale, or both). Paired devices stay paired.
    Disable {
        /// Disable local network (LAN) only.
        #[arg(long)]
        lan: bool,
        /// Disable Tailscale Serve only.
        #[arg(long)]
        tailscale: bool,
    },
    /// Allow a new device: enables LAN/Tailscale access if needed, prints pairing codes, and waits for a device.
    Pair {
        /// How long the window stays open, in seconds.
        #[arg(long, default_value_t = 300)]
        secs: u64,
        /// The TCP port (default: 7422, or the one used before).
        #[arg(long)]
        port: Option<u16>,
        /// Enable local network (LAN) discovery for pairing.
        #[arg(long)]
        lan: bool,
        /// Enable Tailscale Serve for pairing.
        #[arg(long)]
        tailscale: bool,
        /// Print the pairing codes and return immediately, leaving the pairing window open in goattyd.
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
    /// Let a paired device add more devices to this computer, or stop that.
    Access {
        /// Its name, or the first 8 or more characters of its key (from `devices`).
        device: String,
        /// Whether it may hand out this computer's pairing codes.
        #[arg(long, value_parser = clap::builder::BoolishValueParser::new(), action = clap::ArgAction::Set, value_name = "on|off")]
        share: bool,
    },
    /// This computer's icon in every goatty (without NAME: the icons there are).
    Icon {
        /// One of the listed names, or `default`.
        name: Option<String>,
    },
    /// Forget a paired device (the first 8 or more characters of its key, from `devices`).
    Revoke { key: String },
    /// Turn all remote availability off and forget every paired device.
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

fn enable_tailscale(c: &mut Control, port: Option<u16>) -> Result<NetStatus> {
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
        NetCmd::Enable { port, lan, tailscale } => {
            let mut c = connect_or_start(client)?;
            let s = match (lan, tailscale) {
                (true, false) => request(&mut c, &Request::EnableLan { port })?,
                (false, true) => enable_tailscale(&mut c, port)?,
                (true, true) => {
                    let _ = request(&mut c, &Request::EnableLan { port })?;
                    enable_tailscale(&mut c, port)?
                }
                (false, false) => {
                    let current = request(&mut c, &Request::Status)?;
                    if current.tailscale.running().is_some() {
                        enable_tailscale(&mut c, port)?
                    } else {
                        bail!(
                            "Tailscale isn't running. Pass `--lan` to share on your local network, or start Tailscale and run `goattyd net enable --tailscale`."
                        );
                    }
                }
            };
            if s.lan_available {
                println!("{}", lan_line(&s));
            }
            if s.available {
                println!("{}", route(&s));
            }
            println!("{}", st::rich("Pair a device with `goattyd net pair` here (or Settings → Network)."));
            maybe_print_service_tip();
        }
        NetCmd::Disable { lan, tailscale } => {
            let mut c = Control::connect_local(client)?;
            let s = request(&mut c, &Request::Status)?;
            let disable_lan = lan || (!lan && !tailscale && s.lan_available);
            let disable_ts = tailscale || (!lan && !tailscale && s.available);
            if disable_lan {
                let _ = request(&mut c, &Request::DisableLan)?;
                println!("Local network (LAN) sharing is off.");
            }
            if disable_ts || (!disable_lan && !disable_ts) {
                let s = request(&mut c, &Request::Disable)?;
                println!("{}", route(&s));
            }
        }
        NetCmd::Pair { secs, port, lan, tailscale, no_wait, token_only, qr } => {
            let mut c = connect_or_start(client)?;
            pair(&mut c, secs, port, lan, tailscale, no_wait, token_only, qr)?;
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
        NetCmd::Access { device, share } => {
            let mut c = Control::connect_local(client)?;
            let d = find_device(&request(&mut c, &Request::Status)?.devices, &device)?;
            request(&mut c, &Request::SetAccess { key: d.key, share })?;
            let what = if share { "can add other devices to this computer now." } else { "can't add other devices any more." };
            println!("{} {what}", st::name(&d.name));
        }
        NetCmd::Icon { name: None } => {
            for (name, label) in ICONS {
                println!("  {} {}", st::name(format!("{name:<16}")), st::dim(label));
            }
        }
        NetCmd::Icon { name: Some(name) } => {
            let icon = (name != "default").then_some(name);
            if let Some(n) = icon.as_deref().filter(|n| !goatty_net::look::is_icon(n)) {
                bail!("no icon is called {n:?}: `goattyd net icon` lists them");
            }
            let mut c = connect_or_start(client)?;
            let now =
                goatty_shell::Dirs::from_env().map(|d| goatty_net::look::own(&goatty_net::Paths::new(d.tailnet_dir()))).unwrap_or_default();
            let look = now.changed(icon, now.color.clone());
            let reply = c.net(serde_json::to_string(&Request::SetLook { look })?)?;
            serde_json::from_str::<goatty_net::api::Reply>(&reply)?.into_look()?;
            println!("{} Every goatty connected to this computer shows it.", st::good("Icon changed."));
        }
        NetCmd::Revoke { key } => {
            let mut c = Control::connect_local(client)?;
            let s = request(&mut c, &Request::Revoke { key })?;
            println!("{} {} paired device(s) left.", st::good("Revoked."), s.devices.len());
        }
        NetCmd::Leave => {
            let mut c = Control::connect_local(client)?;
            request(&mut c, &Request::Leave)?;
            println!("This computer isn't available on the network any more, and no device is paired.");
        }
    }
    Ok(())
}

/// The device meant by its name or the start of its key.
fn find_device(devices: &[Device], what: &str) -> Result<Device> {
    let named: Vec<&Device> = devices.iter().filter(|d| d.name.eq_ignore_ascii_case(what)).collect();
    let by_key = || devices.iter().filter(|d| what.len() >= 8 && d.key.starts_with(what)).collect();
    match (if named.is_empty() { by_key() } else { named }).as_slice() {
        [one] => Ok((*one).clone()),
        [] => bail!("no paired device is called {what:?}: see `goattyd net devices`"),
        _ => bail!("several devices are called {what:?}: use the start of the key from `goattyd net devices`"),
    }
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

/// The Tailscale route's state, green when reachable, yellow when not.
fn route(s: &NetStatus) -> String {
    let text = s.route.describe(s.port);
    match s.route {
        RouteStatus::Active => st::good(text).to_string(),
        RouteStatus::Off => text,
        _ => st::warn(text).to_string(),
    }
}

/// The LAN gateway's state.
fn lan_line(s: &NetStatus) -> String {
    if !s.lan_available {
        return st::rich("off (`goattyd net enable --lan`)").to_string();
    }
    if s.lan_listening {
        let ips = if s.lan_addrs.is_empty() { String::new() } else { format!(" ({})", s.lan_addrs.join(", ")) };
        st::good(format!("discoverable on LAN, port {}{ips}", s.lan_port)).to_string()
    } else if let Some(err) = &s.lan_error {
        st::warn(err).to_string()
    } else {
        st::warn("LAN enabled, not listening").to_string()
    }
}

fn print_status(s: &NetStatus) {
    println!("{} {}", st::label("LAN", 10), lan_line(s));
    let mode = s.tailscale.running().map(|r| if r.tun { " (TUN)" } else { " (userspace networking)" }).unwrap_or_default();
    let ts = s.tailscale.describe();
    let ts = if s.tailscale.running().is_some() { st::good(ts).to_string() } else { st::warn(ts).to_string() };
    println!("{} {ts}{}", st::label("Tailscale", 10), st::dim(mode));
    if matches!(s.tailscale, goatty_net::tailscale::State::NotInstalled) {
        println!("{} {}", st::label("", 10), st::dim("optional — reaches your computers away from home: https://tailscale.com/download"));
    }
    if s.available {
        println!("{} {}", st::label("Tailnet", 10), route(s));
    } else if s.tailscale.running().is_some() {
        println!("{} {}", st::label("Tailnet", 10), st::rich("not available (`goattyd net enable --tailscale` or `goattyd net pair`)"));
    }
    println!("{} {}", st::label("Key", 10), st::name(short(&s.key)));
    match &s.pairing {
        Some(w) => {
            println!("{} {}", st::label("Pairing", 10), st::good(format!("open for {}:{:02}", w.secs_left / 60, w.secs_left % 60)));
            if let Some(code) = &w.short_code {
                println!("{} {}", st::label("Short code", 10), st::literal(code));
            }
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
        let by = d.shared_by.as_ref().map(|n| format!(" through {n}")).unwrap_or_default();
        let share = if d.share { ", can add devices" } else { "" };
        println!(
            "  {} {}  {}",
            st::name(format!("{:<24}", d.name)),
            &d.key[..16.min(d.key.len())],
            st::dim(format!("paired {}{by}{share}", ago(now.saturating_sub(d.paired_unix))))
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

#[allow(clippy::too_many_arguments)]
fn pair(
    c: &mut Control,
    secs: u64,
    port: Option<u16>,
    lan: bool,
    tailscale: bool,
    no_wait: bool,
    token_only: bool,
    qr: bool,
) -> Result<()> {
    let current = request(c, &Request::Status)?;
    match (lan, tailscale) {
        (true, false) => {
            if !current.lan_available || !current.lan_listening || port.is_some_and(|p| p != current.lan_port) {
                request(c, &Request::EnableLan { port })?;
            }
        }
        (false, true) => {
            if !current.available || port.is_some_and(|p| p != current.port) || current.route != RouteStatus::Active {
                enable_tailscale(c, port)?;
            }
        }
        (true, true) => {
            if !current.lan_available || !current.lan_listening || port.is_some_and(|p| p != current.lan_port) {
                request(c, &Request::EnableLan { port })?;
            }
            if !current.available || port.is_some_and(|p| p != current.port) || current.route != RouteStatus::Active {
                enable_tailscale(c, port)?;
            }
        }
        (false, false) => {
            if current.available || current.lan_available {
                // Respect whichever transport(s) the user already opted into.
                if current.available && (port.is_some_and(|p| p != current.port) || current.route != RouteStatus::Active) {
                    enable_tailscale(c, port)?;
                }
                if current.lan_available && (!current.lan_listening || port.is_some_and(|p| p != current.lan_port)) {
                    request(c, &Request::EnableLan { port })?;
                }
            } else if current.tailscale.running().is_some() {
                enable_tailscale(c, port)?;
            } else {
                bail!(
                    "Tailscale isn't running and local-network (LAN) sharing is off. Pass `--lan` to pair over your local network, or start Tailscale first."
                );
            }
        }
    }
    let before: BTreeMap<String, u64> = request(c, &Request::Status)?.devices.into_iter().map(|d| (d.key, d.paired_unix)).collect();
    let s = request(c, &Request::OpenPairing { secs: Some(secs) })?;
    if !s.available && !s.lan_available {
        bail!("enable LAN (`goattyd net enable --lan`) or Tailscale (`goattyd net enable --tailscale`) first");
    }
    let token = s.pairing.as_ref().and_then(|w| w.token.clone());
    let short_code = s.pairing.as_ref().and_then(|w| w.short_code.clone());
    if token_only {
        let tok = token.context("couldn't build a pairing code (enable LAN or Tailscale first)")?;
        println!("{tok}");
        return Ok(());
    }

    let tty = std::io::stdout().is_terminal();
    let mins = secs.div_ceil(60);
    let host_name = s
        .tailscale
        .running()
        .map(|r| r.me.name.as_str())
        .filter(|n| !n.is_empty())
        .map(String::from)
        .unwrap_or_else(goatty_client::tailnet::my_name);
    let interactive = !no_wait && std::io::stdin().is_terminal();
    print!("{}", pair_instructions(&host_name, &short_code, &token, &short(&s.key), mins, tty, qr));
    if qr {
        crate::qr::print(token.as_deref().context("couldn't build a pairing code (enable LAN or Tailscale first)")?)?;
        println!();
    }
    if token.is_some() && (!s.lan_listening || s.lan_addrs.is_empty()) {
        println!("{}\n", st::rich("The code only works over Tailscale. With `--lan` it works in the same network too."));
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
    let (tx, lines) = flume::unbounded::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let copy_again = || {
        if let Some(tok) = token.as_deref().filter(|_| tty) {
            copy_to_clipboard(tok);
            println!("{}", st::good("Copied the pairing code again."));
        }
    };
    let result = wait_for_device(c, &before, &lines, copy_again);
    let _ = request(c, &Request::ClosePairing);
    result
}

/// While the pairing window is open, ask about each device that wants to pair,
/// until one is paired. Keeps looking at the window while a question waits for
/// its answer, so it's taken back when the device cancels.
fn wait_for_device(c: &mut Control, before: &BTreeMap<String, u64>, lines: &flume::Receiver<String>, copy_again: impl Fn()) -> Result<()> {
    let mut seen = HashSet::new();
    let mut asking: Option<PendingPair> = None;
    loop {
        let line = match lines.recv_timeout(Duration::from_millis(500)) {
            Ok(line) => Some(line),
            Err(flume::RecvTimeoutError::Timeout) => None,
            Err(flume::RecvTimeoutError::Disconnected) => {
                std::thread::sleep(Duration::from_millis(500));
                // Nobody can answer any more: that's a no.
                asking.is_some().then(String::new)
            }
        };
        match (line, asking.take()) {
            (Some(answer), Some(p)) => {
                let accept = matches!(answer.trim(), "y" | "Y" | "yes");
                match request(c, &Request::Decide { id: p.id, accept }) {
                    Ok(_) if accept => {
                        println!("{} {}.", st::good("Paired with"), st::name(&p.name));
                        return Ok(());
                    }
                    Ok(_) => println!("{}", st::warn("Rejected.")),
                    Err(e) => println!("{} {e:#}", st::error("error:")),
                }
            }
            (Some(line), None) if line.trim().eq_ignore_ascii_case("c") => copy_again(),
            (_, question) => asking = question,
        }
        let s = request(c, &Request::Status)?;
        // What follows goes below an open question.
        let below = if asking.is_some() { "\n" } else { "" };
        if let Some(added) = s.devices.iter().find(|d| before.get(&d.key).is_none_or(|&prev| d.paired_unix > prev)) {
            println!("{below}{} {} {}", st::good("Paired with"), st::name(&added.name), st::dim(format!("({}).", short(&added.key))));
            return Ok(());
        }
        let Some(window) = s.pairing else {
            println!("{below}{}", st::warn("The pairing window closed."));
            return Ok(());
        };
        if let Some(p) = asking.take_if(|p| !window.pending.iter().any(|q| q.id == p.id)) {
            // Answered elsewhere (Settings → Network), unless goattyd says otherwise.
            let what = if window.withdrawn.iter().any(|w| w.id == p.id) { "cancelled the pairing." } else { "isn't waiting any more." };
            println!("{below}{} {}", st::name(&p.name), st::warn(what));
            // An answer on its way to this question isn't one to the next.
            std::thread::sleep(Duration::from_secs(1));
        }
        if asking.is_some() {
            continue;
        }
        let Some(p) = window.pending.into_iter().find(|p| seen.insert(p.id)) else { continue };
        while lines.try_recv().is_ok() {}
        print!(
            "\n{} {} wants to pair. Does its screen show {}? {} ",
            st::name(&p.name),
            st::dim(format!("({})", short(&p.key))),
            st::literal(spaced(&p.code)),
            st::dim("[y/N]")
        );
        std::io::stdout().flush()?;
        asking = Some(p);
    }
}

/// What `goattyd net pair` prints: the short code (for discovered devices /
/// phones) and the full `goatty-pair:…` code on a line of its own (nothing
/// else on that line, so a triple-click copies just the code), then where it
/// goes. `tty` says the code was sent to the clipboard, `qr` that it's drawn
/// below. Styled: print it through `cli_style`, which drops the colors without
/// a terminal.
fn pair_instructions(
    host_name: &str,
    short_code: &Option<String>,
    token: &Option<String>,
    key: &str,
    mins: u64,
    tty: bool,
    qr: bool,
) -> String {
    let host = st::name(host_name);
    let mut out = format!("{} on {host} for {mins} minute(s).\n\n", st::heading("Pairing is open"));
    if let Some(sc) = short_code {
        out.push_str(&format!(
            "{} {}:\n\n    {}\n\n",
            st::heading("Short code"),
            st::dim("(pick this device in the client or phone app and enter this code)"),
            st::literal(sc)
        ));
    }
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
    fn a_device_is_found_by_name_or_key() {
        let d = [Device::new("aaaabbbbcc", "Phone"), Device::new("ddddeeeeff", "tab"), Device::new("ddddeeee00", "tab")];
        assert_eq!(find_device(&d, "phone").unwrap().key, "aaaabbbbcc");
        assert_eq!(find_device(&d, "ddddeeeef").unwrap().key, "ddddeeeeff");
        assert!(find_device(&d, "tab").unwrap_err().to_string().contains("several"));
        assert!(find_device(&d, "aaaa").is_err() && find_device(&d, "ddddeeee").is_err());
    }

    #[test]
    fn the_code_is_alone_on_its_line() {
        let tok = Some("goatty-pair:AbC-_d".to_string());
        let sc = Some("H7K9-M2PR".to_string());
        let out = st::plain(&pair_instructions("devbox", &sc, &tok, "ab12cd34", 5, false, false));
        let lines: Vec<&str> = out.lines().filter(|l| l.contains("goatty-pair:")).collect();
        assert_eq!(lines, ["    goatty-pair:AbC-_d"], "{out}");
        assert!(out.contains("    H7K9-M2PR"), "{out}");
        assert!(!out.contains("copied"), "{out}");
        assert!(pair_instructions("devbox", &sc, &tok, "ab12cd34", 5, true, false).contains("copied to your clipboard"));
        // Phones: how to get the QR code, or that it's there.
        assert_eq!(out.lines().filter(|l| l.contains("goattyd net pair --qr")).count(), 1, "{out}");
        let drawn = st::plain(&pair_instructions("devbox", &sc, &tok, "ab12cd34", 5, false, true));
        assert!(drawn.contains("QR code below") && !drawn.contains("--qr"), "{drawn}");
        // Without a code, it still says how to pair.
        assert!(pair_instructions("devbox", &None, &None, "ab12cd34", 5, false, false).contains("6-digit code"));
    }
}
