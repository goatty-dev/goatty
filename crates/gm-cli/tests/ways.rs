//! The ways to connect other than goattyd over SSH, against a real sshd
//! (testhost/run.sh up):
//!
//!     cargo test -p gm-cli --test ways -- --include-ignored

use std::sync::Arc;
use std::time::Duration;

use gm_cli::{Desktop, answer_all};
use goatty_mobile_core::conn::{HostView, Phase};
use goatty_mobile_core::hosts::{Address, Host, Way};
use goatty_mobile_core::import::KeyChoice;
use goatty_mobile_core::keybar::KeyAction;
use goatty_mobile_core::keys::KeyHome;
use goatty_mobile_core::pane::{CellSize, PaneLink};
use goatty_mobile_core::questions::{KeyUse, QuestionKind};
use goatty_mobile_core::{App, Pane};

const PASSWORD: &str = "goatty-test";
const SIZE: CellSize = CellSize { cols: 100, rows: 20, cell_width: 10, cell_height: 20 };

fn port() -> u16 {
    std::env::var("TESTHOST_PORT").map_or(2200, |p| p.parse().unwrap())
}

struct Phone {
    app: Arc<App>,
    os: Arc<Desktop>,
    host: String,
    _dir: tempfile::TempDir,
}

fn phone(change: impl FnOnce(&mut Host)) -> Phone {
    let dir = tempfile::tempdir().unwrap();
    let (app, os) = Desktop::app(dir.path().to_path_buf()).unwrap();
    let mut host = Host::new("127.0.0.1", port(), "dev");
    change(&mut host);
    let host = app.save_host(host, Some(PASSWORD.into())).unwrap();
    Phone { app, os, host, _dir: dir }
}

impl Phone {
    fn view(&self) -> HostView {
        self.app.hosts().into_iter().find(|h| h.host.id == self.host).unwrap()
    }

    fn connected(&self) -> HostView {
        self.app.connect(self.host.clone());
        self.settle()
    }

    fn settle(&self) -> HostView {
        let settled = self.os.wait_for(Duration::from_secs(30), || {
            answer_all(&self.app, PASSWORD);
            let v = self.view();
            (!matches!(v.phase, Phase::Connecting | Phase::Reconnecting { .. })).then_some(v)
        });
        let v = settled.unwrap_or_else(|| panic!("still {:?}", self.view().phase));
        assert_eq!(v.phase, Phase::Connected);
        v
    }

    fn open(&self) -> Arc<Pane> {
        self.app.open_pane(self.host.clone(), None, SIZE, None).unwrap()
    }

    fn until(&self, pane: &Pane, what: &str) {
        let seen = self.os.wait_for(Duration::from_secs(10), || pane.screen_text().iter().any(|l| l.trim_end() == what).then_some(()));
        assert!(seen.is_some(), "no {what:?} in\n{}", pane.screen_text().join("\n"));
    }
}

