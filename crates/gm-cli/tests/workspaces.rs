//! Workspaces against a real goattyd, with several clients at once
//! (testhost/run.sh up):
//!
//!     cargo test -p gm-cli --test workspaces -- --include-ignored

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::*;
use gm_cli::Desktop;
use goatty_mobile_core::app::{Shown, Target};
use goatty_mobile_core::conn::Phase;
use goatty_mobile_core::hosts::{Host, Way};
use goatty_mobile_core::network::NetworkState;
use goatty_mobile_core::pane::{CellSize, ProgramState, WaitsFor};
use goatty_mobile_core::settings::{DataSaver, NotifyRule};
use goatty_mobile_core::tailnet::TailnetWay;
use goatty_mobile_core::workspace::act::{Side, WorkspaceAction as A};
use goatty_mobile_core::workspace::view::{TabView, WorkspaceView};
use goatty_mobile_core::{NoticeKind, Pane};

const SOON: Duration = Duration::from_secs(10);

/// Ends the threads that watch it, also when the test fails.
struct Stop<'a>(&'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Phone {
    fn wait<T>(&self, what: &str, f: impl FnMut() -> Option<T>) -> T {
        self.os.wait_for(SOON, f).unwrap_or_else(|| panic!("{what}: {:#?}\nopening {:?}", self.app.workspace(), self.app.opening()))
    }

    /// The open workspace, once it's as wanted.
    fn workspace(&self, what: &str, want: impl Fn(&WorkspaceView) -> bool) -> WorkspaceView {
        self.wait(what, || self.app.workspace().filter(|w| want(w)))
    }

    /// Open a workspace of its own, so that tests don't meet.
    fn new_workspace(&self, name: &str) -> WorkspaceView {
        self.app.set_area(SIZE, false);
        assert_eq!(self.connect().phase, Phase::Connected);
        self.app.open(Target::NewWorkspace { host: self.host.clone(), name: Some(name.into()) }).unwrap();
        self.workspace("a new workspace", |w| w.tabs.len() == 1 && w.saved && attached(&w.tabs[0]))
    }

    fn join(&self, w: &WorkspaceView) -> WorkspaceView {
        self.app.set_area(SIZE, false);
        assert_eq!(self.connect().phase, Phase::Connected);
        self.wait("it's listed", || self.app.start_view().workspaces.iter().any(|c| c.uid == w.uid).then_some(()));
        self.app.open(Target::Workspace { uid: w.uid.clone(), tab: None }).unwrap();
        self.workspace("joined", |v| v.uid == w.uid && v.hosts.iter().all(|h| h.joined) && v.tabs.iter().all(attached))
    }

    fn act(&self, action: A) {
        self.app.act(action).unwrap();
    }

    fn front(&self) -> TabView {
        let w = self.app.workspace().unwrap();
        w.tabs.into_iter().find(|t| Some(t.id) == w.active).unwrap()
    }

    fn screen(&self, session: u64) -> Screen<'_> {
        let pane = self.wait("the pane", || self.app.panes().into_iter().find(|p| p.session == session));
        self.show(self.app.pane(pane.id).unwrap())
    }

    fn show(&self, pane: std::sync::Arc<Pane>) -> Screen<'_> {
        Screen::of(self, pane)
    }
}

fn attached(t: &TabView) -> bool {
    t.panes.iter().all(|p| p.pane.is_some())
}

/// What everybody must agree on, a line per tab.
fn shape(w: &WorkspaceView) -> Vec<String> {
    let panes = |t: &TabView| {
        t.panes.iter().map(|p| format!(" {} {:.3}+{:.3} {}", p.session, p.area.x, p.area.width, p.floating)).collect::<String>()
    };
    w.tabs.iter().map(|t| format!("{} {:?}{}", t.id, t.name, panes(t))).collect()
}

