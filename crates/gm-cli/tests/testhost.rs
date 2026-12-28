//! The whole core against a real sshd and goattyd (testhost/run.sh up):
//!
//!     cargo test -p gm-cli -- --include-ignored

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use gm_cli::answer_all;
use goatty_mobile_core::conn::{DaemonProblem, FailureKind, LoginWay, Phase};
use goatty_mobile_core::keybar::KeyAction;
use goatty_mobile_core::keys::KeyHome;
use goatty_mobile_core::network::NetworkState;
use goatty_mobile_core::pane::{CellPos, CellSize, Granularity, Jumped, LineAction, PaneLink, Scrolled};
use goatty_mobile_core::settings::{ProgramClipboard, Settings};
use goatty_mobile_core::{DAEMON_VERSION, PaneEvent, can_install};

mod common;
use common::*;

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_shell_shows_what_it_prints_and_stays() {
    let _host = quiet();
    let p = phone("dev");
    let view = p.connect();
    assert_eq!(view.phase, Phase::Connected);
    assert_eq!(view.hostname.as_deref(), Some("testhost"));
    assert_eq!(view.daemon_version.as_deref(), Some(DAEMON_VERSION));
    assert!(!view.update_available);

    let mut s = p.open(None, SIZE);
    s.run("printf 'one\\ntwo\\n'; echo $((40 + 2)) $COLUMNS");
    s.until("42 60");
    // A second frame only brings what changed.
    s.run("true");
    s.until("42 60");
    assert!(s.draw().fresh <= 2, "a quiet screen costs nothing");
    s.run("echo grüße 日本 '─'");
    s.until("grüße 日本 ─");

    let session = s.pane.view().session;
    p.app.close_pane(s.pane.id(), false).unwrap();
    let listed = p.os.wait_for(Duration::from_secs(5), || p.view().sessions.iter().find(|x| x.id == session).cloned());
    assert!(listed.is_some(), "it keeps running");

    let mut again = p.open(Some(session), SIZE);
    again.until("42 60");
    again.run("exit");
    let ended = PaneLink::Exited { code: Some(0) };
    again.wait_link(Duration::from_secs(5), &ended);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn an_outage_is_survived() {
    let _upset = Upset(HOST.write());
    let p = phone("dev");
    assert_eq!(p.connect().phase, Phase::Connected);
    // Without a saved password the app has to ask after an outage; saved, it
    // comes back by itself.
    let host = p.view().host;
    p.app.save_host(host, Some(PASSWORD.into())).unwrap();
    let mut s = p.open(None, SIZE);
    s.run("(sleep 15; printf '\\nwhile you were away\\n') & echo started");
    s.until("started");
    testhost("outage");
    let start = Instant::now();
    s.wait_link(Duration::from_secs(29), &PaneLink::Reconnecting);
    println!("noticed after {:?}", start.elapsed());
    std::thread::sleep(Duration::from_secs(30).saturating_sub(start.elapsed()));
    testhost("ok");
    let back = Instant::now();
    s.wait_link(Duration::from_secs(30), &PaneLink::Connected);
    println!("back after {:?}", back.elapsed());
    s.until("while you were away");
    s.run("echo still $((1 + 1))");
    s.until("still 2");
    assert_eq!(p.settle(Duration::from_secs(2)).phase, Phase::Connected);
    p.app.close_pane(s.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_changed_network_reconnects_at_once() {
    let _host = quiet();
    let p = phone("dev");
    p.connect();
    p.app.save_host(p.view().host, Some(PASSWORD.into())).unwrap();
    let mut s = p.open(None, SIZE);
    s.run("echo before");
    s.until("before");
    let start = Instant::now();
    p.app.set_network(NetworkState { online: true, metered: false, cellular: false }, true);
    p.os.wait_for(Duration::from_secs(5), || (s.link() != PaneLink::Connected).then_some(()));
    s.wait_link(Duration::from_secs(10), &PaneLink::Connected);
    println!("moved to another network in {:?}", start.elapsed());
    s.run("echo after");
    s.until("after");
    p.app.close_pane(s.pane.id(), true).unwrap();
}

/// On cellular the old connection can't say goodbye: for the host it's another
/// device that still has the terminal's size.
#[test]
#[ignore = "needs testhost/run.sh up"]
fn the_size_stays_ours_when_the_old_link_lingers() {
    let _upset = Upset(HOST.write());
    let p = phone("dev");
    p.connect();
    p.app.save_host(p.view().host, Some(PASSWORD.into())).unwrap();
    let mut s = p.open(None, SIZE);
    s.run("echo before");
    s.until("before");
    in_host("pkill -STOP -u dev sshd");
    // Something comes or goes on the screen meanwhile.
    s.pane.resize(CellSize { rows: SIZE.rows - 2, ..SIZE });
    p.app.set_network(NetworkState { online: true, metered: true, cellular: true }, true);
    p.os.wait_for(Duration::from_secs(5), || (s.link() != PaneLink::Connected).then_some(()));
    s.wait_link(Duration::from_secs(10), &PaneLink::Connected);
    std::thread::sleep(Duration::from_secs(1));
    let watching = s.pane.view().watching;
    // It goes on in the new size without a word about it.
    s.pane.resize(CellSize { cols: SIZE.cols, rows: SIZE.rows - 3, ..SIZE });
    s.run("stty size");
    let rows = SIZE.rows - 3;
    s.until(&format!("{rows} {}", SIZE.cols));
    in_host("pkill -CONT -u dev sshd");
    assert!(!watching);
    p.app.close_pane(s.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn without_a_saved_password_reconnecting_asks() {
    let _host = quiet();
    let p = phone("dev");
    p.connect();
    let s = p.open(None, SIZE);
    p.app.set_network(NetworkState { online: true, metered: false, cellular: false }, true);
    let phase = p.os.wait_for(Duration::from_secs(20), || match p.view().phase {
        Phase::NeedsUser { why } => Some(why),
        _ => None,
    });
    assert!(phase.is_some(), "{:?}", p.view().phase);
    s.wait_link(Duration::from_secs(5), &PaneLink::NeedsUser);
    // Enter in the terminal tries again, now with questions.
    s.run("");
    let asked = p.os.wait_for(Duration::from_secs(10), || answer_all(&p.app, PASSWORD).then_some(()));
    assert!(asked.is_some());
    s.wait_link(Duration::from_secs(10), &PaneLink::Connected);
    p.app.close_pane(s.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_key_is_set_up_and_used() {
    let _upset = Upset(HOST.write());
    let p = phone("dev");
    assert_eq!(p.connect().login, Some(LoginWay::Password));
    let key = p.app.set_up_key(p.host.clone(), None).unwrap();
    assert_eq!(p.view().login, Some(LoginWay::Key), "it was tried");
    assert_eq!(key.home, KeyHome::Hardware);
    assert_eq!(p.view().host.key.as_ref(), Some(&key.id));
    let used = p.os.signatures.load(Ordering::Relaxed);
    assert!(used > 0);
    // A second time finds the key there and adds nothing.
    p.app.set_up_key(p.host.clone(), None).unwrap();
    let blob = key.public_key.split(' ').nth(1).unwrap();
    assert_eq!(in_host(&format!("grep -cF {blob} /home/dev/.ssh/authorized_keys")).trim(), "1");
    p.app.disconnect(p.host.clone());
    p.app.connect(p.host.clone());
    let up = p.os.wait_for(Duration::from_secs(10), || (p.view().phase == Phase::Connected).then_some(()));
    assert!(up.is_some() && p.app.questions().is_empty(), "{:?}", p.view().phase);
    assert!(p.os.signatures.load(Ordering::Relaxed) > used);
    assert_eq!(p.view().login, Some(LoginWay::Key));
    // The computer forgot the key: the app must not claim that it works.
    in_host(&format!("sed -i '\\|{blob}|d' /home/dev/.ssh/authorized_keys"));
    p.app.disconnect(p.host.clone());
    let v = p.connect();
    assert_eq!((v.phase, v.login), (Phase::Connected, Some(LoginWay::Password)));
    assert_eq!(v.host.key, Some(key.id.clone()));
    // Setting it up again brings it back.
    assert_eq!(p.app.set_up_key(p.host.clone(), Some(key.id)).unwrap().public_key, key.public_key);
    assert_eq!(p.view().login, Some(LoginWay::Key));
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_wrong_password_is_told() {
    let _host = quiet();
    let p = phone("dev");
    p.app.connect(p.host.clone());
    let v = p.os.wait_for(Duration::from_secs(40), || {
        answer_all(&p.app, "wrong");
        let v = p.view();
        matches!(v.phase, Phase::Failed { .. }).then_some(v)
    });
    let v = v.unwrap_or_else(|| panic!("{:?}", p.view().phase));
    assert!(matches!(v.phase, Phase::Failed { kind: FailureKind::Denied, .. }), "{:?}", v.phase);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn goattyd_is_installed_after_consent() {
    if !can_install() {
        eprintln!("skipped: this version of goattyd isn't released");
        return;
    }
    let _upset = Upset(HOST.write());
    let forget = "pkill -u fresh goattyd; sleep 0.3; rm -rf /home/fresh/.local /home/fresh/.cache; sed -i /github.com/d /etc/hosts 2>/dev/null || \
                  { grep -v github.com /etc/hosts > /tmp/hosts; cat /tmp/hosts > /etc/hosts; }";
    for blocked in [false, true] {
        in_host(forget);
        if blocked {
            // The host can't reach GitHub: the phone downloads instead.
            in_host("echo 127.0.0.9 github.com >> /etc/hosts");
        }
        let p = phone("fresh");
        let v = p.connect();
        let Phase::NeedsDaemon { problem: DaemonProblem::NotInstalled, size: Some(size), .. } = v.phase else { panic!("{:?}", v.phase) };
        assert!(size > 1_000_000);
        let start = Instant::now();
        p.app.install_daemon(p.host.clone(), false);
        // On the login that's there: the password isn't saved, and nobody wants to type it twice.
        let done = p.os.wait_for(Duration::from_secs(120), || {
            assert!(p.app.questions().is_empty(), "asks again");
            let v = p.view();
            (!matches!(v.phase, Phase::Connecting | Phase::Installing { .. })).then_some(v)
        });
        let v = done.expect("installing takes too long");
        assert_eq!(v.phase, Phase::Connected);
        println!("installed (blocked: {blocked}) in {:?}", start.elapsed());
        assert_eq!(v.daemon_version.as_deref(), Some(DAEMON_VERSION));
        assert_eq!(p.dir.path().join("app/goattyd").exists(), blocked, "who downloaded it");
        let mut s = p.open(None, SIZE);
        s.run("echo $((6 * 7))");
        s.until("42");
        p.app.close_pane(s.pane.id(), true).unwrap();
    }
    in_host(forget);
}

/// Somebody changes goattyd on the computer while the phone is connected.
#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_goattyd_that_is_gone_is_told_and_comes_back() {
    if !can_install() {
        eprintln!("skipped: this version of goattyd isn't released");
        return;
    }
    let _upset = Upset(HOST.write());
    const FORGET: &str = "pkill -u fresh goattyd; sleep 0.3; rm -rf /home/fresh/.local /home/fresh/.cache";
    const BIN: &str = "/home/fresh/.local/share/goatty/bin";
    let gone = format!("mv {BIN} {BIN}.kept && pkill -u fresh goattyd; true");
    in_host(FORGET);
    let p = phone("fresh");
    assert!(matches!(p.connect().phase, Phase::NeedsDaemon { .. }));
    p.app.install_daemon(p.host.clone(), false);
    let until = |what: &str, f: &dyn Fn(&Phase) -> bool| {
        let done = p.os.wait_for(Duration::from_secs(90), || f(&p.view().phase).then_some(()));
        done.unwrap_or_else(|| panic!("{what}: {:?}", p.view().phase));
    };
    let missing = |p: &Phase| matches!(p, Phase::NeedsDaemon { problem: DaemonProblem::NotInstalled, size: Some(_), .. });

    until("installed", &|p| *p == Phase::Connected);
    in_host(&gone);
    until("it's gone", &missing);
    // Put right over there: nothing to do here.
    in_host(&format!("mv {BIN}.kept {BIN}"));
    until("it's back", &|p| *p == Phase::Connected);

    in_host(&gone);
    until("it's gone again", &missing);
    p.app.install_daemon(p.host.clone(), false);
    until("installed from here", &|p| *p == Phase::Connected);
    let mut s = p.open(None, SIZE);
    s.run("echo $((6 * 7))");
    s.until("42");
    p.app.close_pane(s.pane.id(), true).unwrap();
    in_host(FORGET);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_new_host_key_stops_the_login() {
    let _upset = Upset(HOST.write());
    let p = phone("dev");
    p.connect();
    p.app.disconnect(p.host.clone());
    testhost("rotate-keys");
    std::thread::sleep(Duration::from_millis(500));
    let v = p.connect();
    assert!(matches!(v.phase, Phase::Failed { kind: FailureKind::HostKeyChanged, .. }), "{:?}", v.phase);
    p.app.forget_host_key(p.host.clone()).unwrap();
    assert_eq!(p.connect().phase, Phase::Connected);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn two_phones_share_a_session() {
    let _host = quiet();
    let (a, b) = (phone("dev"), phone("dev"));
    a.connect();
    b.connect();
    let mut first = a.open(None, CellSize { cols: 100, rows: 30, ..SIZE });
    first.run("echo from the first");
    first.until("from the first");
    let session = first.pane.view().session;
    let mut second = b.open(Some(session), SIZE);
    second.until("from the first");
    let v = second.pane.view();
    assert!(v.watching && v.cols == 100, "{v:?}");
    // Typing takes the size, …
    second.run("echo $COLUMNS wide");
    second.until("60 wide");
    assert!(!second.pane.view().watching);
    let watches = a.os.wait_for(Duration::from_secs(5), || first.pane.view().watching.then_some(()));
    assert!(watches.is_some());
    assert_eq!(first.pane.view().cols, 60);
    assert!(a.os.take_events().iter().any(|(_, e)| *e == PaneEvent::Watching));
    // … and a tap on "Fit to phone" takes it back.
    first.pane.claim_size();
    let back = a.os.wait_for(Duration::from_secs(5), || (first.pane.view().cols == 100).then_some(()));
    assert!(back.is_some());
    a.app.close_pane(first.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn history_selection_and_commands() {
    let _host = quiet();
    let p = phone("dev");
    p.connect();
    let mut s = p.open(None, SIZE);
    s.run("seq 1 3000; echo https://example.com/x");
    s.until("https://example.com/x");
    // The next prompt moves everything up once more.
    s.until("❯");
    assert_eq!(s.pane.scroll_at(5, CellPos { col: 0, row: 0 }, Default::default()), Scrolled::History { at_end: false });
    s.pane.scroll_to(2000);
    let old = p.os.wait_for(Duration::from_secs(5), || s.draw().text.iter().any(|l| l == "1000").then_some(()));
    assert!(old.is_some(), "{}", s.draw().text.join("\n"));
    s.pane.scroll_to_bottom();

    let row = s.draw().text.iter().position(|l| l == "https://example.com/x").unwrap() as i32;
    let at = CellPos { col: 12, row };
    assert!(s.pane.link_at(at).is_some());
    assert!(!s.pane.link_marks(at).is_empty());
    s.pane.select(at, Granularity::Line);
    assert_eq!(s.pane.selection_text().unwrap().trim_end(), "https://example.com/x");
    let grown = s.pane.select_range(CellPos { col: 3, row }, CellPos { col: 0, row: row - 1 }).unwrap();
    assert_eq!((grown.start.row, grown.end.row), (row - 1, row));
    assert_eq!(s.pane.selection_text().as_deref(), Some("3000\nhttp"));
    s.pane.clear_selection();
    println!("jump: {:?}", s.pane.jump_prompt(true));
    assert_ne!(s.pane.jump_prompt(true), Jumped::NoPrompts, "goatty's shell integration marks them");

    s.run("printf '\\033[?1000h\\033[?1006h'; cat -v");
    p.os.wait_for(Duration::from_secs(5), || s.pane.view().uses_mouse.then_some(())).unwrap();
    assert_eq!(s.pane.scroll_at(1, CellPos { col: 4, row: 2 }, Default::default()), Scrolled::Program);
    p.app.close_pane(s.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn files_can_be_opened_from_paths() {
    let _host = quiet();
    let p = phone("dev");
    p.connect();
    let mut s = p.open(None, SIZE);
    s.run("echo hello > /tmp/gm-note.txt; echo /tmp/gm-note.txt");
    s.until("/tmp/gm-note.txt");
    let row = s.draw().text.iter().position(|l| l == "/tmp/gm-note.txt").unwrap() as i32;
    let found = p.os.wait_for(Duration::from_secs(5), || s.pane.link_at(CellPos { col: 6, row }));
    println!("{found:?}");
    assert!(found.is_some());
    let copy = s.pane.download("/tmp/gm-note.txt".into()).unwrap();
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "hello\n");
    p.app.close_pane(s.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn programs_and_the_clipboard() {
    let _host = quiet();
    let p = phone("dev");
    p.connect();
    let mut s = p.open(None, SIZE);
    let copies = |s: &Screen<'_>| {
        // "from afar"
        s.run("printf '\\033]52;c;ZnJvbSBhZmFy\\007'");
        p.os.wait_for(Duration::from_secs(5), || p.os.take_events().into_iter().map(|(_, e)| e).find(|e| !matches!(e, PaneEvent::Watching)))
    };
    assert_eq!(copies(&s), Some(PaneEvent::Copy { text: "from afar".into(), notify: true }));
    let set = |c| p.app.set_settings(Settings { program_clipboard: c, ..p.app.settings() }).unwrap();
    set(ProgramClipboard::Quiet);
    assert_eq!(copies(&s), Some(PaneEvent::Copy { text: "from afar".into(), notify: false }));
    set(ProgramClipboard::Deny);
    assert_eq!(copies(&s), Some(PaneEvent::CopyDenied));
    // Nobody gets to read it.
    set(ProgramClipboard::Notify);
    s.run("bash -c 'printf \"\\033]52;c;?\\007\"; read -rs -t 1 -n 1 x; echo \"answer:[$x]\"'");
    s.until("answer:[]");
    p.app.close_pane(s.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn programs_learn_the_colors_and_get_their_keys() {
    let _host = quiet();
    let p = phone("dev");
    p.connect();
    let mut s = p.open(None, SIZE);
    let mut background = |light: bool| {
        let theme = p.app.themes().into_iter().find(|t| t.dark != light).unwrap().id;
        p.app.set_settings(Settings { theme, ..p.app.settings() }).unwrap();
        s.run(&format!(
            "clear; bash -c 'printf \"\\033]11;?\\007\"; IFS= read -rs -t 3 -d $(printf \"\\007\") x; echo; echo \"light {light} $x\" | cat -v'"
        ));
        let line = p.os.wait_for(Duration::from_secs(5), || {
            s.draw().text.iter().find_map(|l| Some(l.strip_prefix(&format!("light {light} "))?.split_once("]11;rgb:")?.1.to_string()))
        });
        let line = line.unwrap_or_else(|| panic!("no answer in\n{}", s.draw().text.join("\n")));
        u8::from_str_radix(&line[..2], 16).unwrap()
    };
    let (dark, light) = (background(false), background(true));
    assert!(dark < 0x60 && light > 0xa0, "{dark:x} {light:x}");

    // The kitty protocol tells Ctrl+I from Tab.
    s.run("printf '\\033[>1u'; echo ready; cat -v");
    s.until("ready");
    s.pane.bar(KeyAction::Key { key: "ctrl-i".into() }, false);
    s.until("^[[105;5u");
    p.app.close_pane(s.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn the_command_line_is_edited_by_the_shell() {
    let _host = quiet();
    let p = phone("dev");
    p.connect();
    let mut s = p.open(None, SIZE);
    p.os.wait_for(Duration::from_secs(10), || s.pane.view().line_editing.then_some(())).expect("goatty's shell at its prompt");
    s.pane.text(0, "echo not-yet".into());
    s.until("❯ echo not-yet");
    assert!(s.pane.line_edit(LineAction::Report));
    let told = p.os.wait_for(Duration::from_secs(5), || {
        p.os.take_events().into_iter().find_map(|(_, e)| if let PaneEvent::CommandLine { text } = e { Some(text) } else { None })
    });
    assert_eq!(told.as_deref(), Some("echo not-yet"));
    assert!(s.pane.line_edit(LineAction::ToggleSudo));
    s.until("❯ sudo echo not-yet");
    assert!(s.pane.line_edit(LineAction::Clear));
    s.until("❯");
    s.run("seq 1 100; echo end");
    s.until("end");
    p.os.wait_for(Duration::from_secs(10), || s.pane.view().line_editing.then_some(())).unwrap();
    s.pane.text(0, "kept".into());
    s.until("❯ kept");
    assert!(s.pane.line_edit(LineAction::ClearScreen));
    let cleared = p.os.wait_for(Duration::from_secs(5), || {
        let text = &s.draw().text;
        (text.iter().any(|l| l == "❯ kept") && !text.iter().any(|l| l == "end")).then_some(())
    });
    assert!(cleared.is_some(), "{}", s.draw().text.join("\n"));
    s.pane.line_edit(LineAction::ClearAll);
    s.until("❯");
    p.app.close_pane(s.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn typing_is_shown_before_the_echo() {
    let upset = Upset(HOST.write());
    let p = phone("dev");
    p.connect();
    let mut s = p.open(None, SIZE);
    testhost("slow");
    s.run("true");
    p.os.wait_for(Duration::from_secs(20), || p.view().rtt_ms.filter(|&ms| ms > 80)).expect("a slow line is noticed");
    let shows = |s: &mut Screen<'_>, what: &str, limit: u64| {
        let end = Instant::now() + Duration::from_millis(limit);
        while Instant::now() < end {
            if s.draw().text.iter().any(|l| l.contains(what)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    };
    // The first echo tells it that the shell echoes at all.
    s.pane.text(0, "echo a".into());
    assert!(shows(&mut s, "❯ echo a", 5_000));
    std::thread::sleep(Duration::from_millis(500));
    let start = Instant::now();
    s.pane.text(0, "bcd".into());
    assert!(shows(&mut s, "❯ echo abcd", 90), "before a round trip of 120 ms");
    println!("shown after {:?}", start.elapsed());
    s.pane.bar(KeyAction::Key { key: "enter".into() }, false);
    assert!(shows(&mut s, "abcd", 5_000));

    s.run("bash -c 'read -rsp password: x; echo; echo \"length ${#x}\"'");
    assert!(shows(&mut s, "password:", 5_000));
    std::thread::sleep(Duration::from_millis(500));
    for c in "hunter".chars() {
        s.pane.text(0, c.into());
        assert!(!shows(&mut s, "password:h", 150), "a password on screen");
    }
    s.pane.bar(KeyAction::Key { key: "enter".into() }, false);
    assert!(shows(&mut s, "length 6", 5_000));
    drop(upset);
    p.app.close_pane(s.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_frame_in_the_making_stays_hidden() {
    let _host = quiet();
    let p = phone("dev");
    p.connect();
    let mut s = p.open(None, SIZE);
    s.run("clear; for i in 1 2 3 4 5; do printf '\\033[?2026h\\033[2J\\033[H'; echo top $i; sleep 0.05; echo bottom $i; printf '\\033[?2026l'; sleep 0.05; done; sleep 1");
    let (mut seen, end) = (0, Instant::now() + Duration::from_secs(5));
    while Instant::now() < end && seen < 5 {
        std::thread::sleep(Duration::from_millis(1));
        // Like the view: only when it's told to.
        if !p.os.take_dirty(s.pane.id()) {
            continue;
        }
        let text = &s.draw().text;
        if let Some(i) = text[0].strip_prefix("top ") {
            assert_eq!(text[1], format!("bottom {i}"), "half a frame");
            seen = i.parse().unwrap();
        }
    }
    assert_eq!(seen, 5);
    // One that's never finished shows up all the same.
    s.run("clear; echo ready; printf '\\033[?2026h'; echo half; sleep 3");
    s.until("ready");
    let start = Instant::now();
    while !s.draw().text.iter().any(|l| l == "half") {
        assert!(start.elapsed() < Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(5));
    }
    p.app.close_pane(s.pane.id(), true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_flood_does_not_clog_a_narrow_line() {
    let upset = Upset(HOST.write());
    let p = phone("dev");
    p.connect();
    let mut s = p.open(None, SIZE);
    s.until("❯");
    testhost("narrow");
    // 23 MB: three minutes at this speed, if all of it had to come.
    s.run("seq 1 3000000; echo flood is over");
    let start = Instant::now();
    s.until_within("flood is over", Duration::from_secs(40));
    println!("over after {:?}", start.elapsed());
    let start = Instant::now();
    s.run("echo still here");
    s.until("still here");
    println!("an answer after {:?}", start.elapsed());
    drop(upset);
    p.app.close_pane(s.pane.id(), true).unwrap();
}
