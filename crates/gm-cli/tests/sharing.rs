//! Hosts that share one shell setup, with real goattyds. It needs
//! `run.sh up` and `run.sh goattyd FILE`; the test makes users of its own.

use std::time::Duration;

use gm_cli::answer_all;
use goatty_mobile_core::App;
use goatty_mobile_core::conn::Phase;
use goatty_mobile_core::setup::config::AliasDraft;
use goatty_mobile_core::setup::{HostSetup, Reach, Saving, SetupState};
use goatty_mobile_core::sync::view::{Standing, SyncHost};

mod common;
use common::*;

const LIMIT: Duration = Duration::from_secs(15);
const USERS: [&str; 2] = ["share-a", "share-b"];

struct Users;

impl Users {
    fn new() -> Self {
        Self::remove();
        for u in USERS {
            in_host(&format!(
                "useradd -m -s /bin/bash {u}; echo {u}:{PASSWORD} | chpasswd; d=/home/{u}/.local/bin; mkdir -p $d; \
                 cp /home/dev/.local/bin/goattyd $d/; chown -R {u}:{u} /home/{u}"
            ));
        }
        Self
    }

    fn remove() {
        for u in USERS {
            in_host(&format!("pkill -KILL -u {u}; sleep 0.2; userdel -r {u}; rm -rf /tmp/goatty-{u}"));
        }
    }
}

impl Drop for Users {
    fn drop(&mut self) {
        Self::remove();
    }
}

/// A phone that's connected to both.
fn both() -> (Phone, [String; 2]) {
    let p = phone(USERS[0]);
    p.app.save_host(p.view().host, Some(PASSWORD.into())).unwrap();
    let b = p.app.save_host(host(USERS[1]), Some(PASSWORD.into())).unwrap();
    let ids = [p.host.clone(), b];
    for id in &ids {
        p.app.connect(id.clone());
        wait(&p, "the connection", || {
            answer_all(&p.app, PASSWORD);
            p.app.hosts().into_iter().find(|h| h.host.id == *id).filter(|h| h.phase == Phase::Connected)
        });
        p.app.load_setup(id.clone());
        wait(&p, "the settings", || (p.app.setup(id.clone()).state == SetupState::Ready).then_some(()));
    }
    p.app.sync_now();
    wait(&p, "the hosts' ids", || p.app.sync().hosts.iter().all(|h| !h.device.is_empty()).then_some(()));
    (p, ids)
}

#[track_caller]
fn wait<T>(p: &Phone, what: &str, f: impl FnMut() -> Option<T>) -> T {
    p.os.wait_for(LIMIT, f).unwrap_or_else(|| {
        let phases: Vec<_> = p.app.hosts().into_iter().map(|h| h.phase).collect();
        let setups: Vec<_> = p.app.setups().into_iter().map(|s| (s.saving, s.state, s.reach)).collect();
        panic!("no {what}: {phases:?} {setups:?} {:#?}", p.app.sync())
    })
}

fn at(app: &App, host: &str) -> SyncHost {
    app.sync().hosts.into_iter().find(|h| h.host_id.as_deref() == Some(host)).unwrap()
}

#[track_caller]
fn saved(p: &Phone, host: &str) {
    let s =
        wait(p, "end of saving", || Some(p.app.setup(host.into()).saving).filter(|s| matches!(s, Saving::Done | Saving::Failed { .. })));
    assert_eq!(s, Saving::Done);
}

#[track_caller]
fn alias(p: &Phone, host: &str, name: &str, command: &str) {
    let draft = AliasDraft { name: name.into(), command: command.into(), description: String::new(), group: String::new(), enabled: true };
    p.app.save_alias(host.into(), false, None, draft).unwrap();
    saved(p, host);
}

#[track_caller]
fn history(p: &Phone, host: &str, size: u32) {
    let mut c = p.app.setup(host.into()).config;
    c.history_size = size;
    p.app.set_host_config(host.into(), c).unwrap();
    saved(p, host);
}

/// The aliases and the history's size in the host's own file.
fn file(user: &str) -> serde_json::Value {
    serde_json::from_str(&in_host(&format!("cat /home/{user}/.config/goatty/host.json"))).unwrap_or_default()
}

fn has(user: &str, name: &str) -> bool {
    file(user)["aliases"].get(name).is_some()
}

