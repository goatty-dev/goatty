//! Several saved hosts that lead to one computer, against a real goattyd
//! (testhost/run.sh up):
//!
//!     cargo test -p gm-cli --test computers -- --include-ignored

mod common;

use std::io;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use common::*;
use gm_cli::answer_all;
use goatty_mobile_core::Pane;
use goatty_mobile_core::app::Target;
use goatty_mobile_core::conn::{HostView, Phase};
use goatty_mobile_core::hosts::Host;
use goatty_mobile_core::keybar::KeyAction;
use goatty_mobile_core::settings::Settings;
use parking_lot::Mutex;

const OK: u8 = 0;
/// Nobody listens there.
const CUT: u8 = 1;
/// Packets get lost, and nobody says so.
const SILENT: u8 = 2;

/// A way to the test host that can break.
struct Cable {
    port: u16,
    state: Arc<AtomicU8>,
    links: Arc<Mutex<Vec<TcpStream>>>,
}

impl Cable {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let cable = Self { port: listener.local_addr().unwrap().port(), state: Arc::default(), links: Arc::default() };
        let (state, links) = (cable.state.clone(), cable.links.clone());
        std::thread::spawn(move || {
            for near in listener.incoming().map_while(Result::ok) {
                match state.load(Ordering::SeqCst) {
                    CUT => continue,
                    SILENT => links.lock().push(near),
                    _ => {
                        let far = TcpStream::connect(("127.0.0.1", port(2200))).unwrap();
                        for (mut from, mut to) in
                            [(&near, &far), (&far, &near)].map(|(a, b)| (a.try_clone().unwrap(), b.try_clone().unwrap()))
                        {
                            std::thread::spawn(move || {
                                let _ = io::copy(&mut from, &mut to);
                                let _ = to.shutdown(Shutdown::Both);
                            });
                        }
                        links.lock().extend([near, far]);
                    }
                }
            }
        });
        cable
    }

    fn set(&self, state: u8) {
        self.state.store(state, Ordering::SeqCst);
        for link in self.links.lock().drain(..) {
            let _ = link.shutdown(Shutdown::Both);
        }
    }
}

struct Both {
    phone: Phone,
    a: String,
    b: String,
    to_a: Cable,
    to_b: Cable,
}

impl Both {
    /// Two ways to one computer. Nothing tells before the first connection.
    fn new() -> Self {
        let (to_a, to_b) = (Cable::new(), Cable::new());
        let mut phone = phone("dev");
        let save = |name: &str, port| {
            let host = Host { name: name.into(), ..Host::new("127.0.0.1", port, "dev") };
            phone.app.save_host(host, Some(PASSWORD.into())).unwrap()
        };
        let (a, b) = (save("a", to_a.port), save("b", to_b.port));
        phone.app.forget_host(std::mem::replace(&mut phone.host, a.clone())).unwrap();
        let both = Self { phone, a, b, to_a, to_b };
        assert_eq!(both.shown().len(), 2, "nobody knows yet");
        for host in [&both.a, &both.b] {
            both.phone.app.connect(host.clone());
            both.until("connected", || both.phase(host) == Phase::Connected);
        }
        both.until("found out", || both.shown().len() == 1);
        both.until("one is enough", || both.up().len() == 1);
        both
    }

    fn until(&self, what: &str, mut done: impl FnMut() -> bool) {
        let done = || {
            answer_all(&self.phone.app, PASSWORD);
            done().then_some(())
        };
        let phases = || self.phone.app.hosts().into_iter().map(|h| (h.host.name, h.phase, h.front)).collect::<Vec<_>>();
        self.phone.os.wait_for(Duration::from_secs(30), done).unwrap_or_else(|| panic!("{what}: {:#?}", phases()));
    }

    fn phase(&self, id: &str) -> Phase {
        self.phone.app.hosts().into_iter().find(|h| h.host.id == id).unwrap().phase
    }

    fn shown(&self) -> Vec<HostView> {
        self.phone.app.hosts().into_iter().filter(|h| h.front).collect()
    }

    fn up(&self) -> Vec<String> {
        self.phone.app.hosts().into_iter().filter(|h| h.phase == Phase::Connected).map(|h| h.host.id).collect()
    }

    fn is_over(&self, way: &str) -> bool {
        self.up() == [way] && self.shown().iter().map(|h| h.host.id.as_str()).eq([way])
    }

    fn quit(&self) {
        self.phone.app.disconnect(self.a.clone());
        assert!(self.phone.app.hosts().iter().all(|h| h.phase == Phase::Idle));
    }
}

