//! The ways to connect other than goattyd over SSH, against a real sshd
//! (testhost/run.sh up):
//!
//!     cargo test -p gm-cli --test ways -- --include-ignored

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gm_cli::{Desktop, answer_all};
use goatty_mobile_core::conn::{FailureKind, HostView, Phase};
use goatty_mobile_core::hosts::{Address, Host, Way};
use goatty_mobile_core::import::KeyChoice;
use goatty_mobile_core::keybar::KeyAction;
use goatty_mobile_core::keys::KeyHome;
use goatty_mobile_core::network::NetworkState;
use goatty_mobile_core::pane::{CellSize, PaneLink};
use goatty_mobile_core::questions::{KeyUse, QuestionKind};
use goatty_mobile_core::tailnet::{FoundCode, TailnetWay};
use goatty_mobile_core::{App, CoreError, Pane};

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
    p.app.set_network(NetworkState { online: true, metered: false, cellular: false }, true);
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
    assert_eq!(p.view().reached_at, Some(format!("127.0.0.1:{}", port())));
    // The one that worked is first from now on.
    let saved = p.os.wait_for(Duration::from_secs(5), || std::fs::read_to_string(p._dir.path().join("app/routes.json")).ok()).unwrap();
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

/// Updating restarts goattyd, which the others wouldn't survive.
static RESTARTS: Mutex<()> = Mutex::new(());

/// The test host's address in the tailnet (`TESTHOST_TAILNET` for run.sh),
/// with goattyd's port there. This computer has to be in a tailnet.
fn tailnet() -> Option<String> {
    let address = std::env::var("TESTHOST_TAILNET").ok().filter(|a| !a.is_empty());
    if address.is_none() {
        eprintln!("skipped: no TESTHOST_TAILNET");
    }
    address
}

/// The code of a pairing that `p`, connected over SSH, opened on the host.
fn pairing_code(p: &Phone) -> String {
    let status = p.app.set_available(p.host.clone(), true).unwrap();
    assert!(status.works, "{status:?}");
    let status = p.app.set_pairing_open(p.host.clone(), true).unwrap();
    status.pairing.unwrap().code.unwrap()
}

#[test]
#[ignore = "needs testhost/run.sh up, in a tailnet"]
fn over_tailscale_with_a_code() {
    let _alone = RESTARTS.lock();
    if tailnet().is_none() {
        return;
    }
    let ssh = phone(|_| {});
    ssh.connected();
    let code = pairing_code(&ssh);

    let mut p = phone(|_| {});
    let text = format!("Scan this\n{code}\n");
    let FoundCode::Pair { name, known: false, .. } = p.app.read_code(text.clone()).unwrap() else { panic!() };
    assert_eq!(name, "testhost");
    // With Tailscale off, nothing may leave the phone.
    *p.os.tailnet.lock() = TailnetWay::Off;
    assert!(matches!(p.app.pair_with_code(text.clone()), Err(CoreError::TailscaleOff)));
    *p.os.tailnet.lock() = TailnetWay::Through { network: 0 };
    p.host = p.app.pair_with_code(text.clone()).unwrap();
    let v = p.settle();
    assert_eq!((v.host.way, v.host.label()), (Way::Tailscale, "testhost"));
    assert!(v.has_tailscale && !v.tailscale_off);
    let pane = p.open();
    run(&pane, "echo over-$((40 + 2))");
    p.until(&pane, "over-42");
    assert!(p.app.pair_with_code(text).is_err(), "a code works once");

    // Off while it's connected: it says so, and comes back by itself.
    *p.os.tailnet.lock() = TailnetWay::Off;
    p.app.drop_link(p.host.clone());
    p.os.wait_for(Duration::from_secs(15), || p.view().tailscale_off.then_some(())).expect("says that Tailscale is off");
    *p.os.tailnet.lock() = TailnetWay::Through { network: 0 };
    p.app.set_network(NetworkState { online: true, metered: false, cellular: false }, true);
    p.settle();
    run(&pane, "echo again-$((40 + 2))");
    p.until(&pane, "again-42");

    // Revoked: an older goattyd leaves an open connection alone, but takes no new one.
    let devices = ssh.app.host_tailscale(ssh.host.clone()).unwrap().devices;
    let mine = p.app.host_tailscale(p.host.clone()).unwrap().devices.into_iter().find(|d| d.this_phone).unwrap();
    assert!(devices.iter().any(|d| d.key == mine.key && !d.this_phone));
    ssh.app.revoke_device(ssh.host.clone(), mine.key).unwrap();
    p.app.drop_link(p.host.clone());
    let refused = |p: &Phone| matches!(p.view().phase, Phase::Failed { kind: FailureKind::NotPaired, .. });
    p.os.wait_for(Duration::from_secs(40), || refused(&p).then_some(())).unwrap_or_else(|| panic!("{:?}", p.view().phase));

    // Pairing again brings the open terminal back.
    let same = p.app.pair_with_code(pairing_code(&ssh)).unwrap();
    assert_eq!(same, p.host);
    p.settle();
    run(&pane, "echo back-$((40 + 2))");
    p.until(&pane, "back-42");

    // The phone can end it too, even though that ends its own connection.
    p.app.unpair_this_phone(p.host.clone()).unwrap();
    p.os.wait_for(Duration::from_secs(40), || refused(&p).then_some(())).unwrap_or_else(|| panic!("{:?}", p.view().phase));
}