fn size(s: &HostSetup) -> u32 {
    s.config.history_size
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn two_hosts_share_one_setup() {
    let _host = quiet();
    let _users = Users::new();
    let (p, [a, b]) = both();
    let app = &p.app;
    assert!(!app.sync().on && app.sync().offers.is_empty());
    assert_eq!((at(app, &a).standing, app.setup(a.clone()).reach), (Standing::Undecided, Reach::Own));

    // Start with what one has; the other keeps what it has different.
    alias(&p, &a, "gs", "git status");
    alias(&p, &b, "mine", "echo mine");
    app.start_sync(a.clone()).unwrap();
    assert_eq!((at(app, &a).standing, at(app, &b).standing), (Standing::Synced, Standing::Undecided));
    assert!(!has(USERS[1], "gs"), "it only follows once it's turned on");
    let (da, db) = (at(app, &a).device, at(app, &b).device);
    let differs = app.sync_differences(db.clone()).unwrap();
    assert!(differs.iter().any(|d| d.contains("aliases") || d.contains("Alias")), "{differs:?}");
    app.follow_sync(db.clone(), true).unwrap();
    assert_eq!(at(app, &b).standing, Standing::Synced);
    let files = USERS.map(file);
    assert!(has(USERS[1], "gs") && has(USERS[1], "mine") && !has(USERS[0], "mine"), "{files:#?}");
    println!("own on b: {:?}", at(app, &b).own);

    // One change for both, seen on the pages of the other.
    assert_eq!(app.setup(a.clone()).reach, Reach::All { hosts: 2 });
    history(&p, &a, 5000);
    wait(&p, "change on the other", || (size(&app.setup(b.clone())) == 5000).then_some(()));
    wait(&p, "change in its file", || (file(USERS[1])["history"]["size"] == 5000).then_some(()));
    assert_eq!(file(USERS[0])["history"]["size"], 5000);
    app.undo_setup(a.clone());
    saved(&p, &a);
    wait(&p, "undo on the other", || (file(USERS[1])["history"]["size"] != 5000).then_some(()));

    // For one host only, and back.
    app.set_only_here(b.clone(), true).unwrap();
    let before = app.setup(b.clone()).own;
    history(&p, &b, 700);
    assert_eq!((app.setup(b.clone()).reach, app.setup(b.clone()).own), (Reach::Here, before + 1));
    assert!(file(USERS[1])["history"]["size"] == 700 && size(&app.setup(a.clone())) != 700);
    let own = at(app, &b).own.into_iter().find(|v| v.name == "History: commands to keep").unwrap();
    app.drop_own(db.clone(), own.key).unwrap();
    wait(&p, "shared value", || (file(USERS[1])["history"]["size"] != 700).then_some(()));

    // Another phone that takes no part changes one host only.
    let (q, [qa, _]) = both();
    assert_eq!(q.app.setup(qa.clone()).reach, Reach::Apart);
    let offer = q.app.sync().offers;
    assert_eq!((offer.len(), offer[0].hosts.len()), (1, 2), "{offer:?}");
    alias(&q, &qa, "k", "kubectl");
    app.sync_now();
    let local = wait(&p, "change made there", || Some(at(app, &a).local).filter(|l| !l.is_empty()));
    assert_eq!(local[0].name, "Alias k");
    assert!(!has(USERS[1], "k"));
    app.settle_local(da.clone(), true).unwrap();
    wait(&p, "alias on the other", || has(USERS[1], "k").then_some(()));

    // It takes part, and counts once the first one trusts it.
    q.app.join_sync(offer[0].device.clone()).unwrap();
    assert_eq!(q.app.setup(qa.clone()).reach, Reach::All { hosts: 2 });
    alias(&q, &qa, "late", "echo late");
    app.sync_now();
    let new = wait(&p, "new device", || app.sync().devices.first().cloned());
    let review = app.review_device(new.device.clone());
    println!("review: {review:#?}");
    assert!(review.changes.iter().any(|c| c.name == "Alias late" && c.theirs == "echo late"), "{review:#?}");
    app.trust_device(new.device, true).unwrap();
    assert!(app.sync().devices.is_empty() && app.sync().conflicts.is_empty());
    wait(&p, "its alias", || app.setup(a.clone()).aliases.iter().any(|x| x.name == "late").then_some(()));
    q.app.sync_now();
    alias(&p, &a, "first", "echo first");
    q.app.sync_now();
    wait(&q, "the first one's alias", || q.app.setup(qa.clone()).aliases.iter().any(|x| x.name == "first").then_some(()));

    // Both change the same: the later one wins, though it hadn't heard of it.
    history(&q, &qa, 1234);
    history(&p, &a, 4321);
    assert!(app.sync().conflicts.is_empty(), "{:#?}", app.sync().conflicts);
    assert_eq!(file(USERS[0])["history"]["size"], 4321);

    // A host leaves with what it has.
    app.leave_sync(db.clone()).unwrap();
    alias(&p, &a, "after", "echo after");
    std::thread::sleep(Duration::from_secs(2));
    assert!(has(USERS[1], "first") && !has(USERS[1], "after") && has(USERS[0], "after"));
    assert_eq!((at(app, &b).standing, app.setup(b.clone()).reach), (Standing::Separate, Reach::Own));

    // Back again, without what it had of its own.
    app.follow_sync(db.clone(), false).unwrap();
    assert!(at(app, &b).own.is_empty() && has(USERS[1], "after") && !has(USERS[1], "mine"));

    app.stop_sync();
    app.sync_now();
    wait(&p, "offer", || (!app.sync().on && app.sync().offers.len() == 1).then_some(()));
    assert_eq!(app.setup(a).reach, Reach::Apart);
}
