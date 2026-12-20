#![cfg(unix)]
//! Host settings over the protocol (v4), against a real goattyd with a
//! sandboxed `$HOME`: get, preview, apply (validate → generation → save),
//! bad values, generations, rollback, `SetPalette` changing the answers
//! to color queries, and `ReloadShells` reaching only managed shells.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use goatty_client::Control;
use goatty_proto::{ClientMsg, PROTOCOL_VERSION, ServerMsg, StreamOpts, WinSize, encode, read_msg};

struct Daemon {
    child: Child,
    sock: PathBuf,
    home: PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_daemon() -> Daemon {
    start_daemon_with("/bin/sh")
}

fn start_daemon_with(shell: &str) -> Daemon {
    let dir = tempfile::Builder::new().prefix("goatty-settings-").tempdir().unwrap();
    let sock = dir.path().join("d.sock");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_goattyd"))
        .env("GOATTY_SOCKET", &sock)
        .env("GOATTY_SHELL", shell)
        .env("RUST_LOG", "warn,rio_vt=error")
        .env("HOME", &home)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_STATE_HOME")
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while UnixStream::connect(&sock).is_err() {
        assert!(Instant::now() < deadline, "daemon did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    Daemon { child, sock, home, _dir: dir }
}

fn request(sock: &Path, msg: impl FnOnce(u32) -> ClientMsg) -> ServerMsg {
    Control::connect(sock, "test").unwrap().request(msg).unwrap()
}

fn host_json(d: &Daemon) -> String {
    match request(&d.sock, |req| ClientMsg::GetHostSettings { req }) {
        ServerMsg::HostSettings { json, .. } => json,
        other => panic!("{other:?}"),
    }
}

fn set(d: &Daemon, json: &str, apply: bool) -> (Vec<String>, usize, bool, Option<u32>) {
    match request(&d.sock, |req| ClientMsg::SetHostSettings { req, json: json.into(), apply }) {
        ServerMsg::HostSettingsApplied { issues, diff, applied, generation, .. } => (issues, diff.len(), applied, generation),
        other => panic!("{other:?}"),
    }
}

#[test]
fn host_settings_round_trip_and_rollback() {
    let d = start_daemon();
    let file = d.home.join(".config/goatty/host.json");
    assert_eq!(host_json(&d), format!("{{\n  \"version\": {}\n}}\n", <goatty_config::HostSettings as goatty_config::Document>::VERSION));

    // Preview: nothing built yet, so every generated file is new; nothing saved.
    let (issues, diffs, applied, generation) = set(&d, r#"{"history": {"size": 4242}}"#, false);
    assert!(issues.is_empty() && !applied && generation.is_none());
    assert!(diffs >= 5, "{diffs}");
    assert!(!file.exists());

    let (_, _, applied, generation) = set(&d, r#"{"history": {"size": 4242}}"#, true);
    assert!(applied);
    assert_eq!(generation, Some(1));
    assert!(std::fs::read_to_string(&file).unwrap().contains("4242"));
    assert!(host_json(&d).contains("4242"));
    let settings_zsh = d.home.join(".local/share/goatty/current/zsh/settings.zsh");
    assert!(std::fs::read_to_string(&settings_zsh).unwrap().contains("_goatty_hist_size='4242'"));

    // A bad value is reported and falls back; the rest applies.
    let (issues, _, applied, generation) = set(&d, r#"{"history": {"size": "lots", "share_between_sessions": true}}"#, true);
    assert!(applied);
    assert_eq!(generation, Some(2));
    assert!(issues.iter().any(|i| i.starts_with("history.size")), "{issues:?}");
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains("share_between_sessions") && !saved.contains("4242"), "{saved}");

    match request(&d.sock, |req| ClientMsg::ListGenerations { req }) {
        ServerMsg::Generations { list, .. } => {
            assert_eq!(list.iter().map(|g| (g.number, g.active)).collect::<Vec<_>>(), [(1, false), (2, true)]);
        }
        other => panic!("{other:?}"),
    }

    // Rollback: generation 1 and its settings are back, the replaced file is backed up.
    match request(&d.sock, |req| ClientMsg::Rollback { req, generation: None }) {
        ServerMsg::HostSettings { json, generation, .. } => {
            assert!(json.contains("4242"), "{json}");
            assert_eq!(generation, Some(1));
        }
        other => panic!("{other:?}"),
    }
    assert!(std::fs::read_to_string(&file).unwrap().contains("4242"));
    assert!(std::fs::read_to_string(&settings_zsh).unwrap().contains("_goatty_hist_size='4242'"));
    assert!(d.home.join(".config/goatty/backups").read_dir().unwrap().count() >= 2);
}

#[test]
fn palette_answers_color_queries() {
    let d = start_daemon();
    let mut s = UnixStream::connect(&d.sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let send = |s: &mut UnixStream, m: &ClientMsg| s.write_all(&encode(m).unwrap()).unwrap();
    send(&mut s, &ClientMsg::Hello { version: PROTOCOL_VERSION, client: "test".into() });
    assert!(matches!(read_msg::<_, ServerMsg>(&mut s).unwrap(), ServerMsg::Hello { .. }));
    let size = WinSize { cols: 80, rows: 10, cell_width: 8, cell_height: 16 };
    send(&mut s, &ClientMsg::Create { req: 1, size, cwd: None, opts: StreamOpts::LOCAL });
    let session = match attached(&mut s) {
        ServerMsg::Attached { session, .. } => session,
        other => panic!("{other:?}"),
    };
    let mut colors: Vec<u32> = (0..21).map(|i| i * 0x010101).collect();
    colors[17] = 0x123456; // background
    send(&mut s, &ClientMsg::SetPalette { session, colors });
    // The daemon's terminal answers OSC 11 into the PTY; `read` gets it and we echo it back hex-free.
    let script = "printf '\\033]11;?\\007'; read -r x; echo \"GOT:$x\" | tr -d '\\033\\007'\n";
    send(&mut s, &ClientMsg::Input { session, data: script.into() });
    std::thread::sleep(Duration::from_millis(300));
    send(&mut s, &ClientMsg::Input { session, data: b"\n".to_vec() });
    let mut out = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    let needle = b"rgb:1212/3434/5656";
    while !out.windows(needle.len()).any(|w| w == needle) {
        assert!(Instant::now() < deadline, "no OSC 11 answer with the new background:\n{}", String::from_utf8_lossy(&out));
        if let ServerMsg::Output { data, .. } = read_msg::<_, ServerMsg>(&mut s).unwrap() {
            out.extend(data);
        }
    }
}

fn reload_until(d: &Daemon, want: u32, what: &str) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut n = reload(d);
    while n != want && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
        n = reload(d);
    }
    assert_eq!(n, want, "{what}");
    n
}

/// Start a session and leave it running detached.
fn create_session(d: &Daemon) -> u64 {
    let mut s = UnixStream::connect(&d.sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(&encode(&ClientMsg::Hello { version: PROTOCOL_VERSION, client: "test".into() }).unwrap()).unwrap();
    assert!(matches!(read_msg::<_, ServerMsg>(&mut s).unwrap(), ServerMsg::Hello { .. }));
    let size = WinSize { cols: 80, rows: 10, cell_width: 8, cell_height: 16 };
    s.write_all(&encode(&ClientMsg::Create { req: 1, size, cwd: None, opts: StreamOpts::LOCAL }).unwrap()).unwrap();
    match attached(&mut s) {
        ServerMsg::Attached { session, .. } => session,
        other => panic!("{other:?}"),
    }
}

/// The reply to `Create`, past the `SizeControl` that v14 sends before it.
fn attached(s: &mut UnixStream) -> ServerMsg {
    loop {
        match read_msg::<_, ServerMsg>(s).unwrap() {
            ServerMsg::SizeControl { .. } => {}
            m => return m,
        }
    }
}

fn reload(d: &Daemon) -> u32 {
    match request(&d.sock, |req| ClientMsg::ReloadShells { req }) {
        ServerMsg::ShellsReloaded { count, .. } => count,
        other => panic!("{other:?}"),
    }
}

fn session_ids(d: &Daemon) -> Vec<u64> {
    Control::connect(&d.sock, "test").unwrap().list_sessions().unwrap().into_iter().map(|s| s.id).collect()
}

#[test]
fn reload_skips_unmanaged_shells() {
    let d = start_daemon();
    let id = create_session(&d);
    assert_eq!(reload(&d), 0);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(session_ids(&d), [id], "/bin/sh is left alone");
}

#[test]
fn reload_reaches_managed_zsh() {
    let Some(zsh) = ["/usr/bin/zsh", "/bin/zsh"].into_iter().find(|p| Path::new(p).exists()) else {
        eprintln!("zsh not installed; skipping");
        return;
    };
    let d = start_daemon_with(zsh);
    let id = create_session(&d);
    // A just-spawned session is registered before the reply ships, but under
    // load the daemon may still be between the fork and our Attached read;
    // wait briefly instead of assuming the first request is already settled.
    reload_until(&d, 1, "the managed zsh is counted");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(session_ids(&d), [id], "the session survives the reload");
    Control::connect(&d.sock, "test").unwrap().kill(id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !session_ids(&d).is_empty() {
        assert!(Instant::now() < deadline, "session did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
    reload_until(&d, 0, "exited shells are forgotten");
}

/// Plugins over the protocol (v5): catalog, plan, install as approved,
/// the shell configuration, uninstall. The registry is a signed local
/// directory added in the sandbox's `registries.json` (built-in registries
/// off, so nothing goes to the network).
#[test]
fn plugins_over_the_protocol() {
    let d = start_daemon();
    let reg = d.home.join("registry");
    let key_file = d.home.join("signing.key");
    let public = goatty_plugin::sign::keygen_file(&key_file).unwrap();
    std::fs::create_dir_all(reg.join("plugins/greet/0.1.0/zsh")).unwrap();
    std::fs::write(reg.join("registry.toml"), format!("name = \"local\"\nkeys = [\"{public}\"]\n")).unwrap();
    std::fs::write(
        reg.join("plugins/greet/0.1.0/plugin.toml"),
        "schema = 1\nid = \"greet\"\nname = \"Greet\"\nversion = \"0.1.0\"\nsummary = \"Says hello\"\npublisher = \"tests\"\n\
         [[env]]\nname = \"GREETING\"\nvalue = \"hi\"\n[zsh]\ninit = \"zsh/init.zsh\"\n\
         [permissions]\nshell-code = \"defines the greet function\"\n",
    )
    .unwrap();
    std::fs::write(reg.join("plugins/greet/0.1.0/zsh/init.zsh"), "greet() { print -r -- $GREETING }\n").unwrap();
    let idx = goatty_plugin::index::build(&reg).unwrap();
    std::fs::write(reg.join("index.json"), idx.to_bytes()).unwrap();
    goatty_plugin::index::sign_dir(&reg, &goatty_plugin::sign::load_secret(&key_file).unwrap()).unwrap();
    let config = d.home.join(".config/goatty");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("registries.json"),
        format!(r#"{{"builtin": false, "registries": [{{"name": "local", "url": "{}", "keys": ["{public}"]}}]}}"#, reg.display()),
    )
    .unwrap();

    let call = |r: goatty_plugin::api::Request| -> goatty_plugin::api::Reply {
        let request = serde_json::to_string(&r).unwrap();
        match request_msg(&d.sock, |req| ClientMsg::Plugin { req, request }) {
            ServerMsg::Plugin { reply, .. } => serde_json::from_str(&reply).unwrap(),
            other => panic!("{other:?}"),
        }
    };
    use goatty_plugin::api::{Reply, Request};
    let Reply::Catalog(cat) = call(Request::Catalog { refresh: true }) else { panic!() };
    assert_eq!(cat.registries.len(), 1, "{:?}", cat.registries);
    assert_eq!(cat.available[0].id, "greet");

    let Reply::Plan(plan) = call(Request::Plan { id: "greet".into(), version: None }) else { panic!() };
    assert!(plan.verified);
    assert!(plan.shell_code.as_ref().unwrap().1.contains("greet()"));

    // A digest that doesn't match is an error reply, not an install.
    let bad = serde_json::to_string(&Request::Install { id: "greet".into(), version: None, approved: "x".into() }).unwrap();
    assert!(
        matches!(request_msg(&d.sock, |req| ClientMsg::Plugin { req, request: bad }), ServerMsg::Error { message, .. } if message.contains("review"))
    );

    let Reply::Changed(c) = call(Request::Install { id: "greet".into(), version: None, approved: plan.digest.clone() }) else { panic!() };
    assert!(c.reload && c.lines[0].starts_with("Installed Greet 0.1.0"), "{c:?}");
    assert!(host_json(&d).contains("\"greet\""));
    let zdir = d.home.join(".local/share/goatty/current/zsh");
    assert!(std::fs::read_to_string(zdir.join("plugins-early.zsh")).unwrap().contains("GREETING='hi'"));
    assert!(zdir.join("plugins/greet/zsh/init.zsh").is_file());

    let Reply::Changed(_) = call(Request::Uninstall { id: "greet".into() }) else { panic!() };
    assert!(!host_json(&d).contains("greet"));
    assert!(!zdir.join("plugins/greet").exists());
}

fn request_msg(sock: &Path, msg: impl FnOnce(u32) -> ClientMsg) -> ServerMsg {
    let mut c = Control::connect(sock, "test").unwrap();
    match c.request(msg) {
        Ok(m) => m,
        Err(e) => ServerMsg::Error { req: None, message: format!("{e:#}") },
    }
}

/// Shell setup and diagnostics over the protocol (v9): the status of a
/// managed zsh (a real startup, the built-in tools) and of an unmanaged
/// shell, and the "offered" / "don't ask again" markers.
#[test]
fn shell_status_over_the_protocol() {
    use goatty_shell::path_report::{FolderState as PathState, Origin};
    use goatty_shell::setup::{FeatureState, Reply, Request};
    let call = |d: &Daemon, r: Request| -> Reply {
        let request = serde_json::to_string(&r).unwrap();
        match request_msg(&d.sock, |req| ClientMsg::Shell { req, request }) {
            ServerMsg::Shell { reply, .. } => serde_json::from_str(&reply).unwrap(),
            other => panic!("{other:?}"),
        }
    };

    let d = start_daemon();
    let Reply::Status(s) = call(&d, Request::Status) else { panic!() };
    assert!(!s.managed && s.unmanaged.is_some() && s.startup.is_none(), "{s:?}");
    assert_eq!(s.tools.len(), 5, "every built-in plugin is listed");
    assert!(!s.should_offer(), "nothing to offer for a shell goatty doesn't manage");
    assert_eq!(call(&d, Request::Offered), Reply::Done);
    assert!(d.home.join(".local/state/goatty/shell-setup-offered").exists());
    assert_eq!(call(&d, Request::Dismiss), Reply::Done);
    let Reply::Status(s) = call(&d, Request::Status) else { panic!() };
    assert!(s.offered && s.dismissed);

    let Some(zsh) = ["/usr/bin/zsh", "/bin/zsh"].into_iter().find(|p| Path::new(p).exists()) else {
        eprintln!("zsh not installed; skipping the managed half");
        return;
    };
    let d = start_daemon_with(zsh);
    let Reply::Status(s) = call(&d, Request::Status) else { panic!() };
    assert!(s.managed, "{s:?}");
    let startup = s.startup.as_ref().unwrap_or_else(|| panic!("no startup: {:?}", s.startup_error));
    assert!(startup.features.iter().any(|f| f.id == "integration" && matches!(f.state, FeatureState::Loaded { .. })), "{startup:?}");
    assert!(s.generation.is_some(), "the probe built the configuration");

    // The Environment page's report: a real shell's PATH, attributed.
    std::fs::create_dir_all(d.home.join("bin")).unwrap();
    let (issues, _, applied, _) = set(&d, r#"{"shell": {"path": ["~/bin", "~/missing"]}}"#, true);
    assert!(applied, "{issues:?}");
    let Reply::Path(p) = call(&d, Request::Path) else { panic!() };
    assert!(p.probed && p.managed, "{p:?}");
    let states: Vec<_> = p.folders.iter().map(|f| (f.entry.as_str(), &f.state)).collect();
    assert_eq!(states, [("~/bin", &PathState::Used), ("~/missing", &PathState::Missing)], "{p:?}");
    assert!(p.entries.iter().any(|e| e.shown == "~/bin" && e.origin == Origin::Settings), "{p:?}");
}

#[test]
fn snippets_and_suggestions_over_the_protocol() {
    let d = start_daemon();
    let reg = d.home.join("registry");
    let key_file = d.home.join("signing.key");
    let public = goatty_plugin::sign::keygen_file(&key_file).unwrap();
    std::fs::create_dir_all(reg.join("plugins/picks/0.1.0")).unwrap();
    std::fs::write(reg.join("registry.toml"), format!("name = \"local\"\nkeys = [\"{public}\"]\n")).unwrap();
    std::fs::write(
        reg.join("plugins/picks/0.1.0/plugin.toml"),
        r#"schema = 1
id = "picks"
name = "Picks"
version = "0.1.0"
summary = "Snippets with suggestions"
publisher = "tests"
[requires]
commands = ["printf", "sh"]
[[snippet]]
id = "echo-two"
title = "Echo two words"
line = "echo {first} {second}"
[[snippet.input]]
id = "first"
label = "First"
[[snippet.input]]
id = "second"
label = "Second"
strict = true
[snippet.input.source]
run = ["printf", '%s\t%s\n', "alpha", "the first letter", "{first}", "what you typed"]
split = "\t"
[[command]]
id = "echo-pick"
title = "Echo a picked word"
run = ["printf", "%s\n", "{word}"]
[[command.input]]
id = "first"
label = "First"
[[command.input]]
id = "word"
label = "Word"
strict = true
[command.input.source]
run = ["printf", '%s\t%s\n', "beta", "from a command", "{first}", "typed"]
split = "\t"
[[command]]
id = "slow-pick"
title = "Pick a slow task"
run = ["printf", "%s\n", "{task}"]
[[command.input]]
id = "task"
label = "Task"
strict = true
[command.input.source]
run = ["sh", "-c", "if [ -f ready ]; then echo build; else echo 'Still warming up' >&2; exit 75; fi"]
on_fail = "Not a project"
[[expansion]]
say = "| shout it"
to = "| tr a-z A-Z"
[permissions]
snippet-sources = "lists alpha and what you typed first, to test suggestions"
"#,
    )
    .unwrap();
    let idx = goatty_plugin::index::build(&reg).unwrap();
    std::fs::write(reg.join("index.json"), idx.to_bytes()).unwrap();
    goatty_plugin::index::sign_dir(&reg, &goatty_plugin::sign::load_secret(&key_file).unwrap()).unwrap();
    let config = d.home.join(".config/goatty");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("registries.json"),
        format!(r#"{{"builtin": false, "registries": [{{"name": "local", "url": "{}", "keys": ["{public}"]}}]}}"#, reg.display()),
    )
    .unwrap();
    let call = |r: goatty_plugin::api::Request| -> goatty_plugin::api::Reply {
        let request = serde_json::to_string(&r).unwrap();
        match request_msg(&d.sock, |req| ClientMsg::Plugin { req, request }) {
            ServerMsg::Plugin { reply, .. } => serde_json::from_str(&reply).unwrap(),
            other => panic!("{other:?}"),
        }
    };
    use goatty_plugin::api::{Reply, Request};
    let Reply::Catalog(_) = call(Request::Catalog { refresh: true }) else { panic!() };
    let Reply::Plan(plan) = call(Request::Plan { id: "picks".into(), version: None }) else { panic!() };
    assert!(plan.permissions.iter().any(|g| g.permission == goatty_plugin::Permission::SnippetSources));
    let Reply::Changed(_) = call(Request::Install { id: "picks".into(), version: None, approved: plan.digest.clone() }) else { panic!() };

    let Reply::Snippets(list) = call(Request::Snippets) else { panic!() };
    let s = list.snippets.iter().find(|s| s.origin.owner == "picks").expect("the plugin's snippet");
    assert_eq!(s.snippet.id, "echo-two");
    assert!(s.missing.is_empty(), "echo is a builtin: {:?}", s.missing);
    assert!(list.snippets.iter().any(|s| s.origin.owner == "basics"), "goatty's own pack");
    assert!(list.expansions.iter().any(|e| e.expansion.say == "| shout it"));
    let zdir = d.home.join(".local/share/goatty/current/zsh");
    assert!(std::fs::read_to_string(zdir.join("expansions.zsh")).unwrap().contains("'| shout it'"), "the zsh table has it");

    // The host runs its own definition with the earlier answer as one argument.
    let values = [("first".to_string(), "x y; $(id)".to_string())].into();
    let suggest = Request::Suggest { owner: "picks".into(), snippet: "echo-two".into(), input: "second".into(), values, cwd: None };
    let Reply::Suggestions(sg) = call(suggest) else { panic!() };
    let got: Vec<(&str, Option<&str>)> = sg.items.iter().map(|i| (i.value.as_str(), i.detail.as_deref())).collect();
    assert_eq!(got, [("alpha", Some("the first letter")), ("x y; $(id)", Some("what you typed"))]);
    // Only what the host knows: no such snippet, no such input.
    for bad in [
        Request::Suggest { owner: "picks".into(), snippet: "nope".into(), input: "second".into(), values: Default::default(), cwd: None },
        Request::Suggest { owner: "picks".into(), snippet: "echo-two".into(), input: "nope".into(), values: Default::default(), cwd: None },
    ] {
        let request = serde_json::to_string(&bad).unwrap();
        assert!(matches!(request_msg(&d.sock, |req| ClientMsg::Plugin { req, request }), ServerMsg::Error { .. }));
    }

    // A palette command's input lists what to pick the same way.
    let values = [("first".to_string(), "a b".to_string())].into();
    let suggest = Request::CommandSuggest { plugin: "picks".into(), command: "echo-pick".into(), input: "word".into(), values, cwd: None };
    let Reply::Suggestions(sg) = call(suggest) else { panic!() };
    let got: Vec<(&str, Option<&str>)> = sg.items.iter().map(|i| (i.value.as_str(), i.detail.as_deref())).collect();
    assert_eq!(got, [("beta", Some("from a command")), ("a b", Some("typed"))]);
    let early = Request::CommandSuggest {
        plugin: "picks".into(),
        command: "echo-pick".into(),
        input: "word".into(),
        values: Default::default(),
        cwd: None,
    };
    let Reply::Suggestions(sg) = call(early) else { panic!() };
    assert_eq!((sg.items.len(), sg.note.as_deref()), (0, Some("Fill in First first")));
    assert!(!sg.pending);

    // Pending source (#649): exit 75 reports pending + stderr note (never `on_fail`),
    // then a subsequent retry once ready returns the items.
    let work = d.home.join("work");
    std::fs::create_dir(&work).unwrap();
    let slow = || Request::CommandSuggest {
        plugin: "picks".into(),
        command: "slow-pick".into(),
        input: "task".into(),
        values: Default::default(),
        cwd: Some(work.to_string_lossy().into_owned()),
    };
    let Reply::Suggestions(sg) = call(slow()) else { panic!() };
    assert!(sg.pending);
    assert!(sg.items.is_empty());
    assert_eq!(sg.note.as_deref(), Some("Still warming up"));
    std::fs::write(work.join("ready"), "").unwrap();
    let Reply::Suggestions(sg) = call(slow()) else { panic!() };
    assert!(!sg.pending);
    assert_eq!(sg.items.iter().map(|i| i.value.as_str()).collect::<Vec<_>>(), ["build"]);
    assert_eq!(sg.note, None);
    for bad in [
        Request::CommandSuggest {
            plugin: "picks".into(),
            command: "nope".into(),
            input: "word".into(),
            values: Default::default(),
            cwd: None,
        },
        Request::CommandSuggest {
            plugin: "picks".into(),
            command: "echo-pick".into(),
            input: "first".into(),
            values: Default::default(),
            cwd: None,
        },
        Request::CommandSuggest {
            plugin: "nope".into(),
            command: "echo-pick".into(),
            input: "word".into(),
            values: Default::default(),
            cwd: None,
        },
    ] {
        let request = serde_json::to_string(&bad).unwrap();
        assert!(matches!(request_msg(&d.sock, |req| ClientMsg::Plugin { req, request }), ServerMsg::Error { .. }));
    }
}

/// A goattyd over the socket, as an exchange of the shared config reaches it.
struct SocketPeer(PathBuf);

impl goatty_shell::shared::Peer for SocketPeer {
    fn label(&self) -> String {
        self.0.display().to_string()
    }

    fn shared(&self, req: goatty_shell::shared::api::Request) -> anyhow::Result<goatty_shell::shared::api::Reply> {
        let reply = Control::connect(&self.0, "test")?.shared(serde_json::to_string(&req)?)?;
        Ok(serde_json::from_str(&reply)?)
    }
}

/// The shared shell config over the protocol (v18, #313): a GUI device
/// seeds it on one goattyd, a second goattyd joins and applies it itself,
/// and an edit made on that host directly becomes its own override.
#[test]
fn shared_config_over_the_protocol() {
    use goatty_config::shared::Signer;
    use goatty_shell::shared::{self, Peer};

    let (laptop, server) = (start_daemon(), start_daemon());
    let gui = tempfile::tempdir().unwrap();
    let me = shared::Device::load(&goatty_shell::Dirs::under(gui.path())).unwrap();
    let (lp, sp) = (SocketPeer(laptop.sock.clone()), SocketPeer(server.sock.clone()));

    let mut mine = goatty_config::HostSettings::default();
    mine.history.size = 5000;
    let seed = shared::seed_entries(&mine, &Default::default(), &me.device(), &me, goatty_config::shared::Hlc { ms: 1, n: 0 });
    let x = shared::exchange(&[&lp as &dyn Peer], &me, seed);
    assert!(x.errors.is_empty(), "{:?}", x.errors);

    // The server joins; it applies the shared settings itself.
    let x = shared::exchange(&[&lp as &dyn Peer, &sp], &me, Vec::new());
    let server_id = x.statuses[1].as_ref().unwrap().host.clone();
    assert_eq!(x.statuses[1].as_ref().unwrap().member, None);
    let join = shared::join_entries(&x.doc, &x.trust_of(0), &server_id, "server", None, &me);
    let x = shared::exchange(&[&lp as &dyn Peer, &sp], &me, join);
    assert!(x.errors.is_empty(), "{:?}", x.errors);
    let st = x.statuses[1].as_ref().unwrap();
    assert_eq!(st.member, Some(true));
    assert!(st.trusted.contains(&me.device()), "the connecting device became a root there");
    assert!(host_json(&server).contains("5000"), "{}", host_json(&server));

    // A change made on the server directly is kept as its own override.
    let (_, _, applied, _) = set(&server, r#"{"history": {"size": 300}}"#, true);
    assert!(applied);
    let st = shared::status(&sp).unwrap();
    assert_eq!(st.local_changes, ["history.size"]);
    let Ok(goatty_shell::shared::api::Reply::Status(st)) = sp.shared(goatty_shell::shared::api::Request::Apply) else { panic!() };
    assert!(st.last_apply.is_some_and(|a| a.ok));
    assert!(host_json(&server).contains("300"), "{}", host_json(&server));
    // The laptop, which never followed, keeps its own file.
    assert!(!host_json(&laptop).contains("5000"));
}