#[test]
#[ignore = "needs testhost/run.sh up, in a tailnet"]
fn over_tailscale_with_six_digits() {
    let _alone = RESTARTS.lock();
    let Some(address) = tailnet() else { return };
    let ssh = phone(|_| {});
    ssh.connected();
    pairing_code(&ssh);
    let mut p = phone(|_| {});
    let pairing = p.app.clone().start_pairing(format!("{address}:7432")).unwrap();
    let request = ssh.os.wait_for(Duration::from_secs(5), || {
        ssh.app.host_tailscale(ssh.host.clone()).unwrap().pairing.unwrap().requests.into_iter().find(|r| r.code == pairing.code())
    });
    let request = request.expect("the host shows the same digits");
    assert_eq!(request.name, "gm-cli");
    ssh.app.decide_pairing(ssh.host.clone(), request.id, true).unwrap();
    p.host = pairing.wait().unwrap();
    assert_eq!(p.settle().host.address, address);

    // Said no, over there and here.
    let pairing = p.app.clone().start_pairing(format!("{address}:7432")).unwrap();
    let find =
        |code: String| ssh.app.host_tailscale(ssh.host.clone()).unwrap().pairing.unwrap().requests.into_iter().find(|r| r.code == code);
    let request = ssh.os.wait_for(Duration::from_secs(5), || find(pairing.code())).unwrap();
    ssh.app.decide_pairing(ssh.host.clone(), request.id, false).unwrap();
    assert!(pairing.wait().is_err());
    let pairing = p.app.clone().start_pairing(format!("{address}:7432")).unwrap();
    pairing.cancel();
    assert!(pairing.wait().is_err());
}