fn run(pane: &Pane, line: &str) {
    pane.text(0, line.into());
    pane.bar(KeyAction::Key { key: "enter".into() }, false);
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_host_without_goattyd() {
    let p = phone(|h| (h.way, h.on_connect) = (Way::Shell, Some("echo hello from $((40 + 2))".into())));
    let v = p.connected();
    assert_eq!((v.daemon_version.as_deref(), v.update_available), (Some(""), false));
    let first = p.open();
    p.until(&first, "hello from 42");
    run(&first, "stty size");
    p.until(&first, "20 100");
    let second = p.open();
    run(&second, "echo a second one; tty >/dev/null && echo with a terminal");
    p.until(&second, "with a terminal");
    p.app.refresh(p.host.clone());
    assert_eq!(p.view().sessions.len(), 2);

    // The network says it changed, but the login is fine: nothing ends.
    p.app.network_changed();
    std::thread::sleep(Duration::from_secs(1));
    run(&first, "echo still here");
    p.until(&first, "still here");

    // With goattyd after all: the login goes on, without a question.
    p.app.set_way(p.host.clone(), Way::Goattyd);
    let v = p.settle();
    assert!(v.daemon_version.is_some_and(|v| !v.is_empty()));
    assert_eq!(v.host.way, Way::Goattyd);
    assert!(p.app.panes().is_empty());
    p.app.set_way(p.host.clone(), Way::Shell);
    assert_eq!(p.settle().daemon_version.as_deref(), Some(""));
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn the_end_of_the_login_is_the_end_of_its_shells() {
    let p = phone(|h| h.way = Way::Shell);
    p.connected();
    let pane = p.open();
    run(&pane, "echo pid $PPID | sed 's/pid/kill/' && kill -9 $PPID");
    let ended = p.os.wait_for(Duration::from_secs(10), || matches!(pane.view().link, PaneLink::Exited { code: None }).then_some(()));
    assert!(ended.is_some(), "{:?}", pane.view().link);
    // It connects again by itself, once it noticed.
    let open = || p.app.open_pane(p.host.clone(), None, SIZE, None).ok();
    let again = p.os.wait_for(Duration::from_secs(10), open).expect("a new terminal");
    run(&again, "echo back");
    p.until(&again, "back");
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn another_address_is_tried() {
    let p = phone(|h| {
        // Discard: nothing listens there.
        h.port = 9;
        h.routes = vec![Address { address: "nowhere.invalid".into(), port: 22 }, Address { address: "127.0.0.1".into(), port: port() }];
    });
    p.connected();
    // The one that worked is first from now on.
    let saved = std::fs::read_to_string(p._dir.path().join("app/routes.json"))
        .or_else(|_| std::fs::read_to_string(p._dir.path().join("routes.json")))
        .unwrap();
    assert!(saved.contains(&port().to_string()), "{saved}");
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_lent_key_is_asked_for() {
    let p = phone(|h| (h.way, h.forward_agent) = (Way::Shell, true));
    p.connected();
    let key = p.app.create_key("Phone".into(), KeyHome::Vault).unwrap();
    let pane = p.open();
    run(&pane, "ssh-add -l | cut -d' ' -f2; echo x > /tmp/x-$$; ssh-add -L > /tmp/k-$$");
    p.until(&pane, &key.fingerprint);
    for (allow, says) in [(false, "refused"), (true, "signed")] {
        run(&pane, "ssh-keygen -q -Y sign -n file -f /tmp/k-$$ < /tmp/x-$$ >/dev/null 2>&1 && echo signed || echo refused");
        let q = p.os.wait_for(Duration::from_secs(10), || p.app.questions().pop()).expect("a question");
        let QuestionKind::UseKey { key: name, purpose, .. } = q.kind else { panic!("{:?}", q.kind) };
        assert_eq!((name.as_str(), purpose), ("Phone", KeyUse::Signature { namespace: "file".into() }));
        p.app.answer(q.id, allow, vec![], false);
        p.until(&pane, says);
    }
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn hosts_from_a_computer() {
    let p = phone(|_| {});
    let config = format!("Host work\n HostName 127.0.0.1\n Port {}\n User dev\n IdentityFile ~/.ssh/id_work\n", port());
    let found = p.app.read_ssh_config(config.clone()).unwrap();
    assert_eq!((found.hosts.len(), found.hosts[0].known), (1, true), "that's the one saved already");
    let config = config.replace("127.0.0.1", "localhost");
    let key = p.app.create_key("id_work".into(), KeyHome::Vault).unwrap();
    assert_eq!(p.app.guess_key("id_work".into()), Some(key.id.clone()));
    let choice = vec![KeyChoice { file: "id_work".into(), key: key.id.clone() }];
    let added = p.app.import_hosts(config, vec!["work".into()], String::new(), choice).unwrap();
    let work = p.app.hosts().into_iter().find(|h| h.host.id == added[0]).unwrap().host;
    assert_eq!((work.name.as_str(), work.key), ("work", Some(key.id)));

    // Its host key, taken from the other one's.
    p.connected();
    let known = p.app.export_known_hosts().unwrap();
    assert!(known.contains(&format!("[127.0.0.1]:{}", port())), "{known}");
    let imported = p.app.import_known_hosts(known.replace("127.0.0.1", "localhost")).unwrap();
    assert_eq!((imported.added, imported.conflicts.len()), (1, 0));
    assert_eq!(p.app.known_hosts().len(), 2);
}