fn run(pane: &Pane, line: &str) {
    pane.text(0, line.into());
    pane.bar(KeyAction::Key { key: "enter".into() }, false);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn one_computer_is_connected_over_what_works() {
    let _host = quiet();
    let t = Both::new();
    let all = t.phone.app.hosts();
    assert_eq!(all.len(), 2, "both are still saved");
    assert!(all.iter().all(|h| h.computer == t.a));

    // Whichever was meant, disconnecting is about the computer.
    t.quit();
    t.phone.app.connect(t.b.clone());
    t.until("the first in the list", || t.is_over(&t.a));
    t.quit();

    t.to_a.set(CUT);
    t.phone.app.connect(t.a.clone());
    t.until("the other one", || t.is_over(&t.b));
    t.quit();

    // It isn't waited for long. Nor is it when nobody may be asked.
    t.to_a.set(SILENT);
    for quietly in [false, true] {
        let since = Instant::now();
        if quietly {
            t.phone.app.connect_quietly(t.a.clone())
        } else {
            t.phone.app.connect(t.a.clone())
        }
        assert_eq!(t.shown()[0].phase, Phase::Connecting);
        t.until("without waiting", || t.is_over(&t.b));
        assert!(since.elapsed() < Duration::from_secs(9), "{:?}", since.elapsed());
        t.quit();
    }

    // The one that was picked comes first.
    t.to_a.set(OK);
    t.phone.app.prefer_way(t.a.clone(), Some(t.b.clone())).unwrap();
    assert!(t.up().is_empty(), "nobody wanted to connect");
    t.phone.app.connect(t.a.clone());
    t.until("the picked one", || t.is_over(&t.b));
    let picked = |t: &Both| t.phone.app.hosts().into_iter().filter(|h| h.picked).map(|h| h.host.id).collect::<Vec<_>>();
    assert_eq!(picked(&t), [t.b.as_str()]);
    t.phone.app.prefer_way(t.a.clone(), None).unwrap();
    assert!(picked(&t).is_empty());

    // A computer has one name, and moves as one.
    let mut b = t.phone.app.hosts().into_iter().find(|h| h.host.id == t.b).unwrap().host;
    b.name = "box".into();
    t.phone.app.save_host(b, None).unwrap();
    assert!(t.phone.app.hosts().iter().all(|h| h.host.name == "box"));
    assert_eq!(t.up(), [t.b.as_str()], "a name is no reason to connect again");
    let other = t.phone.app.save_host(host("second"), None).unwrap();
    t.phone.app.move_host(t.a.clone(), 1).unwrap();
    let order: Vec<_> = t.phone.app.hosts().into_iter().map(|h| h.host.id).collect();
    assert_eq!(order, [&other, &t.a, &t.b].map(String::clone));

    // Shown apart, they are as before.
    let apart = Settings { merge_ways: false, ..t.phone.app.settings() };
    t.phone.app.set_settings(apart).unwrap();
    assert_eq!(t.shown().len(), 3);
    t.phone.app.connect(t.a.clone());
    t.until("both", || t.up().len() == 2);
    t.phone.app.set_settings(Settings { merge_ways: true, ..t.phone.app.settings() }).unwrap();
    t.until("one again", || t.up() == [t.a.as_str()] && t.shown().len() == 2);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn what_is_open_moves_to_the_other_way() {
    let _host = quiet();
    let t = Both::new();
    let app = &t.phone.app;
    app.set_area(SIZE, false);
    t.quit();
    app.open(Target::NewWorkspace { host: t.b.clone(), name: Some("moves".into()) }).unwrap();
    let session = |way: &str| {
        let w = app.workspace()?;
        let pane = w.tabs.first()?.panes.first()?.clone();
        (w.tabs.len() == 1 && w.hosts.len() == 1 && w.hosts[0].joined && w.saved && pane.host_id == way)
            .then_some((pane.session, pane.pane?))
    };
    t.until("a shell", || session(&t.a).is_some());
    let (shell, pane) = session(&t.a).unwrap();
    run(&app.pane(pane).unwrap(), "x=still-here");

    let still_here = |way: &str, n: u32| {
        t.until("it moved", || session(way).is_some());
        let (now, pane) = session(way).unwrap();
        assert_eq!(now, shell, "the same shell");
        let pane = app.pane(pane).unwrap();
        run(&pane, &format!("echo $x-$((40 + {n}))"));
        let line = format!("still-here-{}", 40 + n);
        t.until(&line, || pane.screen_text().iter().any(|l| l.trim_end() == line));
        assert_eq!(t.up(), [way]);
    };
    still_here(&t.a, 1);
    // The link is lost.
    t.to_a.set(CUT);
    still_here(&t.b, 2);
    // Picked by hand. This one works too, and lets go of the other.
    t.to_a.set(OK);
    app.prefer_way(t.b.clone(), Some(t.a.clone())).unwrap();
    still_here(&t.a, 3);
    // One that doesn't work changes nothing.
    t.to_b.set(CUT);
    app.prefer_way(t.a.clone(), Some(t.b.clone())).unwrap();
    t.until("it failed", || matches!(t.phase(&t.b), Phase::Failed { .. }));
    still_here(&t.a, 4);
    app.close_workspace(app.workspace().unwrap().uid, true).unwrap();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn who_takes_back_one_question_isnt_asked_the_next() {
    let _host = quiet();
    let t = Both::new();
    let app = &t.phone.app;
    t.quit();
    for h in app.hosts() {
        app.save_host(h.host, Some(String::new())).unwrap();
    }
    app.connect(t.a.clone());
    let ask = || app.questions().into_iter().next();
    let q = t.phone.os.wait_for(Duration::from_secs(10), ask).expect("a password");
    // It takes longer than a head start to type one.
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!((t.phase(&t.b), app.questions().len()), (Phase::Idle, 1));
    app.answer(q.id, false, vec![], false);
    std::thread::sleep(Duration::from_secs(1));
    assert!(app.questions().is_empty() && app.hosts().iter().all(|h| h.phase == Phase::Idle));

    // The first one is gone: now the other one asks.
    t.to_a.set(CUT);
    app.connect(t.a.clone());
    let q = t.phone.os.wait_for(Duration::from_secs(10), ask).expect("a password");
    assert_eq!(q.host_id, t.b);
    t.until("answered", || t.is_over(&t.b));
}
