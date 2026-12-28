//! goatty mobile without a phone:
//!
//! ```text
//! gm-cli [-J user@jump] user@host[:port] [ls | new | attach ID | install | set-up-key]
//! gm-cli pair host[:port]
//! ```
//!
//! `pair` asks a host over Tailscale and shows the six digits to compare there.
//! `new` is the default. Leave with Ctrl+] (the session keeps running).
//! State is kept in `$GM_CLI_DIR` (default `~/.cache/gm-cli`), not safely:
//! it's for tests. `GM_CLI_PASSWORD` answers password questions.

use std::io::{Read as _, Write as _};
use std::os::fd::AsRawFd as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use gm_cli::Desktop;
use gm_cli::paint::Painter;
use goatty_mobile_core::conn::{HostView, Phase};
use goatty_mobile_core::hosts::{Host, parse_address};
use goatty_mobile_core::input::{KeyCode, KeyInput, KeyMods};
use goatty_mobile_core::keybar::KeyAction;
use goatty_mobile_core::pane::{CellSize, PaneLink};
use goatty_mobile_core::questions::QuestionKind;
use goatty_mobile_core::{App, Pane};

fn main() {
    env_logger::init();
    if let Err(e) = run() {
        eprintln!("gm-cli: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1).peekable();
    let jump = args.next_if(|a| a == "-J").and_then(|_| args.next());
    let Some(address) = args.next() else { bail!("whom to connect to? (user@host[:port])") };
    let command = args.next().unwrap_or_else(|| "new".into());
    let dir = match std::env::var_os("GM_CLI_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME isn't set")?).join(".cache/gm-cli"),
    };
    let (app, desktop) = Desktop::app(dir)?;
    if address == "pair" {
        let pairing = app.start_pairing(command)?;
        println!("{} asks for {}", pairing.name(), pairing.code());
        println!("paired: {}", pairing.wait()?);
        return Ok(());
    }
    let jump = jump.map(|j| save(&app, &j, None)).transpose()?;
    let id = save(&app, &address, jump)?;
    app.connect(id.clone());
    let host = connected(&app, &desktop, &id, command == "install")?;
    match command.as_str() {
        "ls" => {
            // The list comes a moment after the connection.
            let listed = || app.hosts().into_iter().find(|h| h.host.id == id).map(|h| h.sessions).filter(|s| !s.is_empty());
            for s in desktop.wait_for(Duration::from_secs(2), listed).unwrap_or_default() {
                println!("{}\t{}x{}\t{}\t{}", s.id, s.cols, s.rows, s.process.as_deref().unwrap_or("-"), s.title);
            }
        }
        "install" => println!("goattyd {} runs on {}", host.daemon_version.unwrap_or_default(), host.hostname.unwrap_or_default()),
        "set-up-key" => {
            let key = app.set_up_key(id.clone(), None)?;
            println!("{} logs in now: {}", key.name, key.fingerprint);
        }
        "new" => {
            let pane = app.open_pane(id.clone(), None, window(), None)?;
            terminal(&desktop, &pane)?;
        }
        "attach" => {
            let session = args.next().context("which session? (see ls)")?.parse().context("a session is a number")?;
            let pane = app.open_pane(id.clone(), Some(session), window(), None)?;
            terminal(&desktop, &pane)?;
        }
        other => bail!("unknown command {other}"),
    }
    app.disconnect(id);
    Ok(())
}

fn save(app: &App, address: &str, jump: Option<String>) -> Result<String> {
    let parsed = parse_address(address);
    let port = parsed.port.unwrap_or(22);
    let user = parsed.user.or_else(|| std::env::var("USER").ok()).context("whose login? (user@host)")?;
    let old = app.hosts().into_iter().map(|h| h.host).find(|h| h.address == parsed.address && h.port == port && h.user == user);
    let host = old.unwrap_or_else(|| Host::new(&parsed.address, port, &user));
    Ok(app.save_host(Host { jump, ..host }, None)?)
}

/// Wait for the connection, asking what it asks.
fn connected(app: &Arc<App>, desktop: &Desktop, id: &str, install: bool) -> Result<HostView> {
    let mut installing = false;
    let view = || app.hosts().into_iter().find(|h| h.host.id == id);
    loop {
        let step = desktop.wait_for(Duration::from_secs(3600), || {
            let v = view()?;
            (!app.questions().is_empty() || !matches!(v.phase, Phase::Connecting | Phase::Reconnecting { .. })).then_some(v)
        });
        for q in app.questions() {
            match q.kind {
                QuestionKind::HostKey { algorithm, fingerprint, .. } => {
                    let yes = ask(&format!("{} shows the {algorithm} key {fingerprint}. Right? [y/N] ", q.asker), true)?;
                    app.answer(q.id, yes.trim() == "y", vec![], false);
                }
                QuestionKind::Login { title, instructions, fields, .. } => {
                    if !(title.clone() + &instructions).trim().is_empty() {
                        eprintln!("{title} {instructions}");
                    }
                    let answer = |f: &goatty_mobile_core::questions::QuestionField| match std::env::var("GM_CLI_PASSWORD") {
                        Ok(p) if !f.visible => Ok(p),
                        _ => ask(&format!("{} {}", q.asker, f.text), f.visible),
                    };
                    let fields = fields.iter().map(answer).collect::<Result<Vec<_>>>()?;
                    app.answer(q.id, true, fields, false);
                }
                QuestionKind::UseKey { key, .. } => {
                    let yes = ask(&format!("A program on {} wants to use the key {key}. Allow it? [y/N] ", q.asker), true)?;
                    app.answer(q.id, yes.trim() == "y", vec![], false);
                }
            }
        }
        let Some(v) = step else { bail!("no answer") };
        match v.phase {
            Phase::Connected if !install || installing => return Ok(v),
            Phase::Connected => {
                installing = true;
                app.install_daemon(id.to_string(), false);
            }
            Phase::NeedsDaemon { ref problem, ref system, .. } => {
                if !install || installing {
                    bail!("goattyd: {problem:?} ({system}); see `install`");
                }
                installing = true;
                app.install_daemon(id.to_string(), false);
            }
            Phase::Failed { ref why, .. } | Phase::NeedsUser { ref why } => bail!("{why}"),
            Phase::Idle => bail!("cancelled"),
            Phase::Installing { .. } => std::thread::sleep(Duration::from_millis(100)),
            _ => {}
        }
    }
}

