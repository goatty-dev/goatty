//! Hosts that answer like goattyd, as far as the phone sees them.

use std::collections::BTreeSet;

use goatty_config::shared::{Entry, Key, KeySigner};
use goatty_config::{HostSettings, UserAlias};

use super::view::{Look, Standing};
use super::wire::{Applied, Reply};
use super::*;

struct Host {
    key: KeySigner,
    state: Mutex<(SharedDoc, BTreeSet<String>)>,
    /// What it was asked for, by name.
    asked: Mutex<Vec<&'static str>>,
    apply: Mutex<Option<Applied>>,
}

impl Host {
    fn new(seed: u8) -> Self {
        Self { key: KeySigner::from_seed([seed; 32]), state: Mutex::default(), asked: Mutex::default(), apply: Mutex::default() }
    }

    fn id(&self) -> String {
        self.key.device()
    }

    fn trust(&self) -> Trust {
        let s = self.state.lock();
        s.0.trust(&s.1)
    }

    fn settings(&self) -> HostSettings {
        let trust = self.trust();
        self.state.lock().0.resolve(Some(&self.id()), &trust, &HostSettings::default()).value
    }

    fn status_now(&self) -> Status {
        let trust = self.trust();
        let s = self.state.lock();
        Status {
            host: self.id(),
            name: "host".into(),
            have: s.0.version(),
            member: s.0.member(&self.id(), &trust),
            roots: s.1.iter().cloned().collect(),
            trusted: trust.devices.iter().cloned().collect(),
            needs_review: vec![],
            last_apply: self.apply.lock().clone(),
        }
    }
}

impl Peer for Host {
    fn ask(&self, request: &Request) -> Result<Reply, CoreError> {
        let name = match request {
            Request::Status => "status",
            Request::Pull { .. } => "pull",
            Request::Push { .. } => "push",
            Request::Trust { .. } => "trust",
            Request::Apply => "apply",
        };
        self.asked.lock().push(name);
        match request {
            // One at a time, to see that all pages are asked for.
            Request::Pull { have } => {
                let (entries, more) = self.state.lock().0.newer_than_page(have, 1);
                return Ok(Reply::Entries { entries, more });
            }
            Request::Push { entries } => {
                self.state.lock().0.merge(entries.clone());
                *self.apply.lock() = Some(Applied { ok: true, lines: vec![] });
            }
            Request::Trust { device, .. } => {
                self.state.lock().1.insert(device.clone());
                return Ok(Reply::Done);
            }
            Request::Status | Request::Apply => {}
        }
        Ok(Reply::Status(Box::new(self.status_now())))
    }
}

struct Phone {
    sync: Sync,
    key: KeySigner,
    _dir: tempfile::TempDir,
}

impl Phone {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self { sync: Sync::load(dir.path()), key: KeySigner::from_seed([100; 32]), _dir: dir }
    }

    fn take_part(&self) {
        self.sync.choose(|c| c.me = Some(self.key.device()));
    }

    fn invite(&self, h: &Host) {
        self.sync.choose(|c| c.invited.insert(h.id()));
    }

    fn talk(&self, h: &Host) -> Talk {
        self.sync.talk(&h.id()[..4], h, "Phone").unwrap()
    }

    /// Two hosts that share what the first had.
    fn with(hosts: [&Host; 2], first: &HostSettings) -> Self {
        let p = Self::new();
        p.take_part();
        p.sync.sign(&p.key, |pen| {
            pen.seed(first, BTreeMap::new());
            hosts.iter().for_each(|h| pen.member(&h.id(), "", true));
        });
        for h in hosts {
            p.invite(h);
            assert_eq!(p.talk(h).status.member, Some(true));
        }
        p
    }

    fn look<T>(&self, f: impl FnOnce(&Look<'_>) -> T) -> T {
        let (doc, trust) = self.sync.now();
        f(&Look { doc: &doc, trust: &trust, me: Some(&self.key.device()), names: &BTreeMap::new() })
    }
}

fn alias(name: &str, command: &str) -> HostSettings {
    let mut s = HostSettings::default();
    s.aliases.insert(name.into(), UserAlias::new(command));
    s
}

/// A computer that shares its settings with `host`, without the phone.
fn laptop(host: &Host, settings: &HostSettings) -> KeySigner {
    let laptop = KeySigner::from_seed([50; 32]);
    let mut s = host.state.lock();
    s.1.insert(laptop.device());
    let entries = {
        let trust = Trust { devices: [laptop.device()].into() };
        let mut pen = Pen::new(&s.0, &trust, &laptop);
        pen.seed(settings, BTreeMap::new());
        pen.member(&host.id(), "pi", true);
        pen.name(&laptop.device(), "laptop");
        pen.out
    };
    s.0.merge(entries);
    drop(s);
    laptop
}