#[test]
#[ignore = "needs testhost/run.sh up, in a tailnet"]
fn paired_over_ssh_and_updated_over_tailscale() {
    let _alone = RESTARTS.lock();
    if tailnet().is_none() {
        return;
    }
    let mut p = phone(|_| {});
    p.connected();
    let over = p.app.pair_over_ssh(p.host.clone()).unwrap();
    assert_ne!(over, p.host);
    let color = |id: &str| p.app.hosts().into_iter().find(|h| h.host.id == id).unwrap().color;
    assert_eq!(color(&over), color(&p.host), "it's one computer");
    // Picked for one way, it's picked for both.
    p.app.set_host_color(over.clone(), Some(9)).unwrap();
    assert_eq!(color(&over), color(&p.host));
    p.host = over;
    p.settle();
    let pane = p.open();
    run(&pane, "x=still-here");
    // The same version again: what matters is that it's put there and that
    // the terminal lives through the restart.
    p.os.wait_for(Duration::from_secs(5), || Some(())).unwrap();
    p.app.install_daemon(p.host.clone(), false);
    let installing = || matches!(p.view().phase, Phase::Installing { .. } | Phase::Reconnecting { .. });
    p.os.wait_for(Duration::from_secs(5), || installing().then_some(())).expect("it installs");
    p.os.wait_for(Duration::from_secs(120), || (!installing()).then_some(())).expect("it ends");
    p.settle();
    run(&pane, "echo $x-$((40 + 2))");
    p.until(&pane, "still-here-42");
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_jump_host_with_a_new_key() {
    let mut p = phone(|h| h.name = "bastion".into());
    let bastion = p.host.clone();
    // From inside the container, the same sshd is on port 22.
    let mut inner = Host::new("127.0.0.1", 22, "fresh");
    (inner.name, inner.way, inner.jump) = ("inner".into(), Way::Shell, Some(bastion.clone()));
    p.host = p.app.save_host(inner, Some(PASSWORD.into())).unwrap();
    // Each question says whose key it is.
    p.app.connect(p.host.clone());
    let mut asked = vec![];
    let done = || {
        asked.extend(p.app.questions().into_iter().filter(|q| matches!(q.kind, QuestionKind::HostKey { .. })).map(|q| q.name));
        answer_all(&p.app, PASSWORD);
        (p.view().phase == Phase::Connected).then_some(())
    };
    p.os.wait_for(Duration::from_secs(20), done).unwrap_or_else(|| panic!("{:?}", p.view().phase));
    asked.dedup();
    assert_eq!(asked, ["bastion", "inner"]);
    p.app.disconnect(p.host.clone());

    // The bastion's key changes, and only that one is forgotten.
    let file = p._dir.path().join("app/known_hosts");
    let saved = std::fs::read_to_string(&file).unwrap();
    let other = p.app.create_key("other".into(), KeyHome::Vault).unwrap().public_key;
    let other = other.split(' ').take(2).collect::<Vec<_>>().join(" ");
    let changed = saved.lines().map(|l| if l.starts_with('[') { format!("[127.0.0.1]:{} {other}\n", port()) } else { format!("{l}\n") });
    std::fs::write(&file, changed.collect::<String>()).unwrap();
    p.app.connect(p.host.clone());
    let failed =
        || matches!(p.view().phase, Phase::Failed { kind: FailureKind::HostKeyChanged, .. }).then(|| p.view().changed_key.unwrap());
    let key = p.os.wait_for(Duration::from_secs(20), failed).unwrap_or_else(|| panic!("{:?}", p.view().phase));
    assert_eq!((&key.host_id, key.name.as_str(), key.saved.is_some()), (&bastion, "bastion", true));
    p.app.forget_host_key(p.host.clone()).unwrap();
    assert_eq!(p.app.known_hosts().len(), 1, "the inner host's key stays");
    p.connected();
}

#[test]
#[ignore = "needs testhost/run.sh up"]
fn a_host_key_from_a_code() {
    let p = phone(|_| {});
    p.connected();
    let right = p.app.known_hosts().remove(0).fingerprint;
    let quiet = |keys: Vec<String>| {
        let p = phone(|h| h.expected_keys = keys);
        p.app.connect(p.host.clone());
        let asked = p.os.wait_for(Duration::from_secs(20), || match p.view().phase {
            Phase::Connected => Some(Ok(())),
            Phase::Failed { why, .. } => Some(Err(why)),
            _ => {
                assert!(!p.app.questions().iter().any(|q| matches!(q.kind, QuestionKind::HostKey { .. })), "the code answers that");
                answer_all(&p.app, PASSWORD);
                None
            }
        });
        asked.expect("it ends")
    };
    quiet(vec![right]).unwrap();
    assert!(quiet(vec!["SHA256:other".into()]).unwrap_err().contains("another key"));
}