fn agree(a: &Phone, b: &Phone, tabs: usize) {
    let both = || (a.app.workspace(), b.app.workspace());
    let agreed = a.os.wait_for(SOON, || {
        let (Some(x), Some(y)) = both() else { return None };
        (x.saved && y.saved && x.tabs.len() == tabs && shape(&x) == shape(&y)).then_some(())
    });
    if agreed.is_none() {
        let (x, y) = both();
        let said = |w: Option<WorkspaceView>| w.map(|w| (w.saved, w.active, shape(&w)));
        panic!("they don't agree: {:#?}\n{:#?}", said(x), said(y));
    }
}

fn end(p: &Phone) {
    if let Some(w) = p.app.workspace() {
        p.app.close_workspace(w.uid, true).unwrap();
    }
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn two_clients_edit_one_workspace_and_lose_nothing() {
    let _host = quiet();
    let (a, b) = (phone("dev"), phone("dev"));
    let w = a.new_workspace("both");
    let first = w.tabs[0].id;
    let joined = b.join(&w);
    assert_eq!(joined.name, "both");

    a.act(A::RenameTab { tab: Some(first), name: Some("server".into()) });
    b.workspace("the new name", |w| w.tabs[0].name.as_deref() == Some("server"));
    b.act(A::Split { side: Side::Right });
    a.workspace("the split", |w| w.tabs[0].panes.len() == 2);

    // Everything at once.
    std::thread::scope(|s| {
        for p in [&a, &b] {
            s.spawn(|| {
                for _ in 0..4 {
                    p.act(A::NewTab { host: None });
                }
            });
        }
        s.spawn(|| a.act(A::RenameTab { tab: Some(first), name: Some("renamed".into()) }));
        s.spawn(|| b.act(A::RotatePanes { back: false }));
    });
    agree(&a, &b, 9);
    let w = a.app.workspace().unwrap();
    assert_eq!((w.tabs[0].name.as_deref(), w.tabs[0].panes.len()), (Some("renamed"), 2));
    let sessions: std::collections::HashSet<u64> = w.tabs.iter().flat_map(|t| t.panes.iter().map(|p| p.session)).collect();
    assert_eq!(sessions.len(), 10);

    // One closes what the other moves.
    let (x, y) = (w.tabs[3].id, w.tabs[4].id);
    std::thread::scope(|s| {
        s.spawn(|| a.act(A::CloseTab { tab: Some(x) }));
        s.spawn(|| b.act(A::MoveTab { tab: Some(y), by: -3 }));
        s.spawn(|| b.act(A::DetachTab { tab: Some(first) }));
    });
    agree(&a, &b, 7);
    assert!(!a.app.workspace().unwrap().tabs.iter().any(|t| t.id == x));
    let v = b.workspace("detached", |w| w.detached.len() == 1);
    assert_eq!(v.detached[0].id, first);
    a.act(A::Reattach { tab: None });
    agree(&a, &b, 8);

    // The name of the whole, and its end.
    a.app.rename_workspace(w.uid.clone(), "ours".into()).unwrap();
    b.workspace("renamed", |w| w.name == "ours");
    end(&a);
    // The end of its shells may come before the news that it was closed.
    b.wait("closed for both", || b.app.workspace().is_none().then_some(()));
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn edits_survive_an_outage() {
    let _upset = Upset(HOST.write());
    let (a, b) = (phone("dev"), phone("dev"));
    for p in [&a, &b] {
        p.connect();
        p.app.save_host(p.view().host, Some(PASSWORD.into())).unwrap();
    }
    let w = a.new_workspace("outage");
    b.join(&w);
    testhost("outage");
    a.act(A::RenameTab { tab: None, name: Some("said in a tunnel".into()) });
    std::thread::sleep(Duration::from_secs(25));
    assert!(!a.app.workspace().unwrap().saved);
    testhost("ok");
    let seen = b.os.wait_for(Duration::from_secs(40), || {
        let (x, y) = (a.app.workspace()?, b.app.workspace()?);
        (x.saved && y.tabs[0].name.as_deref() == Some("said in a tunnel")).then_some(())
    });
    assert!(seen.is_some(), "{:#?}\n{:?}", b.app.workspace(), b.view().phase);
    end(&a);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn tabs_end_with_their_shells() {
    let _host = quiet();
    let p = phone("dev");
    let w = p.new_workspace("ends");
    let one = w.tabs[0].panes[0].session;
    p.act(A::NewTab { host: None });
    p.act(A::Split { side: Side::Down });
    let tab = p.workspace("both panes", |w| w.tabs.len() == 2 && w.tabs[1].panes.len() == 2 && attached(&w.tabs[1])).tabs[1].clone();
    // A good end closes the pane, …
    p.screen(tab.focused).run("exit");
    let left = p.workspace("one pane left", |w| w.tabs[1].panes.len() == 1).tabs[1].panes[0].session;
    // … a bad one leaves it with its code.
    p.screen(left).run("exit 3");
    let w = p.workspace("it says so", |w| w.tabs[1].panes[0].ended);
    assert_eq!(w.tabs[1].panes[0].exit_code, Some(3));
    p.act(A::ClosePane);
    let w = p.workspace("closed", |w| w.tabs.len() == 1);
    assert_eq!(w.active, Some(w.tabs[0].id));
    p.screen(one).run("exit");
    p.wait("nothing left", || p.app.workspace().is_none().then_some(()));
    p.wait("not on the start screen", || (!p.app.start_view().workspaces.iter().any(|c| c.uid == w.uid)).then_some(()));
    assert_eq!(p.app.resume(), None, "nowhere to go back to");
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn watching_does_not_resize_the_other_window() {
    let _host = quiet();
    let (desktop, p) = (phone("dev"), phone("dev"));
    let wide = CellSize { cols: 140, rows: 40, ..SIZE };
    let w = desktop.new_workspace("size");
    let session = w.tabs[0].panes[0].session;
    let mut there = desktop.screen(session);
    there.pane.resize(wide);
    there.run("echo $COLUMNS columns");
    there.until("140 columns");

    p.join(&w);
    p.app.set_visible(vec![Shown { host_id: p.host.clone(), session }]);
    let mut here = p.screen(session);
    here.until("140 columns");
    here.pane.resize(SIZE);
    p.act(A::NewTab { host: None });
    p.act(A::SelectIndex { index: 1 });
    // Other tabs don't take it either.
    p.act(A::NewTab { host: None });
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!((there.pane.view().cols, there.pane.view().watching), (140, false));
    // Asked to, it does.
    let here = p.screen(session);
    assert!(here.pane.view().watching);
    here.pane.claim_size();
    desktop.wait("the phone has it", || (there.pane.view().cols == SIZE.cols).then_some(()));
    // A detached tab is gone from both. Whoever has it back first may have the
    // size, and the other one knows.
    p.act(A::SelectIndex { index: 1 });
    assert_eq!(p.front().focused, session);
    p.act(A::DetachTab { tab: None });
    desktop.workspace("detached there too", |w| w.detached.len() == 1);
    p.act(A::Reattach { tab: None });
    let (there, here) = p.wait("they agree", || {
        let of = |q: &Phone| q.app.panes().into_iter().find(|p| p.session == session).and_then(|p| q.app.pane(p.id));
        let (there, here) = (of(&desktop)?, of(&p)?);
        let (a, b) = (there.view(), here.view());
        (a.cols == b.cols && a.watching != b.watching).then_some((there, here))
    });
    there.resize(wide);
    here.resize(SIZE);
    here.claim_size();
    desktop.wait("the phone has it again", || (there.view().cols == SIZE.cols && there.view().watching).then_some(()));
    // After half a minute in the background, it's the desktop's again.
    p.app.set_foreground(false);
    let back = desktop.os.wait_for(Duration::from_secs(75), || (there.view().cols == 140).then_some(()));
    assert!(back.is_some(), "{:?}", there.view());
    end(&desktop);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_restarted_app_goes_on_where_it_was() {
    let _host = quiet();
    let p = phone("dev");
    let w = p.new_workspace("resume");
    p.act(A::NewTab { host: None });
    let tab = p.front();
    p.app.set_foreground(false);
    std::thread::sleep(Duration::from_millis(200));
    let place = p.wait("it's remembered", || p.app.resume().filter(|r| r.tab == Some(tab.id)));
    assert_eq!((&place.uid, place.name.as_str()), (&w.uid, "resume"));

    let (app, os) = Desktop::app(p.dir.path().to_path_buf()).unwrap();
    let again = Phone { app, os, host: p.host.clone(), dir: tempfile::tempdir().unwrap() };
    assert_eq!(again.app.resume(), Some(place.clone()));
    again.app.open(Target::Workspace { uid: place.uid, tab: place.tab }).unwrap();
    // The tabs are there before anything is connected.
    let v = again.app.workspace().unwrap();
    assert_eq!((v.tabs.len(), v.active, v.hosts[0].joined), (2, Some(tab.id), false));
    again.settle(SOON);
    again.workspace("joined", |w| w.hosts[0].joined && w.tabs.iter().all(attached));
    again.screen(tab.focused).run("echo back");
    again.screen(tab.focused).until("back");

    // Gone in the meantime: the app says so, and shows the start screen.
    again.app.leave_workspace();
    p.app.set_foreground(true);
    end(&p);
    again.app.open(Target::Workspace { uid: w.uid, tab: None }).ok();
    again.wait("no workspace", || again.app.workspace().is_none().then_some(()));
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn it_rests_in_the_background_and_comes_back() {
    let _host = quiet();
    let p = phone("dev");
    let w = p.new_workspace("rest");
    let tab = p.front();
    p.app.set_foreground(false);
    p.app.rest();
    p.wait("nothing is connected", || p.app.hosts().iter().all(|h| h.phase == Phase::Idle).then_some(()));
    let v = p.app.workspace().unwrap();
    assert_eq!((v.uid, v.tabs.len(), v.hosts[0].joined), (w.uid, 1, false));
    // Nothing brings it back but the user.
    p.app.set_network(NetworkState { online: true, metered: true, cellular: true }, true);
    std::thread::sleep(Duration::from_secs(2));
    assert!(p.app.hosts().iter().all(|h| h.phase == Phase::Idle));

    p.app.set_foreground(true);
    p.settle(SOON);
    p.workspace("joined again", |w| w.hosts[0].joined && w.tabs.iter().all(attached));
    p.screen(tab.focused).run("echo awake");
    p.screen(tab.focused).until("awake");
    end(&p);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_workspace_spans_two_hosts() {
    let _host = quiet();
    let p = phone("dev");
    let w = p.new_workspace("two hosts");
    let other = p.app.save_host(host("second"), None).unwrap();
    p.app.open(Target::AddHost { host: other.clone() }).unwrap();
    p.wait("connected", || {
        gm_cli::answer_all(&p.app, PASSWORD);
        p.app.workspace().filter(|w| w.hosts.iter().all(|h| h.joined && h.tabs == 1) && w.hosts.len() == 2 && w.saved)
    });
    assert_eq!(p.front().host_id, other);
    let card = p.wait("one card", || p.app.start_view().workspaces.into_iter().find(|c| c.uid == w.uid && c.hosts.len() == 2));
    assert_eq!(card.tabs, 2);

    // Another phone that knows both, and only opens the first.
    let q = phone("dev");
    q.join(&w);
    q.app.save_host(host("second"), None).unwrap();
    let v = q.workspace("it tells about the other", |w| w.elsewhere.len() == 1);
    assert!(v.elsewhere[0].host_id.is_some(), "{v:#?}");

    // Neither password is saved. Whoever goes to a tab on the first host is
    // asked for that one only.
    p.act(A::StepHost { by: 1 });
    let tab = p.front();
    assert_eq!(tab.host_id, p.host);
    let (app, os) = Desktop::app(p.dir.path().to_path_buf()).unwrap();
    let again = Phone { app, os, host: p.host.clone(), dir: tempfile::tempdir().unwrap() };
    again.app.open(Target::Workspace { uid: w.uid.clone(), tab: Some(tab.id) }).unwrap();
    let only_first = || assert!(again.app.questions().iter().all(|q| q.host_id == p.host), "{:?}", again.app.questions());
    again.wait("the first is joined", || {
        only_first();
        gm_cli::answer_all(&again.app, PASSWORD);
        again.app.workspace().filter(|w| w.hosts.iter().any(|h| h.host_id == p.host && h.joined))
    });
    let phase = || again.app.hosts().into_iter().find(|h| h.host.id == other).unwrap().phase;
    again.wait("the other one is let be", || {
        only_first();
        (phase() == Phase::Idle).then_some(())
    });
    again.app.connect(other.clone());
    again.wait("now it asks", || {
        gm_cli::answer_all(&again.app, PASSWORD);
        again.app.workspace().filter(|w| w.hosts.iter().all(|h| h.joined))
    });
    again.app.leave_workspace();
    drop(again);

    p.act(A::CloseTab { tab: None });
    p.workspace("one host left", |w| w.hosts.len() == 1 && w.hosts[0].host_id == other);
    end(&p);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn every_host_has_its_own_main() {
    let _upset = Upset(HOST.write());
    // What other tests left there: only a new goattyd surely has a Main.
    in_host("for u in dev second; do su $u -c '~/.local/bin/goattyd stop --force; rm -rf ~/.local/state/goatty/sessions'; done");
    let p = phone("dev");
    p.app.set_area(SIZE, false);
    assert_eq!(p.connect().phase, Phase::Connected);
    let other = p.app.save_host(host("second"), None).unwrap();
    p.app.connect(other.clone());
    let main = |id: &str| p.app.start_view().workspaces.into_iter().find(|w| w.name == "Main" && w.hosts.iter().any(|h| h.host_id == id));
    p.wait("both connected", || {
        gm_cli::answer_all(&p.app, PASSWORD);
        p.app.hosts().iter().all(|h| h.phase == Phase::Connected && h.sessions_at.is_some()).then_some(())
    });
    for id in [&p.host, &other] {
        if let Some(w) = main(id) {
            p.app.close_workspace(w.uid, true).unwrap();
        }
    }
    p.wait("nothing in them", || (main(&p.host).is_none() && main(&other).is_none()).then_some(()));
    // Nothing may come and go, whatever the other host has.
    let steady = |what: &str, hosts: &[&String]| {
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < until {
            let w = p.app.workspace().unwrap();
            assert_eq!(w.hosts.iter().map(|h| &h.host_id).collect::<Vec<_>>(), hosts, "{what}");
            assert!(w.elsewhere.is_empty(), "{what}: {w:#?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let shell = |host: &String| {
        p.app.open(Target::Shell { host: host.clone(), cwd: None }).unwrap();
        p.workspace("a shell", |w| w.saved && w.tabs.len() == 1 && w.tabs[0].host_id == *host && attached(&w.tabs[0]))
    };
    let here = shell(&p.host);
    steady("the other Main is empty", &[&p.host]);

    let there = shell(&other);
    assert_ne!(here.uid, there.uid);
    p.wait("a card each", || (main(&p.host)?.uid != main(&other)?.uid).then_some(()));
    p.app.open(Target::Workspace { uid: here.uid.clone(), tab: None }).unwrap();
    p.workspace("back", |w| w.uid == here.uid && w.hosts[0].joined);
    steady("the other Main has a tab of its own", &[&p.host]);

    // Brought in, it belongs to this one until its last tab there is closed.
    p.app.open(Target::AddHost { host: other.clone() }).unwrap();
    p.workspace("both", |w| w.saved && w.hosts.len() == 2 && w.tabs.len() == 3 && w.tabs.iter().all(attached));
    p.wait("one card", || (main(&p.host)?.uid == main(&other)?.uid).then_some(()));
    steady("shared", &[&p.host, &other]);
    for _ in 0..2 {
        let w = p.app.workspace().unwrap();
        let tab = w.tabs.iter().find(|t| t.host_id == other).unwrap().id;
        p.act(A::CloseTab { tab: Some(tab) });
        p.workspace("closed", |v| v.saved && v.tabs.len() == w.tabs.len() - 1);
    }
    p.workspace("one host left", |w| w.hosts.len() == 1);
    steady("the other one is over", &[&p.host]);
    p.app.leave_workspace();
    p.app.open(Target::Workspace { uid: here.uid, tab: None }).unwrap();
    p.workspace("again", |w| w.hosts[0].joined);
    steady("and stays so", &[&p.host]);
    end(&p);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn agents_tell_when_they_wait() {
    let _host = quiet();
    let p = phone("dev");
    let w = p.new_workspace("agents");
    let session = w.tabs[0].panes[0].session;
    p.act(A::NewTab { host: None });
    let front = p.front().focused;
    p.app.set_visible(vec![Shown { host_id: p.host.clone(), session: front }]);
    let mut settings = p.app.settings();
    settings.notify_in_app = NotifyRule::Background;
    p.app.set_settings(settings).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    let s = p.screen(session);
    s.run("printf '\\033]7501;state=blocked:kind=permission:app=claude-code:title=UnVuIHRlc3Rz\\007'; sleep 2; printf '\\033]7501;state=working:app=claude-code\\007'");
    let n = p.wait("a notice", || p.os.notices.lock().first().cloned());
    assert_eq!((n.kind, n.title.as_str(), n.tab), (NoticeKind::Waiting, "Claude Code needs your permission", Some(w.tabs[0].id)));
    assert!(n.in_app && !n.system && n.body == "Run tests", "{n:?}");
    let v = p.workspace("on the tab", |w| w.tabs[0].report.as_ref().is_some_and(|r| r.state == ProgramState::Blocked));
    assert_eq!(v.tabs[0].report.as_ref().unwrap().waits_for, Some(WaitsFor::Permission));
    assert_eq!(p.app.start_view().agents.first().map(|a| a.session), Some(session));
    p.wait("somebody answered", || p.os.notices.lock().is_empty().then_some(()));
    assert_eq!(p.app.recent_notices().len(), 1);

    // In the background, it's one of the system's.
    p.app.set_foreground(false);
    s.run("printf '\\033]7501;state=done:app=claude-code\\007'");
    let n = p.wait("a notice", || p.os.notices.lock().first().cloned());
    assert!(n.system && n.kind == NoticeKind::Done);
    p.app.set_foreground(true);
    p.app.set_visible(vec![Shown { host_id: p.host.clone(), session }]);
    p.wait("seen", || p.os.notices.lock().is_empty().then_some(()));
    end(&p);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn the_data_saver_attaches_only_what_is_seen() {
    let _host = quiet();
    let p = phone("dev");
    let mut settings = p.app.settings();
    settings.data_saver = DataSaver::On;
    p.app.set_settings(settings).unwrap();
    let w = p.new_workspace("saver");
    let one = w.tabs[0].panes[0].session;
    let shown = |session| vec![Shown { host_id: p.host.clone(), session }];
    p.app.set_visible(shown(one));
    p.act(A::NewTab { host: None });
    let two = p.front().focused;
    p.app.set_visible(shown(two));
    p.act(A::NewTab { host: None });
    let three = p.front().focused;
    p.app.set_visible(shown(three));
    // A while after leaving the screen, the others are let go.
    let limit = Duration::from_secs(30);
    let attached = || p.app.panes().iter().map(|p| p.session).collect::<Vec<_>>();
    p.os.wait_for(limit, || (attached() == [three]).then_some(())).unwrap_or_else(|| panic!("{:?} attached, not only {three}", attached()));
    let v = p.app.workspace().unwrap();
    assert!(v.tabs.len() == 3 && !v.tabs[0].panes[0].title.is_empty(), "{v:#?}");
    p.act(A::SelectTab { tab: w.tabs[0].id });
    p.app.set_visible(shown(one));
    p.screen(one).run("echo here");
    p.screen(one).until("here");
    assert!(p.app.data_use(p.host.clone()).received > 1000);
    end(&p);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_new_workspace_has_one_shell() {
    let _host = quiet();
    let p = phone("dev");
    p.connect();
    // Lists that arrive while a workspace is joined are another reason to go on.
    let done = AtomicBool::new(false);
    let made: Vec<_> = std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    p.app.refresh(p.host.clone());
                }
            });
        }
        let _stop = Stop(&done);
        (0..12).map(|i| p.new_workspace(&format!("one {i}")).uid).collect()
    });
    std::thread::sleep(Duration::from_secs(1));
    p.app.refresh(p.host.clone());
    let cards = p.app.start_view().workspaces;
    let tabs: Vec<_> = made.iter().map(|uid| cards.iter().find(|c| c.uid == *uid).map(|c| c.tabs)).collect();
    for uid in made {
        p.app.close_workspace(uid, true).unwrap();
    }
    assert!(tabs.iter().all(|t| *t == Some(1)), "{tabs:?}");
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_shell_opens_right_after_all_others_died() {
    let _upset = Upset(HOST.write());
    let p = phone("dev");
    for pause in [0, 5, 10, 15, 20, 30, 50, 80, 120, 200, 400, 1000] {
        p.new_workspace("dies");
        p.act(A::NewTab { host: None });
        p.workspace("two tabs", |w| w.tabs.len() == 2 && w.saved);
        p.app.leave_workspace();
        std::thread::sleep(Duration::from_millis(300));
        in_host("pkill -9 -u dev zsh");
        std::thread::sleep(Duration::from_millis(pause));
        p.app.open(Target::Shell { host: p.host.clone(), cwd: None }).unwrap();
        p.wait("arrived", || p.app.opening().is_none().then_some(()));
        std::thread::sleep(Duration::from_millis(300));
        let w = p.workspace("a live shell", |w| w.tabs.iter().any(|t| Some(t.id) == w.active && attached(t)));
        let session = w.tabs.iter().find(|t| Some(t.id) == w.active).unwrap().focused;
        p.screen(session).run("echo alive");
        p.screen(session).until("alive");
        end(&p);
    }
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_shell_opens_though_its_workspace_was_closed_meanwhile() {
    let _upset = Upset(HOST.write());
    let (p, other) = (phone("dev"), phone("dev"));
    p.app.save_host(p.view().host, Some(PASSWORD.into())).unwrap();
    let w = p.new_workspace("closed elsewhere");
    p.app.leave_workspace();
    p.wait("listed", || p.app.start_view().workspaces.iter().any(|c| c.uid == w.uid).then_some(()));
    p.app.disconnect(p.host.clone());
    // goattyd keeps the last one, so there's another.
    other.new_workspace("stays");
    other.app.close_workspace(w.uid.clone(), true).unwrap();

    p.app.open(Target::Shell { host: p.host.clone(), cwd: None }).unwrap();
    p.workspace("a shell somewhere else", |v| v.uid != w.uid && v.tabs.iter().any(|t| Some(t.id) == v.active && attached(t)));
    p.wait("arrived", || p.app.opening().is_none().then_some(()));
    let session = p.front().focused;
    p.screen(session).run("echo $((40 + 2)) here");
    p.screen(session).until("42 here");
    end(&p);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_workspace_without_goattyd() {
    let _host = quiet();
    let p = phone("dev");
    p.app.save_host(Host { way: Way::Shell, ..p.view().host }, Some(PASSWORD.into())).unwrap();
    let w = p.new_workspace("plain");
    p.act(A::NewTab { host: None });
    p.act(A::Split { side: Side::Right });
    let v =
        p.workspace("two tabs, one split", |w| w.tabs.len() == 2 && w.saved && w.tabs[1].panes.len() == 2 && w.tabs.iter().all(attached));
    let session = v.tabs[0].panes[0].session;
    let mut s = p.screen(session);
    s.run("echo $((40 + 2)) of data");
    s.until("42 of data");
    assert!(p.app.data_use(p.host.clone()).received > 10);

    // Its shells would end with the link, so it isn't let go.
    p.app.set_foreground(false);
    p.app.rest();
    std::thread::sleep(Duration::from_secs(1));
    p.app.set_foreground(true);
    p.app.set_network(NetworkState { online: true, metered: false, cellular: false }, true);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(p.view().phase, Phase::Connected);
    s.run("echo still $((40 + 3))");
    s.until("still 43");
    assert_eq!(p.app.workspace().unwrap().uid, w.uid);

    // The login ends, and with it everything that ran in it.
    s.run("kill -9 $PPID");
    p.wait("it's closed", || p.app.workspace().is_none().then_some(()));
    assert_eq!(p.app.take_note().as_deref(), Some("Shells on dev were cut off."));
    p.settle(SOON);
    p.wait("nothing to go back to", || p.app.start_view().workspaces.is_empty().then_some(()));
    p.new_workspace("after");
    end(&p);
}

#[test]
#[ignore = "needs testhost/run.sh up, in a tailnet"]
fn a_workspace_over_tailscale() {
    let _host = quiet();
    if std::env::var("TESTHOST_TAILNET").is_err() {
        return;
    }
    let mut p = phone("dev");
    p.app.save_host(p.view().host, Some(PASSWORD.into())).unwrap();
    assert_eq!(p.connect().phase, Phase::Connected);
    let ssh = p.host.clone();
    p.host = p.app.pair_over_ssh(ssh.clone()).unwrap();
    let w = p.new_workspace("tunnel");
    let tab = p.front();
    p.screen(tab.focused).run("echo $((40 + 2))");
    p.screen(tab.focused).until("42");

    // Both ways lead to the same goattyd: nothing is there twice.
    let alone = |way: &str| p.workspace(way, |w| w.hosts.len() == 1 && w.hosts[0].host_id == way && w.hosts[0].joined && w.tabs.len() == 1);
    p.app.refresh(ssh.clone());
    std::thread::sleep(Duration::from_secs(1));
    alone(&p.host);
    let card = p.app.start_view().workspaces.into_iter().find(|c| c.uid == w.uid).unwrap();
    assert_eq!((card.tabs, card.hosts.len()), (1, 1), "{card:?}");
    let v = p.app.start_view();
    assert!(v.running.iter().all(|r| r.host_id == v.running[0].host_id), "{:?}", v.running);
    // Going there the other way finds the same tab.
    p.app.open(Target::Session { host: ssh.clone(), session: tab.focused }).unwrap();
    p.wait("arrived", || p.app.opening().is_none().then_some(()));
    alone(&p.host);

    // When one way is gone, the other takes over.
    *p.os.tailnet.lock() = TailnetWay::Off;
    p.app.drop_link(p.host.clone());
    alone(&ssh);
    p.workspace("attached again", |w| w.tabs.iter().all(attached));
    p.screen(tab.focused).run("echo over the other way");
    p.screen(tab.focused).until("over the other way");
    *p.os.tailnet.lock() = TailnetWay::Through { network: 0 };

    p.app.set_foreground(false);
    p.app.rest();
    p.wait("nothing is connected", || p.app.hosts().iter().all(|h| h.phase == Phase::Idle).then_some(()));
    p.app.set_foreground(true);
    p.workspace("joined again", |w| w.hosts.len() == 1 && w.hosts[0].joined && w.tabs.iter().all(attached));
    p.screen(tab.focused).run("echo awake");
    p.screen(tab.focused).until("awake");

    end(&p);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn what_a_new_shell_prints_is_seen() {
    let _host = quiet();
    let p = phone("dev");
    p.app.save_host(Host { way: Way::Shell, ..p.view().host }, Some(PASSWORD.into())).unwrap();
    p.new_workspace("first words");
    let over = AtomicBool::new(false);
    std::thread::scope(|s| {
        // The app looks what's missing whenever anything happens.
        let busy: Vec<_> = (0..3)
            .map(|_| {
                s.spawn(|| {
                    while !over.load(Ordering::Relaxed) {
                        p.app.set_area(SIZE, false);
                        p.app.set_visible(vec![]);
                    }
                })
            })
            .collect();
        let stop = Stop(&over);
        for n in 2..=12 {
            p.act(A::NewTab { host: None });
            p.workspace("another tab", |w| w.tabs.len() == n && w.tabs.iter().all(attached));
            let session = p.front().focused;
            let mut screen = p.screen(session);
            screen.run("echo $((40 + 2)) words");
            screen.until("42 words");
            assert_eq!(p.app.panes().iter().filter(|p| p.session == session).count(), 1);
        }
        drop(stop);
        for b in busy {
            b.join().unwrap();
        }
    });
    end(&p);
}