#[test]
fn nothing_is_written_before_the_user_takes_part() {
    let (host, p) = (Host::new(1), Phone::new());
    laptop(&host, &alias("gs", "git status"));
    let t = p.talk(&host);
    assert!(t.news && !t.sent);
    assert_eq!(host.asked.lock().iter().collect::<BTreeSet<_>>(), [&"pull", &"status"].into());
    let (doc, trust) = p.sync.now();
    assert_eq!(
        Look { doc: &doc, trust: &trust, me: None, names: &BTreeMap::new() }.offers([&t.status].into_iter(), None)[0].by,
        ["laptop"]
    );
    assert!(!p.sync.doc_file.exists(), "looking leaves nothing behind");
}

#[test]
fn a_change_reaches_every_host_that_follows() {
    let (a, b, stranger) = (Host::new(1), Host::new(2), Host::new(3));
    let p = Phone::with([&a, &b], &alias("gs", "git status"));
    assert!(b.settings().aliases.contains_key("gs"), "the second has what the first had");

    let before = resolve(&p.sync.now().0, &p.sync.now().1, &HostSettings::default());
    let mut after = before.clone();
    after.history.size = 5000;
    p.sync.sign(&p.key, |pen| pen.share(&before, &after));
    // One of them only.
    p.sync.sign(&p.key, |pen| pen.only_on(&b.id(), &after, &HostSettings { prompt: after.prompt.clone(), ..before.clone() }));
    p.talk(&a);
    assert_eq!(p.look(|l| l.standing(&Seen { status: Some(b.status_now()), ..Seen::default() }, true, &b.id())), Standing::Waiting);
    p.talk(&b);
    assert_eq!((a.settings().history.size, b.settings().history.size), (5000, before.history.size));
    let own = p.look(|l| l.own(&b.id()).0);
    assert_eq!((own[0].value.as_str(), own[0].shared.as_str()), ("100,000", "5,000"));
    assert_eq!((own.len(), own[0].name.as_str()), (1, "History: commands to keep"));
    p.sync.sign(&p.key, |pen| pen.sign(&Key::Override { host: b.id(), path: own[0].key.clone() }, None));
    p.talk(&b);
    assert_eq!(b.settings().history.size, 5000);
    assert_eq!(p.look(|l| l.standing(&Seen { status: Some(b.status_now()), ..Seen::default() }, true, &b.id())), Standing::Synced);

    // One nobody decided about gets nothing, and neither does one that follows others.
    p.talk(&stranger);
    laptop(&stranger, &HostSettings::default());
    p.talk(&stranger);
    let s = stranger.asked.lock();
    assert!(!s.contains(&"push") && !s.contains(&"trust"), "{s:?}");
}

#[test]
fn it_goes_on_after_a_restart() {
    let (a, b) = (Host::new(1), Host::new(2));
    let p = Phone::with([&a, &b], &alias("gs", "git status"));
    let again = Sync::load(p._dir.path());
    assert!(again.joined());
    assert_eq!(again.now(), p.sync.now());
    again.stop();
    assert!(!again.joined() && again.now().0.is_empty() && !Sync::load(p._dir.path()).joined());
}

#[test]
fn a_host_that_leaves_hears_of_it_and_is_left_alone() {
    let (a, b) = (Host::new(1), Host::new(2));
    let p = Phone::with([&a, &b], &HostSettings::default());
    p.sync.sign(&p.key, |pen| pen.member(&b.id(), "", false));
    assert_eq!(p.talk(&b).status.member, Some(false));
    p.sync.sign(&p.key, |pen| pen.share(&HostSettings::default(), &alias("gs", "git status")));
    p.talk(&b);
    assert!(b.settings().aliases.is_empty());
}

#[test]
fn a_new_devices_changes_wait_for_the_user() {
    let (a, b) = (Host::new(1), Host::new(2));
    let p = Phone::with([&a, &b], &alias("gs", "git status"));
    // Somebody else's laptop is believed by one of the hosts.
    let laptop = laptop(&a, &alias("gs", "git status -sb"));
    p.talk(&a);
    let now = resolve(&p.sync.now().0, &p.sync.now().1, &HostSettings::default());
    assert_eq!(now.aliases["gs"].command, "git status");
    let devices = p.look(|l| l.devices(&BTreeSet::new()));
    assert_eq!((devices.len(), devices[0].name.as_str()), (1, "laptop"));

    let review = p.look(|l| l.review(&laptop.device()));
    let c = &review.changes[0];
    assert_eq!((c.name.as_str(), c.here.as_str(), c.theirs.as_str(), c.both), ("Alias gs", "git status", "git status -sb", true));
    p.sync.sign(&p.key, |pen| {
        let new = pen.doc.trust_entries(pen.trust, &laptop.device(), goatty_config::shared::TrustSide::Theirs, pen.me);
        pen.out.extend(new);
    });
    p.talk(&b);
    assert_eq!(b.settings().aliases["gs"].command, "git status -sb");
    assert!(p.look(|l| l.devices(&BTreeSet::new())).is_empty() && p.look(|l| l.conflicts()).is_empty());

    // Both change the same without knowing of each other.
    let (doc, trust) = p.sync.now();
    let mut theirs = Pen::new(&doc, &trust, &laptop);
    theirs.share(&alias("gs", ""), &alias("gs", "laptop"));
    let theirs: Vec<Entry> = theirs.out;
    p.sync.sign(&p.key, |pen| pen.share(&alias("gs", ""), &alias("gs", "phone")));
    a.state.lock().0.merge(theirs);
    p.talk(&a);
    let c = p.look(|l| l.conflicts());
    assert_eq!((c.len(), c[0].sides.len()), (1, 2));
    assert!(c[0].sides.iter().any(|s| s.by == "This phone" && s.value == "phone"), "{c:?}");
    p.sync.sign(&p.key, |pen| pen.settle(None, &laptop.device()));
    p.talk(&b);
    assert!(p.look(|l| l.conflicts()).is_empty());
    assert_eq!(b.settings().aliases["gs"].command, "laptop");
}