fn ask(prompt: &str, visible: bool) -> Result<String> {
    eprint!("{prompt}");
    let _raw = if visible { None } else { Some(Raw::new(true)) };
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    if !visible {
        eprintln!();
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

/// The terminal's settings, put back at the end.
struct Raw(libc::termios);

impl Raw {
    /// `line`: whole lines as usual, only without echo.
    fn new(line: bool) -> Self {
        let fd = std::io::stdin().as_raw_fd();
        // SAFETY: plain C calls on a zeroed, then filled in struct.
        unsafe {
            let mut old: libc::termios = std::mem::zeroed();
            libc::tcgetattr(fd, &raw mut old);
            let mut new = old;
            if line {
                new.c_lflag &= !libc::ECHO
            } else {
                libc::cfmakeraw(&raw mut new)
            }
            libc::tcsetattr(fd, libc::TCSANOW, &raw const new);
            Self(old)
        }
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: the settings read in `new`.
        unsafe { libc::tcsetattr(std::io::stdin().as_raw_fd(), libc::TCSANOW, &raw const self.0) };
    }
}

fn window() -> CellSize {
    // SAFETY: the ioctl fills in the struct, which stays zeroed if it fails.
    let size = unsafe {
        let mut size: libc::winsize = std::mem::zeroed();
        libc::ioctl(std::io::stdout().as_raw_fd(), libc::TIOCGWINSZ, &raw mut size);
        size
    };
    let or = |v: u16, d: u32| if v == 0 { d } else { v.into() };
    CellSize { cols: or(size.ws_col, 80), rows: or(size.ws_row, 24), cell_width: 10, cell_height: 20 }
}

fn terminal(desktop: &Desktop, pane: &Pane) -> Result<()> {
    let raw = Raw::new(false);
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut buf = [0; 4096];
        while let Ok(n @ 1..) = std::io::stdin().read(&mut buf) {
            if tx.send(buf[..n].to_vec()).is_err() {
                return;
            }
        }
    });
    let mut out = std::io::stdout();
    out.write_all(b"\x1b[?1049h")?;
    let mut painter = Painter::default();
    let mut buf = vec![0; 1 << 16];
    let end = loop {
        match rx.recv_timeout(Duration::from_millis(8)) {
            Ok(bytes) if bytes.contains(&0x1d) => break None,
            Ok(bytes) => type_bytes(pane, &bytes),
            Err(RecvTimeoutError::Disconnected) => break None,
            Err(RecvTimeoutError::Timeout) => {}
        }
        pane.resize(window());
        pane.expire_predictions();
        if desktop.take_dirty(pane.id()) {
            let size = loop {
                match pane.frame(&mut buf, false) {
                    Ok(n) => break n,
                    Err(n) => buf.resize(n, 0),
                }
            };
            out.write_all(painter.paint(&buf[..size]).ansi.as_bytes())?;
            out.flush()?;
        }
        match pane.view().link {
            PaneLink::Exited { .. } => break Some("the shell ended".to_string()),
            PaneLink::Lost { why } => break Some(why),
            _ => {}
        }
    };
    out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l")?;
    out.flush()?;
    drop(raw);
    if let Some(end) = end {
        eprintln!("{end}");
    }
    Ok(())
}

fn type_bytes(pane: &Pane, bytes: &[u8]) {
    for c in String::from_utf8_lossy(bytes).split_inclusive(|c: char| c.is_control()) {
        let (text, control) = match c.char_indices().next_back() {
            Some((i, last)) if last.is_control() => (&c[..i], Some(last)),
            _ => (c, None),
        };
        if !text.is_empty() {
            pane.text(0, text.to_string());
        }
        let mods = KeyMods { ctrl: true, ..KeyMods::default() };
        let key = match control {
            None => continue,
            Some('\r') => KeyInput::press(KeyCode::Enter, KeyMods::default()),
            Some('\t') => KeyInput::press(KeyCode::Tab, KeyMods::default()),
            Some('\x7f') => KeyInput::press(KeyCode::Backspace, KeyMods::default()),
            Some('\x1b') => {
                pane.bar(KeyAction::Text { text: "\x1b".into() }, false);
                continue;
            }
            Some(c) => KeyInput::press(KeyCode::Text { text: char::from(c as u8 | 0x40).to_ascii_lowercase().to_string() }, mods),
        };
        pane.key(key);
    }
}