#[test]
fn what_was_changed_on_a_host_is_shared_or_stays() {
    for share in [true, false] {
        let (a, b) = (Host::new(1), Host::new(2));
        let p = Phone::with([&a, &b], &HostSettings::default());
        let new = {
            let trust = a.trust();
            let doc = a.state.lock().0.clone();
            let mut pen = Pen::new(&doc, &trust, &a.key);
            pen.only_on(&a.id(), &HostSettings::default(), &alias("k", "kubectl"));
            pen.out
        };
        a.state.lock().0.merge(new);
        p.talk(&a);
        assert_eq!(p.look(|l| l.own(&a.id()).1)[0].name, "Alias k");
        p.sync.sign(&p.key, |pen| pen.settle_local(&a.id(), share));
        p.talk(&a);
        p.talk(&b);
        assert_eq!((a.settings().aliases.contains_key("k"), b.settings().aliases.contains_key("k")), (true, share));
        assert!(p.look(|l| l.own(&a.id()).1).is_empty());
    }
}

#[test]
fn a_host_that_joins_keeps_what_was_set_there_and_gets_the_rest() {
    let (a, b, c) = (Host::new(1), Host::new(2), Host::new(3));
    let p = Phone::with([&a, &b], &alias("gs", "git status"));
    let mut own = alias("k", "kubectl");
    own.history.size = 700;
    p.invite(&c);
    p.sync.sign(&p.key, |pen| {
        pen.member(&c.id(), "", true);
        pen.keep_own(&c.id(), &own);
    });
    p.talk(&c);
    p.talk(&a);
    let there = c.settings();
    assert_eq!((there.aliases.len(), there.history.size), (2, 700));
    assert_eq!(a.settings().aliases.len(), 1);
    // It leaves, and comes back with nothing of its own.
    p.sync.sign(&p.key, |pen| pen.member(&c.id(), "", false));
    p.talk(&c);
    p.invite(&c);
    p.sync.sign(&p.key, |pen| {
        pen.member(&c.id(), "", true);
        pen.drop_own(&c.id());
    });
    p.talk(&c);
    assert_eq!(c.settings(), a.settings());
    assert_eq!(entries::set_there(&own).into_iter().collect::<Vec<_>>(), ["aliases.k", "history.size"]);
}

#[test]
fn a_failed_try_is_repeated_and_told() {
    let (a, b) = (Host::new(1), Host::new(2));
    let p = Phone::with([&a, &b], &HostSettings::default());
    a.asked.lock().clear();
    p.talk(&a);
    assert_eq!(*a.asked.lock(), ["status", "pull"], "nothing to say, nothing said");
    let bad = Applied { ok: false, lines: vec!["installed fzf".into(), "couldn't install bat 1.0: no network".into()] };
    assert_eq!(bad.problem().as_deref(), Some("couldn't install bat 1.0: no network"));
    *a.apply.lock() = Some(bad);
    assert!(p.talk(&a).sent);
}

#[test]
fn words_for_settings() {
    assert_eq!(words::name("set/prompt.two_line"), "Prompt: two line");
    assert_eq!(words::name("set/aliases.g~1s"), "Alias g.s");
    assert_eq!(words::name("set/plugins.fzf.settings.height"), "fzf: height");
    assert_eq!(words::name("plugin/bat"), "Plugin bat");
    assert_eq!(words::value("set/prompt.two_line", Some(&true.into())), "On");
    assert_eq!(words::value("plugin/bat", Some(&serde_json::json!({"version": "1.2", "registry": "goatty"}))), "Version 1.2");
    assert_eq!(words::value("x", None), "Not set");
    assert_eq!(words::value("set/history.size", Some(&20000.into())), "20,000");
    assert_eq!(words::name(&format!("host/{}/history.size", Host::new(1).id())), "History: commands to keep");
    let paths = ["aliases.a", "prompt.style", "aliases.b"];
    assert_eq!(words::summary(paths.into_iter()), ["2 aliases", "Prompt: style"]);
}
