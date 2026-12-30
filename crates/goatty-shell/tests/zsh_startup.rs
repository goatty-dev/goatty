#![cfg(unix)]
//! The managed zsh, run for real in a sandboxed `$HOME`: startup order,
//! the user's files, ZDOTDIR hand-back, feature detection, `goatty-setup`,
//! and the OSC 133 / OSC 7 stream through a PTY.
//!
//! Skipped (with a note) when zsh isn't installed; CI installs it.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

use goatty_config::{Effective, HostSettings, IconsElsewhere, ZshSettings};
use goatty_shell::{Dirs, Launch, Launcher};
use goatty_term::TermSize;
use goatty_term::pty::{Pty, PtyInput, ShellCommand};

fn zsh() -> Option<String> {
    let found = goatty_shell::launch::which("zsh");
    if found.is_none() {
        eprintln!("zsh not installed; skipping");
    }
    found
}

const BASIC_UTILS: &[&str] = &[
    "awk",
    "base64",
    "basename",
    "cat",
    "chmod",
    "cp",
    "cut",
    "date",
    "dircolors",
    "dirname",
    "env",
    "getent",
    "grep",
    "head",
    "id",
    "ln",
    "locale",
    "ls",
    "mkdir",
    "mktemp",
    "mv",
    "rm",
    "sed",
    "sort",
    "stat",
    "tail",
    "touch",
    "tput",
    "tr",
    "uname",
    "wc",
];

struct Sandbox {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    dirs: Dirs,
    zsh: String,
}

impl Sandbox {
    fn new(zsh: String) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        // macOS's temp dir is behind a symlink (/var → /private/var); the
        // shell sees the real path, so HOME must be it for `~` to show.
        let home = tmp.path().canonicalize().unwrap().join("home");
        std::fs::create_dir_all(home.join("userbin")).unwrap();
        // PATH holds zsh and basic utilities (compinit needs mv, grep, ...)
        // but not the host's starship/fzf/fd, which would change the
        // results. Some distros' /etc/profile still appends /usr/bin.
        let sysbin = home.join("sysbin");
        std::fs::create_dir_all(&sysbin).unwrap();
        std::os::unix::fs::symlink(&zsh, sysbin.join("zsh")).unwrap();
        for tool in BASIC_UTILS {
            if let Some(p) = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.exists()) {
                std::os::unix::fs::symlink(p, sysbin.join(tool)).unwrap();
            }
        }
        let dirs = Dirs::under(&tmp.path().join("xdg"));
        // A fake starship on a PATH entry that only the user's .zprofile adds.
        exe(
            &home.join("userbin/starship"),
            "#!/bin/sh\n[ \"$1\" = --version ] && { echo 'starship 1.27.0'; exit 0; }\n[ \"$1\" = init ] && echo 'PROMPT=\"fake-starship> \"'\n",
        );
        // A fake goattyd: records what goatty-setup asks for, then fails so
        // goatty-setup doesn't go on to exec a new shell.
        exe(&home.join("goattyd"), "#!/bin/sh\necho \"goattyd $*\" >> \"$HOME/trace\"\nexit 1\n");
        Self { _tmp: tmp, home, dirs, zsh }
    }

    fn file(&self, rel: &str, contents: &str) {
        let p = self.home.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, contents).unwrap();
    }

    fn launch(&self, zsh: ZshSettings, orig_zdotdir: Option<&Path>) -> Launch {
        let mut settings = HostSettings::default();
        settings.shell.zsh = zsh;
        self.launch_with(settings, orig_zdotdir)
    }

    fn launcher(&self) -> Launcher {
        // Imports run the sandbox's zsh in the sandbox's home, never the real one.
        let ctx = goatty_shell::import::Context::new(self.home.clone(), Some(self.zsh.clone()), self.base_env(), &self.dirs.zsh_dir());
        Launcher::new(Some(self.dirs.clone()), Some(self.home.join("goattyd"))).with_import_context(ctx)
    }

    /// The import (on by default) is off here, so the other tests' traces
    /// only show goatty's shell: [`Self::launch_importing`] keeps it.
    fn launch_with(&self, mut settings: HostSettings, orig_zdotdir: Option<&Path>) -> Launch {
        settings.shell.import.enabled = false;
        self.launch_inner(settings, orig_zdotdir)
    }

    fn launch_importing(&self, mut settings: HostSettings) -> Launch {
        settings.shell.import.enabled = true;
        self.launch_inner(settings, None)
    }

    fn launch_inner(&self, mut settings: HostSettings, orig_zdotdir: Option<&Path>) -> Launch {
        settings.shell.program = Some(self.zsh.clone());
        let mut l = self.launcher().launch(&Effective::plain(settings));
        assert!(l.managed);
        // Don't inherit the test runner's ZDOTDIR.
        l.env.retain(|(k, _)| k != "GOATTY_ORIG_ZDOTDIR");
        if let Some(o) = orig_zdotdir {
            l.env.push(("GOATTY_ORIG_ZDOTDIR".into(), o.to_string_lossy().into_owned()));
        }
        l
    }

    /// A clean environment, as goattyd would hand to a new session.
    fn base_env(&self) -> Vec<(String, String)> {
        vec![
            ("HOME".into(), self.home.to_string_lossy().into_owned()),
            ("PATH".into(), self.home.join("sysbin").to_string_lossy().into_owned()),
            ("TERM".into(), "xterm-256color".into()),
            ("USER".into(), "tester".into()),
        ]
    }

    /// `zsh -l -i -c script` with the managed config.
    fn run(&self, launch: &Launch, script: &str) -> Output {
        detached(Command::new(&launch.program))
            .args(["-l", "-i", "-c", script])
            .env_clear()
            .envs(self.base_env())
            .envs(launch.env.iter().cloned())
            .current_dir(&self.home)
            .output()
            .unwrap()
    }

    fn trace(&self) -> Vec<String> {
        std::fs::read_to_string(self.home.join("trace")).unwrap_or_default().lines().map(str::to_owned).collect()
    }
}

/// Default settings with the syntax highlighting plugin off (the host's
/// distro copy would otherwise load in some tests and not in others).
fn no_highlighting() -> HostSettings {
    let mut s = HostSettings::default();
    s.edit_plugin("syntax-highlighting", |p| p.enabled = false);
    s
}

/// Whether the host has a distro copy at any of `builtin_id`'s `system_paths`.
fn has_system_copy(builtin_id: &str) -> bool {
    goatty_shell::builtins::get(builtin_id)
        .unwrap()
        .manifest()
        .packages
        .iter()
        .flat_map(|p| &p.system_paths)
        .any(|p| Path::new(p).is_file())
}

/// `cmd` in a session of its own: an interactive zsh (and the ones it
/// starts) must not take over the terminal `cargo test` runs in, or it
/// stops on SIGTTOU.
fn detached(mut cmd: Command) -> Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe and only changes the child.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd
}

fn exe(p: &Path, body: &str) {
    // Write and chmod in a short-lived child process so the test binary never
    // holds a write fd to the script while other test threads fork (ETXTBSY).
    let mut child =
        Command::new("sh").args(["-c", "cat > \"$1\" && chmod 0755 \"$1\"", "sh"]).arg(p).stdin(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(body.as_bytes()).unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "writing fake binary {} failed: {status}", p.display());
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// User startup files that log themselves to `$HOME/trace`.
const TRACE: &str = "print -r -- \"$NAME:${ZDOTDIR-unset}\" >> $HOME/trace\n";

fn traced(name: &str, extra: &str) -> String {
    format!("{}{extra}", TRACE.replace("$NAME", name))
}

#[test]
fn generated_files_parse() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh.clone());
    sb.launch(ZshSettings::default(), None);
    for f in [
        ".zshenv",
        ".zprofile",
        ".zshrc",
        "integration.zsh",
        "rc-guard.zsh",
        "settings.zsh",
        "aliases.zsh",
        "plugins-early.zsh",
        "plugins-line-editor.zsh",
        "plugins-prompt.zsh",
        "plugins.zsh",
        "plugins-last.zsh",
    ] {
        let out = Command::new(&zsh).arg("-n").arg(sb.dirs.zsh_dir().join(f)).output().unwrap();
        assert!(out.status.success(), "{f}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn default_startup_sources_user_env_not_rc() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.file(".zshenv", &traced("zshenv", "export FROM_ZSHENV=1\n"));
    sb.file(".zprofile", &traced("zprofile", "path=($HOME/userbin $path)\n"));
    sb.file(".zshrc", &traced("zshrc", ""));
    sb.file(".zlogin", &traced("zlogin", ""));
    std::fs::create_dir_all(&sb.dirs.config).unwrap();
    std::fs::write(sb.dirs.user_zshrc(), TRACE.replace("$NAME", "additions")).unwrap();

    let launch = sb.launch_with(no_highlighting(), None);
    let out = sb.run(
        &launch,
        "print -r -- \"Z=${ZDOTDIR-unset} E=$FROM_ZSHENV\"; goatty-status; zsh -c 'print -r -- nested=${ZDOTDIR-unset}'; goatty-setup",
    );
    let text = stdout(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.trim().is_empty(), "startup printed errors:\n{stderr}");

    // The user's files ran with their own (unset) ZDOTDIR; .zshrc didn't;
    // goatty's additions file did; .zlogin came from the user's dir after
    // goatty's .zshrc handed ZDOTDIR back.
    let trace = sb.trace();
    assert_eq!(&trace[..4], ["zshenv:unset", "zprofile:unset", "additions:unset", "zlogin:unset"], "{trace:?}");
    assert!(!trace.iter().any(|l| l.starts_with("zshrc")), "{trace:?}");

    assert!(text.contains("Z=unset E=1"), "{text}");
    assert!(text.contains("nested=unset"), "nested shells are plain zsh: {text}");
    let status = goatty_shell::doctor::parse_status(&text);
    let state = |n: &str| status.iter().find(|f| f.name == n).map(|f| f.state.clone());
    use goatty_shell::doctor::State;
    // Found through the PATH entry the user's .zprofile added.
    assert_eq!(state("starship"), Some(State::Ok(sb.home.join("userbin/starship").to_string_lossy().into_owned())));
    if matches!(state("fzf"), Some(State::Ok(_))) && has_system_copy("fzf-tab") {
        assert!(matches!(state("fzf-tab"), Some(State::Ok(_))));
    } else {
        assert_eq!(state("fzf-tab"), Some(State::Missing));
    }
    assert_eq!(state("syntax-highlighting"), Some(State::Off));
    assert!(matches!(state("integration"), Some(State::Ok(_))));

    // goatty-setup asks for exactly the missing default tools, never the
    // optional helpers (fd, bat, eza).
    let setup = trace.iter().find(|l| l.starts_with("goattyd ")).expect("goatty-setup ran goattyd");
    // Alphabetical, like `goatty-status`. autosuggestions is missing on
    // hosts without the distro plugin (CI), fzf where /usr/bin isn't
    // appended to PATH or has no fzf.
    let want: Vec<&str> = ["autosuggestions", "fzf", "fzf-tab"].into_iter().filter(|t| state(t) == Some(State::Missing)).collect();
    assert_eq!(setup, &format!("goattyd shell install -- {}", want.join(" ")));
}

/// goatty's completion functions are on `fpath`, and one added after the
/// completion dump was built is still found (the dump is dropped).
#[test]
fn completions_of_goatty_and_its_tools_load() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    use goatty_shell::completions;
    completions::write(&sb.dirs, "goattyd", "#compdef goattyd\n_arguments '1:cmd:(list stop)'\n").unwrap();
    let launch = sb.launch_with(no_highlighting(), None);
    let probe = "print -r -- \"goattyd=${_comps[goattyd]-none} demo=${_comps[demo]-none}\"";
    let out = sb.run(&launch, probe);
    assert!(String::from_utf8_lossy(&out.stderr).trim().is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout(&out).contains("goattyd=_goattyd demo=none"), "{}", stdout(&out));
    assert!(std::fs::read_dir(&sb.dirs.cache).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("zcompdump")));

    completions::write(&sb.dirs, "demo", "#compdef demo\n_files\n").unwrap();
    let out = sb.run(&launch, probe);
    assert!(stdout(&out).contains("goattyd=_goattyd demo=_demo"), "{}", stdout(&out));
}

/// On a cold start compinit builds its dump in the background, so `compdef`
/// doesn't exist yet while plugins and the user's additions load. Their
/// calls (docker's and tailscale's generated completions make one) are
/// queued and replayed once completion loads, not "command not found".
#[test]
fn compdef_before_background_compinit_is_replayed() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    std::fs::create_dir_all(sb.dirs.user_zshrc().parent().unwrap()).unwrap();
    std::fs::write(
        sb.dirs.user_zshrc(),
        "print -r -- \"deferred=${+functions[_goatty_finish_compinit]}\"\n_demo() { }\ncompdef _demo demo\n",
    )
    .unwrap();
    let launch = sb.launch_with(no_highlighting(), None);
    let probe = "(( ${+functions[_goatty_finish_compinit]} )) && _goatty_finish_compinit; print -r -- \"demo=${_comps[demo]-none}\"";
    let out = pty_session(&sb, &launch, &[probe]);
    assert!(out.contains("deferred=1"), "cold start defers compinit: {out:?}");
    assert!(!out.contains("command not found"), "{out:?}");
    assert!(out.contains("demo=_demo"), "{out:?}");
}

#[test]
fn zdotdir_set_by_user_zshenv_and_user_rc() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let xdg_zsh = sb.home.join(".config/zsh");
    // The common pattern: ~/.zshenv moves everything else to ~/.config/zsh.
    sb.file(".zshenv", &traced("zshenv", "export ZDOTDIR=$HOME/.config/zsh\n"));
    sb.file(".config/zsh/.zprofile", &traced("zprofile", ""));
    sb.file(".config/zsh/.zshrc", &traced("zshrc", "user_rc_var=1\n"));
    sb.file(".zprofile", &traced("wrong-zprofile", ""));

    let launch = sb.launch(ZshSettings { user_rc: true, ..Default::default() }, None);
    let out = sb.run(&launch, "print -r -- \"Z=$ZDOTDIR rc=$user_rc_var\"; zsh -c 'print -r -- nested=$ZDOTDIR'");
    let text = stdout(&out);
    let xdg = xdg_zsh.to_string_lossy();
    assert_eq!(sb.trace(), ["zshenv:unset".to_string(), format!("zprofile:{xdg}"), format!("zshrc:{xdg}")]);
    assert!(text.contains(&format!("Z={xdg} rc=1")), "user rc vars are global; ZDOTDIR restored: {text}");
    assert!(text.contains(&format!("nested={xdg}")), "{text}");
}

#[test]
fn orig_zdotdir_restored_without_user_env() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let mine = sb.home.join("myzsh");
    sb.file("myzsh/.zshenv", &traced("zshenv", ""));
    sb.file("myzsh/.zlogin", &traced("zlogin", ""));
    let launch = sb.launch(ZshSettings { user_env: false, ..Default::default() }, Some(&mine));
    let out = sb.run(&launch, "print -r -- Z=$ZDOTDIR");
    assert!(stdout(&out).contains(&format!("Z={}", mine.display())), "{}", stdout(&out));
    // .zshenv skipped (user_env off); .zlogin is zsh's own doing, from the
    // restored ZDOTDIR.
    assert_eq!(sb.trace(), [format!("zlogin:{}", mine.display())]);
}

/// Run an interactive session in a PTY, typing `input`, and return the output.
fn pty_session(sb: &Sandbox, launch: &Launch, input: &[&str]) -> String {
    let mut env = sb.base_env();
    env.extend(launch.env.iter().cloned());
    let mut cmd = ShellCommand::new(launch.program.clone(), launch.args.clone(), env);
    cmd.cwd = Some(sb.home.clone());
    let (pty, mut reader) = Pty::spawn(&cmd, TermSize::new(120, 40)).unwrap();
    let mut keys = pty.input().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut out = Vec::new();
    let wait_for = |needle: &[u8], out: &mut Vec<u8>| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !out.windows(needle.len()).any(|w| w == needle) {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(chunk) => out.extend(chunk),
                Err(_) => panic!("timed out waiting for {:?} in:\n{}", String::from_utf8_lossy(needle), String::from_utf8_lossy(out)),
            }
        }
    };
    // Each prompt ends with OSC 133;B.
    let mut prompts = 1;
    wait_for(b"\x1b]133;B", &mut out);
    for line in input {
        keys.write(format!("{line}\r").as_bytes()).unwrap();
        prompts += 1;
        let deadline = Instant::now() + Duration::from_secs(10);
        while out.windows(7).filter(|w| w == b"\x1b]133;B").count() < prompts {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(chunk) => out.extend(chunk),
                Err(_) => panic!("no prompt after {line:?}:\n{}", String::from_utf8_lossy(&out)),
            }
        }
    }
    keys.write(b"exit\r").unwrap();
    while let Ok(chunk) = rx.recv_timeout(Duration::from_secs(5)) {
        out.extend(chunk);
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn integration_marks_prompts_and_reports_cwd() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    std::fs::create_dir_all(sb.home.join("a b")).unwrap();
    let launch = sb.launch(ZshSettings::default(), None);
    let out = pty_session(&sb, &launch, &["cd 'a b'", "false"]);

    assert!(out.contains("\x1b]133;A"), "prompt start mark");
    assert!(out.contains("\x1b]133;C"), "command start mark");
    assert!(out.contains("\x1b]133;D;0\x07"), "cd succeeded");
    assert!(out.contains("\x1b]133;D;1\x07"), "false failed");
    let cwd = format!("{}/a%20b\x1b\\", sb.home.display());
    assert!(out.contains("\x1b]7;file://") && out.contains(&cwd), "OSC 7 with a percent-encoded path; got:\n{out:?}");
    // fzf-tab is missing and the hint isn't dismissed.
    assert!(out.contains("goatty-setup"), "missing-tools hint");
}

/// `copy` (#307) sends what it's given to the terminal as OSC 52, which
/// is how text from a shell on a remote host reaches the local clipboard.
#[test]
fn copy_sends_osc52_to_the_terminal() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.file("in.txt", "h\u{e9}llo\n\n");
    let launch = sb.launch(ZshSettings::default(), None);
    let out = pty_session(&sb, &launch, &["cat in.txt | copy", "goatty-copy -p in.txt", "copy </dev/null; print -r -- empty=$?"]);
    // Trailing newlines and non-ASCII bytes kept: base64 of "héllo\n\n".
    assert!(out.contains("\x1b]52;c;aMOpbGxvCgo=\x07"), "{out:?}");
    assert!(out.contains("\x1b]52;p;aMOpbGxvCgo=\x07"), "{out:?}");
    assert!(out.contains("copy: nothing to copy") && out.contains("empty=1"), "{out:?}");
}

/// `copy` stays yours when you have one; `goatty-copy` is always there.
#[test]
fn copy_leaves_your_own_copy_alone() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    std::fs::create_dir_all(sb.dirs.user_zshrc().parent().unwrap()).unwrap();
    std::fs::write(sb.dirs.user_zshrc(), "alias copy='print -r -- mine'\n").unwrap();
    let launch = sb.launch(ZshSettings::default(), None);
    let out = sb.run(&launch, "print -r -- \"alias=$aliases[copy] fn=${+functions[copy]} goatty=${+functions[goatty-copy]}\"");
    assert!(stdout(&out).contains("alias=print -r -- mine fn=0 goatty=1"), "{}", stdout(&out));
}

#[test]
fn transient_prompt_shrinks_accepted_prompts() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let mut settings = HostSettings::default();
    settings.prompt.transient = true;
    settings.prompt.character.error = "✗".into();
    let launch = sb.launch_with(settings, None);
    let mut sh = PtyShell::start(&sb, &launch);
    // Accepting a line redraws its prompt as the bold prompt character
    // (marked as a prompt), colored by the status that prompt showed.
    let after_false = sh.prompts() + 2;
    sh.input.write(b"false\r").unwrap();
    sh.wait_for(b"\x1b]133;A\x07\x1b[1m\x1b[32m\xe2\x9d\xaf");
    sh.wait_for(b"\x1b]133;D;1\x07");
    sh.wait_for_prompts(after_false);
    let after_true = sh.prompts() + 2;
    sh.input.write(b"true\r").unwrap();
    sh.wait_for("\x1b[31m✗".as_bytes());
    sh.wait_for(b"\x1b]133;D;0\x07");
    // The next prompt is the full one again (it shows the directory).
    sh.wait_for_prompts(after_true);
    let out = sh.text();
    let last = &out[out.rfind("\x1b]133;D;0").unwrap()..];
    assert!(last.contains('~'), "the full prompt is back: {last:?}");
    assert!(!out.contains("command not found") && !out.contains("no such"), "{out:?}");
    let _ = sh.input.write(b"exit\r");
}

/// #250: Tab on an empty line completes a command instead of inserting a
/// tab. (No fzf on the sandbox's PATH, so this is zsh's own menu, which asks
/// before listing all of PATH; fzf-tab gets the same matches.)
#[test]
fn tab_on_an_empty_line_completes_commands() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let launch = sb.launch_with(no_highlighting(), None);
    let mut sh = PtyShell::start(&sb, &launch);
    let start = sh.out.len();
    sh.input.write(b"\t").unwrap();
    sh.wait_for_from(start, b"possibilities");
    sh.input.write(b"n").unwrap();
    // The line stays empty: no tab was inserted.
    sh.run("print -r -- done");
    let typed = String::from_utf8_lossy(&sh.out[start..]).into_owned();
    assert!(!typed.contains('\t'), "no tab inserted: {typed:?}");
    // On a continuation line Tab still indents: the heredoc gets the tab.
    sh.input.write(b"cat <<EOF\r\tx\rEOF\r").unwrap();
    sh.wait_for(b"\tx\r\n");
    let _ = sh.input.write(b"exit\r");
}

/// #598: on a cold start Tab first loads completion through a stand-in
/// `expand-or-complete` widget. fzf-tab keeps a copy of the
/// `expand-or-complete` it finds when it loads and calls that copy on every
/// Tab, so a plugin loading at startup must see zsh's own widget, not the
/// stand-in, whose function is gone once completion has loaded. The user's
/// additions copy it the way fzf-tab does (the sandbox has no fzf-tab).
#[test]
fn tab_works_for_plugins_that_copy_the_completion_widget() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    std::fs::create_dir_all(sb.dirs.user_zshrc().parent().unwrap()).unwrap();
    std::fs::write(
        sb.dirs.user_zshrc(),
        "if [[ $widgets[expand-or-complete] == builtin ]]; then\n\
         \x20 zle -C .copied-complete .expand-or-complete _main_complete\n\
         else\n\
         \x20 zle -A expand-or-complete .copied-complete\n\
         fi\n\
         copied-tab() { zle .copied-complete }\n\
         zle -N copied-tab\n\
         goatty-tab-probe() { print -r -- probe-ran-$1 }\n",
    )
    .unwrap();
    let launch = sb.launch_with(no_highlighting(), None);
    let mut sh = PtyShell::start(&sb, &launch);
    // Load completion the way the next prompt or the first Tab would, then
    // bind Tab to the copy the way `enable-fzf-tab` does.
    sh.run("print -r -- deferred=${+functions[_goatty_finish_compinit]}; _goatty_finish_compinit; bindkey '^I' copied-tab");
    assert!(sh.text().contains("deferred=1"), "cold start defers compinit: {}", sh.text());
    sh.wait_for_idle();
    // Tab completes the function's name; running it shows that it did (the
    // echoed line itself can have color codes in the middle).
    for n in 1..=2 {
        let start = sh.out.len();
        sh.run(&format!("goatty-tab-pr\t{n}"));
        sh.wait_for_from(start, format!("probe-ran-{n}").as_bytes());
    }
    assert!(!sh.text().contains("No such shell function"), "{}", sh.text());
    let _ = sh.input.write(b"exit\r");
}

/// #598: compinit writes its dump with the umask, and a dump group or others
/// can write isn't trusted, so under a umask of 002 (Ubuntu's default for
/// systemd user services) every shell rebuilt completion and loaded it late.
/// The dump is made private, so the next shell loads it right away.
#[test]
fn completion_dump_is_trusted_under_a_umask_of_002() {
    use std::os::unix::fs::PermissionsExt;
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.file(".zshenv", "umask 002\n");
    let launch = sb.launch_with(no_highlighting(), None);
    // A cold interactive shell builds the dump in the background.
    let out = pty_session(&sb, &launch, &["print -r -- umask=$(umask) deferred=${+functions[_goatty_finish_compinit]}"]);
    assert!(out.contains("umask=002 deferred=1"), "{out:?}");
    let path = wait_for_dump(&sb);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o022, 0, "{} is {mode:o}", path.display());

    // The next one uses it.
    let out = pty_session(&sb, &launch, &["print -r -- deferred=${+functions[_goatty_finish_compinit]}"]);
    assert!(out.contains("deferred=0"), "{out:?}");

    // The foreground build (`zsh -c`) makes it private too.
    std::fs::remove_file(&path).unwrap();
    let out = sb.run(&launch, "true");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o022, 0, "{} is {mode:o} after a foreground build", path.display());
}

/// The completion dump in the sandbox's cache, once a build published it.
fn wait_for_dump(sb: &Sandbox) -> PathBuf {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let found = std::fs::read_dir(&sb.dirs.cache).into_iter().flatten().flatten().map(|e| e.path()).find(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("zcompdump-") && !name.contains(".tmp.") && !name.ends_with(".fpath") && !name.ends_with(".zwc")
        });
        // The stamp comes last.
        if let Some(p) = found.filter(|p| p.with_file_name(format!("{}.fpath", p.file_name().unwrap().to_string_lossy())).exists()) {
            return p;
        }
        assert!(Instant::now() < deadline, "no zcompdump in {}", sb.dirs.cache.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// #704: a reload keeps the shell's pid (exec), so a shell reloaded while its
/// background build of the completion dump still ran started a second build
/// under the same `$$`. Both wrote one temporary file: the second emptied it,
/// the first went on at its old offset, and the hole of NUL bytes between was
/// published and compiled.
#[test]
fn a_reload_during_the_completion_build_leaves_a_whole_dump() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    // zsh's compdump, with the overlap made certain: the first build stops
    // half way until the second has opened its file, and the second writes
    // nothing until the test has looked at what the first published.
    sb.file(
        "fns/compdump",
        r##"emulate -L zsh
local f=${_comp_dumpfile}.$HOST.$$ fd
wait_for() { while [[ ! -e $HOME/$1 ]]; do /bin/sleep 0.01; done }
if command mkdir $HOME/first 2>/dev/null; then
  exec {fd}>$f
  print -u $fd "#files: 1\tversion: $ZSH_VERSION\n# ${(l:9000::x:)}"
  : >| $HOME/first-half
  wait_for second-open
else
  exec {fd}>$f
  : >| $HOME/second-open
  wait_for go
fi
print -u $fd "autoload -Uz _complete _main_complete"
exec {fd}>&-
mv -f -- $f ${f%.$HOST.$$}
"##,
    );
    sb.file(".zshenv", "fpath=($HOME/fns $fpath)\n");
    let launch = sb.launch_with(no_highlighting(), None);
    let mut sh = PtyShell::start(&sb, &launch);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sb.home.join("first-half").exists() {
        assert!(Instant::now() < deadline, "the background build never started:\n{}", sh.text());
        std::thread::sleep(Duration::from_millis(10));
    }
    // Not `run`: its next prompt is the reloaded shell's.
    let n = sh.prompts();
    sh.input.write(b"goatty-reload\r").unwrap();
    sh.wait_for_prompts(n + 1);
    let dump = wait_for_dump(&sb);
    let bytes = std::fs::read(&dump).unwrap();
    sb.file("go", "");
    assert!(!bytes.contains(&0), "{} NUL bytes in {}", bytes.iter().filter(|b| **b == 0).count(), dump.display());
    let _ = sh.input.write(b"exit\r");
}

/// #704: a damaged dump that looks current broke completion in every new
/// shell until it was a day old. Such a shell rebuilds it instead, silently.
#[test]
fn a_damaged_completion_dump_is_rebuilt() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let launch = sb.launch_with(no_highlighting(), None);
    let probe = "print -r -- complete=${+functions[_complete]} comps=$(( ${#_comps} > 100 ))";
    let out = sb.run(&launch, probe);
    assert!(stdout(&out).contains("complete=1 comps=1"), "{out:?}");
    let dump = wait_for_dump(&sb);

    // The bytes the issue had: NULs in place of the autoloads. The compiled
    // copy has them too, and zsh reads that one, whatever the text says.
    let whole = std::fs::read(&dump).unwrap();
    let at = whole.windows(13).position(|w| w == b"\nautoload -Uz").unwrap() + 1;
    let mut bad = whole.clone();
    bad[at..].fill(0);
    let name = dump.file_name().unwrap().to_string_lossy().into_owned();
    std::fs::write(&dump, &bad).unwrap();
    let _ = std::fs::remove_file(dump.with_file_name(format!("{name}.zwc")));
    let compiled = Command::new(&sb.zsh).args(["-fc", "zcompile -U -- $1", "zsh"]).arg(&dump).status().unwrap();
    assert!(compiled.success());
    std::fs::write(&dump, &whole).unwrap();
    let zwc = std::fs::File::open(dump.with_file_name(format!("{name}.zwc"))).unwrap();
    zwc.set_modified(SystemTime::now()).unwrap();

    for _ in 0..2 {
        let out = pty_session(&sb, &launch, &[probe]);
        assert!(out.contains("complete=1 comps=1"), "{out:?}");
        assert!(!out.contains("command too long"), "{out:?}");
    }
    // Repaired for shells that don't check, too.
    let direct = Command::new(&sb.zsh)
        .args(["-fc", "zmodload zsh/complist; source $1; print -r -- complete=${+functions[_complete]}", "zsh"])
        .arg(&dump)
        .output()
        .unwrap();
    assert!(stdout(&direct).contains("complete=1"), "{direct:?}");
}

#[test]
fn dismissed_hint_stays_quiet() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    std::fs::create_dir_all(&sb.dirs.state).unwrap();
    std::fs::write(sb.dirs.hint_marker(), "").unwrap();
    let launch = sb.launch(ZshSettings::default(), None);
    let out = pty_session(&sb, &launch, &[]);
    assert!(!out.contains("goatty-setup"), "{out:?}");
}

#[test]
fn hint_stays_quiet_in_sessions_of_a_window_that_offers_the_setup() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let mut launch = sb.launch(ZshSettings::default(), None);
    goatty_shell::setup::gui_offers_setup(&mut launch);
    let out = pty_session(&sb, &launch, &["echo gui=${GOATTY_GUI_SETUP-unset}"]);
    assert!(!out.contains("goatty-setup"), "{out:?}");
    assert!(out.contains("gui=unset"), "programs don't inherit the marker: {out:?}");
}

#[test]
fn hint_stays_quiet_once_the_gui_offered_the_install() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    std::fs::create_dir_all(&sb.dirs.state).unwrap();
    std::fs::write(sb.dirs.offer_marker(), "").unwrap();
    let launch = sb.launch(ZshSettings::default(), None);
    let out = pty_session(&sb, &launch, &[]);
    assert!(!out.contains("goatty-setup"), "{out:?}");
}

/// An interactive managed shell in a PTY, driven prompt by prompt.
struct PtyShell {
    pty: Pty,
    input: PtyInput,
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    out: Vec<u8>,
}

impl PtyShell {
    fn start(sb: &Sandbox, launch: &Launch) -> Self {
        let mut sh = Self::spawn(sb, launch);
        sh.wait_for_prompts(1);
        sh.wait_for_idle();
        sh
    }

    /// The shell, still starting.
    fn spawn(sb: &Sandbox, launch: &Launch) -> Self {
        let mut env = sb.base_env();
        env.extend(launch.env.iter().cloned());
        let mut cmd = ShellCommand::new(launch.program.clone(), launch.args.clone(), env);
        cmd.cwd = Some(sb.home.clone());
        let (pty, mut reader) = Pty::spawn(&cmd, TermSize::new(120, 40)).unwrap();
        let input = pty.input().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self { pty, input, rx, out: Vec::new() }
    }

    fn prompts(&self) -> usize {
        self.out.windows(7).filter(|w| w == b"\x1b]133;B").count()
    }

    /// Wait until `n` prompts have been shown in total.
    fn wait_for_prompts(&mut self, n: usize) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.prompts() < n {
            match self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(chunk) => self.out.extend(chunk),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    let exit = self.pty.try_wait();
                    panic!(
                        "pty closed while waiting for prompt {n} (exit={exit:?}, prompts={}):\n{:?}",
                        self.prompts(),
                        String::from_utf8_lossy(&self.out)
                    );
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let exit = self.pty.try_wait();
                    panic!(
                        "waiting for prompt {n} (timeout, exit={exit:?}, prompts={}):\n{:?}",
                        self.prompts(),
                        String::from_utf8_lossy(&self.out)
                    );
                }
            }
        }
    }

    /// Wait until zsh has entered zle and is blocked reading input for the
    /// latest prompt, avoiding the brief window right after `133;B` where
    /// `zlecore` resets `errflag` before reading. zle must also have put the
    /// pty in raw mode: bytes written while it is still canonical go through
    /// the kernel's line editing, where DEL erases the Esc of Esc+Backspace
    /// before zle sees it (#360).
    fn wait_for_idle(&mut self) {
        let start = self.out.windows(7).rposition(|w| w == b"\x1b]133;B").unwrap_or(0);
        self.wait_for_from(start, b"\x1b[?2004h");
        self.wait_until_reading_keys();
    }

    /// Waits (up to 2s) until the shell has the pty out of canonical mode and
    /// is blocked reading it. On macOS there's no wchan, so it settles briefly.
    fn wait_until_reading_keys(&self) {
        let wchan = self.pty.pid().map(|pid| format!("/proc/{pid}/wchan")).filter(|w| Path::new(w).exists());
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let blocked = wchan.as_ref().is_none_or(|wchan| {
                std::fs::read_to_string(wchan).is_ok_and(|w| {
                    let w = w.trim();
                    !w.is_empty() && w != "0"
                })
            });
            if blocked && self.raw_mode() {
                if wchan.is_none() {
                    std::thread::sleep(Duration::from_millis(50));
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Whether the pty is out of canonical mode (zle reads keys itself).
    fn raw_mode(&self) -> bool {
        use std::os::fd::AsRawFd;
        let mut t = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: the master fd stays open for the borrow, and `t` is only
        // read after `tcgetattr` reports that it filled it in.
        unsafe { libc::tcgetattr(self.pty.master_fd().as_raw_fd(), t.as_mut_ptr()) == 0 && t.assume_init().c_lflag & libc::ICANON == 0 }
    }

    fn wait_for(&mut self, needle: &[u8]) {
        self.wait_for_from(0, needle);
    }

    fn wait_for_from(&mut self, start: usize, needle: &[u8]) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.out[start..].windows(needle.len()).any(|w| w == needle) {
            match self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(chunk) => self.out.extend(chunk),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!(
                    "pty closed ({:?}) while waiting for {:?}:\n{}",
                    self.pty.try_wait(),
                    String::from_utf8_lossy(needle),
                    String::from_utf8_lossy(&self.out)
                ),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    panic!("waiting for {:?}:\n{}", String::from_utf8_lossy(needle), String::from_utf8_lossy(&self.out))
                }
            }
        }
    }

    /// Type `line` + Enter and wait for the next idle prompt.
    fn run(&mut self, line: &str) {
        let n = self.prompts() + 1;
        self.input.write(format!("{line}\r").as_bytes()).unwrap();
        self.wait_for_prompts(n);
        self.wait_for_idle();
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }
}

#[test]
fn reloads_on_request() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let launch = sb.launch(ZshSettings::default(), None);
    let svc = goatty_shell::HostService::new(Launcher::new(Some(sb.dirs.clone()), None), None);
    let mut sh = PtyShell::start(&sb, &launch);
    let pid = sh.pty.pid().unwrap();
    svc.track_shell(pid);

    // Idle at an empty prompt: reloads right away (same pid: exec).
    sh.run("x=1");
    let n = sh.prompts();
    assert_eq!(svc.reload_shells().unwrap(), 1);
    sh.wait_for_prompts(n + 1);
    sh.wait_for_idle();
    sh.run("print -r -- X=${x:-unset} P=$$");
    assert!(sh.text().contains(&format!("X=unset P={pid}")), "{}", sh.text());

    // Busy: reloads once the command is done.
    sh.run("y=1");
    let n = sh.prompts();
    let offset = sh.out.len();
    sh.input.write(b"while [[ ! -e $HOME/busy-done ]]; do /bin/sleep 0.02; done\r").unwrap();
    sh.wait_for_from(offset, b"\x1b]133;C");
    assert_eq!(svc.reload_shells().unwrap(), 1);
    assert_eq!(sh.prompts(), n, "no reload while a command is running");
    sb.file("busy-done", "");
    sh.wait_for_prompts(n + 1);
    sh.wait_for_idle();
    sh.run("print -r -- Y=${y:-unset}");
    assert!(sh.text().contains("Y=unset"), "{}", sh.text());

    // Something typed but not entered: left alone until Enter. The signal
    // still arrives quickly; give slow runners a moment instead of a fixed
    // sleep, and assert it stayed untouched after that.
    sh.run("z=1");
    let n = sh.prompts();
    let offset = sh.out.len();
    sh.input.write(b"print -r -- typed").unwrap();
    sh.wait_for_from(offset, b"typed");
    assert_eq!(svc.reload_shells().unwrap(), 1);
    let deadline = Instant::now() + Duration::from_secs(3);
    while sh.prompts() == n && Instant::now() < deadline {
        match sh.rx.recv_timeout(Duration::from_millis(50)) {
            Ok(chunk) => sh.out.extend(chunk),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("pty closed ({:?}) while typing:\n{}", sh.pty.try_wait(), sh.text());
            }
        }
    }
    assert_eq!(sh.prompts(), n, "no reload while typing");
    sh.run("");
    sh.run("print -r -- Z=${z:-unset}");
    assert!(sh.text().contains("Z=unset"), "{}", sh.text());

    // Background jobs: only a reminder, the shell keeps its state.
    sh.run("w=1; /bin/sleep 30 &");
    let n = sh.prompts();
    assert_eq!(svc.reload_shells().unwrap(), 1);
    sh.wait_for_prompts(n + 1);
    sh.wait_for_idle();
    // `wait`: or zsh may report the killed job while it sets up the next
    // prompt, and draws that again without turning bracketed paste on.
    sh.run("print -r -- W=${w:-unset}; kill %1; wait %1");
    let text = sh.text();
    assert!(text.contains("once your jobs are done") && text.contains("W=1"), "{text}");

    // Gone: no longer signaled.
    sh.input.write(b"exit\r").unwrap();
    while sh.rx.recv_timeout(Duration::from_secs(2)).is_ok() {}
    let _ = sh.pty.try_wait();
    svc.untrack_shell(pid);
    assert_eq!(svc.reload_shells().unwrap(), 0);
}

/// The reload signal can land in the middle of a pattern match (syntax
/// highlighting and autosuggestions do many per key). A pattern the trap
/// compiles then overwrites the interrupted one and crashes zsh (#694).
#[test]
fn reload_request_during_a_pattern_match() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    // The widget stands in for the plugins, which CI doesn't have. zsh
    // compiles a function's patterns the first time they run, so it defines
    // the trap again and again to make every signal count.
    std::fs::create_dir_all(sb.dirs.user_zshrc().parent().unwrap()).unwrap();
    std::fs::write(
        sb.dirs.user_zshrc(),
        r#"
zmodload zsh/datetime zsh/parameter
match-a-lot() {
  # Never matches, so zsh backtracks for a while. In a variable, or zsh would
  # keep the compiled pattern and not share the buffer.
  local s=${(l:200::typed words :)} p='*(typed|other)*[0-9]' trap=$functions[TRAPURG]
  float end=$((EPOCHREALTIME + 2))
  while (( EPOCHREALTIME < end )); do
    functions[TRAPURG]=$trap
    [[ $s == $~p ]]
  done
  BUFFER="print -r -- survived"
}
zle -N match-a-lot
bindkey '^X^G' match-a-lot
"#,
    )
    .unwrap();
    let launch = sb.launch(ZshSettings::default(), None);
    let mut sh = PtyShell::start(&sb, &launch);
    let pid = sh.pty.pid().unwrap() as libc::pid_t;
    let n = sh.prompts();
    let offset = sh.out.len();
    sh.input.write(b"typed").unwrap();
    sh.wait_for_from(offset, b"typed");
    sh.input.write(b"\x18\x07").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        // SAFETY: plain kill(2) on our own child, which isn't reaped before
        // `sh` is dropped, so the pid can't have been reused.
        unsafe { libc::kill(pid, libc::SIGURG) };
        std::thread::sleep(Duration::from_micros(200));
    }
    sh.wait_for_from(offset, b"survived");
    assert_eq!(sh.prompts(), n, "no reload while typing");
    sh.run("");
    assert!(sh.text().contains("\x1b]133;C\x07survived\r\n"), "{}", sh.text());
}

/// Installed plugins load in a real managed shell: aliases with setting
/// arguments, variables, a generated config file, the plugin's own code
/// (seeing its settings), and `goatty-status` reporting them, including a
/// plugin whose required command is missing.
#[test]
fn plugins_load_in_a_real_shell() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let plugin = |id: &str, toml: &str, files: &[(&str, &str)]| {
        let dir = sb.home.join("plugins-src").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.toml"), toml).unwrap();
        for (rel, text) in files {
            std::fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
            std::fs::write(dir.join(rel), text).unwrap();
        }
        dir
    };
    let meow = plugin(
        "meow",
        r#"
schema = 1
id = "meow"
name = "Meow"
version = "1.0.0"
summary = "cat, with options"
publisher = "tests"
[requires]
commands = ["cat"]
[[setting]]
id = "numbers"
label = "Number lines"
type = "bool"
default = true
arg = "-n"
[[setting]]
id = "mode"
label = "Mode"
type = "choice"
default = "purr"
choices = [{ value = "purr", label = "Purr" }, { value = "hiss", label = "Hiss" }]
[[alias]]
name = "meow"
command = "cat"
args = ["{args}"]
[[env]]
name = "MEOW_MODE"
value = "it's {mode}"
[[file]]
name = "meowrc"
env = "MEOW_CONFIG"
lines = ["mode={mode}", "{numbers.arg}"]
[zsh]
init = "zsh/init.zsh"
[permissions]
shell-code = "defines the greet function the plugin is about"
"#,
        &[("zsh/init.zsh", "typeset -g _meow=\"${goatty_settings[mode]}:$+goatty_settings\"\ngreet() { print -r -- \"greet:$_meow\" }\n")],
    );
    let ghost = plugin(
        "ghost",
        "schema = 1\nid = \"ghost\"\nname = \"Ghost\"\nversion = \"1.0.0\"\nsummary = \"needs a missing command\"\npublisher = \"tests\"\n[requires]\ncommands = [\"ghost-cmd\"]\n[[alias]]\nname = \"boo\"\ncommand = \"ghost-cmd\"\n",
        &[],
    );
    let none = goatty_plugin::fetch::Fixed::default();
    let p = goatty_shell::plugins::Plugins { dirs: &sb.dirs, fetch: &none, builtin: &[] };
    for dir in [&meow, &ghost] {
        let c = goatty_shell::plugins::Candidate::local(dir).unwrap();
        let plan = p.plan(&c, &HostSettings::default()).unwrap();
        p.install(&c, &plan.digest, &HostSettings::default()).unwrap();
    }

    let launch = sb.launch_with(no_highlighting(), None);
    let out = sb.run(
        &launch,
        "print -r -- \"alias=$aliases[meow] mode=$MEOW_MODE boo=${+aliases[boo]}\"; command cat -- \"$MEOW_CONFIG\"; greet; print -r -- after=${+goatty_settings}; goatty-status",
    );
    let text = stdout(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.trim().is_empty(), "startup printed errors:\n{stderr}");
    assert!(text.contains("alias=cat -n mode=it's purr boo=0"), "{text}");
    assert!(text.contains("mode=purr\n-n\n"), "generated config file: {text}");
    assert!(text.contains("greet:purr:1"), "init code saw its settings: {text}");
    assert!(text.contains("after=0"), "settings are unset after the init code: {text}");
    let status = goatty_shell::doctor::parse_status(&text);
    let state = |n: &str| status.iter().find(|f| f.name == n).map(|f| f.state.clone());
    use goatty_shell::doctor::State;
    assert!(matches!(state("plugin:meow"), Some(State::Ok(d)) if d.ends_with("/cat")), "{status:?}");
    assert_eq!(state("plugin:ghost"), Some(State::Missing));
}

/// The built-in plugins in a real shell (#98, #165): fzf, then fzf-tab
/// (so Tab is fzf-tab's), then autosuggestions; fzf's options file, fd as
/// its file list and the previews; fzf-tab found through a managed copy;
/// a setting reaching its plugin's init; the fallback prompt with Starship
/// turned off (reported as off).
#[test]
fn builtin_plugins_load_in_their_slots() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let sysbin = sb.home.join("sysbin");
    exe(
        &sysbin.join("fzf"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo '0.74.5'; exit 0; }
[ \"$1\" = --zsh ] && echo 'fzf_w() { :; }; zle -N fzf_w; bindkey \"^R\" fzf_w; bindkey \"^T\" fzf_w; bindkey \"^I\" fzf_w'\n",
    );
    exe(&sysbin.join("fd"), "#!/bin/sh\n[ \"$1\" = --version ] && { echo 'fd 10.2.0'; exit 0; }\n");
    exe(&sysbin.join("bat"), "#!/bin/sh\n[ \"$1\" = --version ] && { echo 'bat 0.25.0'; exit 0; }\n");
    // goatty's own copies: autosuggestions laid out like the old tool
    // installer did, fzf-tab like a plugin install does.
    let managed = |pkg: &str, root: &str, file: &str, code: &str| {
        let root = sb.dirs.tools_dir().join(pkg).join(root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(file), code).unwrap();
        std::fs::create_dir_all(sb.dirs.plugins_dir()).unwrap();
        std::os::unix::fs::symlink(&root, sb.dirs.plugins_dir().join(pkg)).unwrap();
    };
    managed(
        "autosuggestions",
        "0.7.1/zsh-autosuggestions-0.7.1",
        "zsh-autosuggestions.zsh",
        "typeset -g fake_suggest=\"${(j:,:)ZSH_AUTOSUGGEST_STRATEGY}\"\n",
    );
    managed("fzf-tab", "1.3.0/fzf-tab-1.3.0", "fzf-tab.plugin.zsh", "ftb_w() { :; }; zle -N ftb_w; bindkey '^I' ftb_w\n");

    let mut settings = no_highlighting();
    settings.edit_plugin("autosuggestions", |p| {
        p.settings.insert("strategy".into(), "history".into());
    });
    settings.edit_plugin("starship", |p| p.enabled = false);
    let launch = sb.launch_with(settings, None);
    let out = pty_session(
        &sb,
        &launch,
        &[
            "bindkey '^R'; bindkey '^T'; bindkey '^I'",
            "[[ $PROMPT == *'%F{blue}%~%f'* ]] && p=fallback; print -r -- strat=${(j:,:)ZSH_AUTOSUGGEST_STRATEGY} suggest=$fake_suggest prompt=$p",
            "goatty-status",
        ],
    );
    // The variables in a clean environment (the PTY inherits the test's).
    let vars = stdout(&sb.run(
        &launch,
        "print -r -- \"cmd=[$FZF_DEFAULT_COMMAND] alt=[$FZF_ALT_C_COMMAND] topts=[$FZF_CTRL_T_OPTS]\"; [[ -r $FZF_DEFAULT_OPTS_FILE ]] && print -r -- rc=${FZF_DEFAULT_OPTS_FILE:t}; \
         zstyle -L ':completion:*' menu; zstyle -L ':fzf-tab:complete:*:*' fzf-preview",
    ));
    let host_tab = has_system_copy("fzf-tab");
    assert!(out.contains("\"^R\" fzf_w") && out.contains("\"^T\" fzf_w"), "{out}");
    if !host_tab {
        assert!(out.contains("\"^I\" ftb_w"), "fzf-tab loads after fzf and takes Tab: {out}");
    }
    let host_copy = has_system_copy("autosuggestions");
    assert!(out.contains("strat=history "), "the plugin's setting reached it: {out}");
    if !host_copy {
        assert!(out.contains("suggest=history "), "the managed copy loaded after its options were set: {out}");
    }
    assert!(out.contains("prompt=fallback"), "goatty's fallback prompt: {out}");
    let fd = "fd --strip-cwd-prefix --hidden --follow --exclude .git";
    assert!(vars.contains(&format!("cmd=[{fd} --type f] alt=[{fd} --type d]")), "fd lists the files: {vars}");
    assert!(vars.contains("topts=['--preview=bat --color=always"), "Ctrl+T previews files with bat: {vars}");
    assert!(vars.contains("rc=fzfrc"), "goatty's fzf options: {vars}");
    assert!(vars.contains("zstyle ':completion:*' menu no"), "fzf-tab replaces the menu: {vars}");
    assert!(vars.contains("elif [[ -f $realpath ]]; then bat --color=always"), "file previews with bat: {vars}");
    assert!(out.contains("starship\toff"), "{out}");
    assert!(out.contains("syntax-highlighting\toff"), "{out}");
    assert!(out.contains("fzf\tok\t") && out.contains("fzf-tab\tok\t"), "{out}");
    assert!(out.contains(&format!("helper:fd\tok\t{}", sysbin.join("fd").display())), "{out}");
    assert!(out.contains("helper:bat\tok\t"), "{out}");
    assert!(!out.contains("atuin"), "{out}");
}

/// #615: fzf-tab adds the keys typed after Tab to fzf's query with
/// `dd iflag=nonblock < /dev/tty`. uutils' dd ignores nonblock and waits for
/// a key, so Tab hung and the key that woke it became a query matching
/// nothing. The fzf-tab plugin reads those keys itself, without blocking and
/// whatever dd the host has. The stand-in fzf-tab loads and reads typeahead
/// the way fzf-tab 1.3.0 does (`lib/-ftb-fzf`, autoloaded, run in `$(…)`);
/// the stand-in dd waits for a key.
#[test]
fn fzf_tab_does_not_wait_for_a_key() {
    let Some(zsh) = zsh() else { return };
    if has_system_copy("fzf-tab") {
        return; // The host's fzf-tab would load instead of the stand-in.
    }
    let sb = Sandbox::new(zsh);
    let sysbin = sb.home.join("sysbin");
    exe(&sysbin.join("fzf"), "#!/bin/sh\n[ \"$1\" = --version ] && { echo '0.74.5'; exit 0; }\nexit 0\n");
    // Waits for a key and prints it, like uutils' dd with iflag=nonblock.
    exe(&sysbin.join("dd"), "#!/bin/sh\nexec head -c 1\n");
    let root = sb.dirs.tools_dir().join("fzf-tab/1.3.0/fzf-tab-1.3.0");
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::write(
        root.join("fzf-tab.plugin.zsh"),
        "FZF_TAB_HOME=${0:A:h}\n\
         fpath+=($FZF_TAB_HOME/lib)\n\
         autoload -Uz -- -ftb-fzf\n\
         ftb_w() {\n\
         \x20 local _ftb_query=q got\n\
         \x20 got=$(print -rl -- a b | -ftb-fzf)\n\
         \x20 BUFFER=\"print -r -- ftb:$got:done\"\n\
         \x20 zle accept-line\n\
         }\n\
         zle -N ftb_w; bindkey '^I' ftb_w\n",
    )
    .unwrap();
    // fzf-tab 1.3.0's typeahead read, as it is.
    std::fs::write(
        root.join("lib/-ftb-fzf"),
        "local dd='gdd'\n\
         if (( ${+commands[$dd]} == 0 )) ; then\n  dd='dd'\nfi\n\
         if (( ${+commands[$dd]} == 0 )) ; then\n  dd='true'\nfi\n\
         _ftb_query=\"${_ftb_query}$(command \"$dd\" bs=1G count=1 status=none iflag=nonblock < /dev/tty 2>/dev/null)\" || true\n\
         print -rn -- $_ftb_query\n",
    )
    .unwrap();
    std::fs::create_dir_all(sb.dirs.plugins_dir()).unwrap();
    std::os::unix::fs::symlink(&root, sb.dirs.plugins_dir().join("fzf-tab")).unwrap();

    let launch = sb.launch_with(no_highlighting(), None);
    let mut sh = PtyShell::start(&sb, &launch);
    sh.run("bindkey '^I'; whence -w -- -ftb-fzf");
    assert!(sh.text().contains("\"^I\" ftb_w"), "the stand-in fzf-tab has Tab: {}", sh.text());
    // Nothing typed after Tab: fzf opens right away (the stand-in dd would
    // wait for the next key).
    let (start, n) = (sh.out.len(), sh.prompts() + 1);
    sh.input.write(b"\t").unwrap();
    sh.wait_for_from(start, b"ftb:q:done");
    sh.wait_for_prompts(n);
    sh.wait_for_idle();
    // A key typed right after Tab still reaches the query.
    let (start, n) = (sh.out.len(), sh.prompts() + 1);
    sh.input.write(b"\tz").unwrap();
    sh.wait_for_from(start, b"ftb:qz:done");
    sh.wait_for_prompts(n);
    sh.wait_for_idle();
    // Only fzf-tab's subshell sees the swapped dd.
    sh.run("print -r -- gdd=${+commands[gdd]} ftb=$(whence -w -- -ftb-fzf)");
    assert!(sh.text().contains("gdd=0 ftb=-ftb-fzf: function"), "{}", sh.text());
    let _ = sh.input.write(b"exit\r");
}

/// #708: fzf-tab makes its menu as high as its matches plus 2 lines, and a
/// preview below the list left none of them for the matches. A menu with a
/// preview gets a minimum height; one without stays small; in a terminal too
/// short for both, a preview below starts hidden. Looks the styles up the way
/// fzf-tab 1.3.0's `-ftb-fzf` does (same locals, same order).
#[test]
fn fzf_tab_leaves_room_for_the_matches_next_to_a_preview() {
    let Some(zsh) = zsh() else { return };
    let init = Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/fzf-tab/zsh/init.zsh");
    let script = r#"
        typeset -A goatty_settings=(previews false)
        source $1
        menu() {
          local fzf_preview=$1 fzf_min_height
          local -a fzf_flags=(--mine)
          zstyle -s ':fzf-tab:complete:cd:argument-rest' fzf-min-height fzf_min_height || fzf_min_height=unset
          print -r -- "$LINES:$fzf_min_height:$fzf_flags"
        }
        LINES=30; menu 'eza $realpath'; menu ''
        LINES=8; menu 'eza $realpath'; menu ''
        zstyle ':fzf-tab:*' fzf-min-height 20; menu 'eza $realpath'
    "#;
    let out = Command::new(zsh).args(["-fc", script, "zsh"]).arg(init).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "30:12:--mine\n30:0:--mine\n\
         8:12:--mine --preview-window=right:60%,border-left,wrap,<80(hidden)\n8:0:--mine\n\
         8:20:--mine\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// #599: a system fzf older than goatty's plugin needs (0.48: `fzf --zsh`,
/// --walker; Ubuntu 24.04 ships 0.44) gives way to goatty's own copy, put
/// first on PATH; without one, the fzf plugin stays off.
#[test]
fn a_too_old_system_fzf_gives_way_to_goattys_copy() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    exe(&sb.home.join("sysbin/fzf"), "#!/bin/sh\necho \"$*\" >> \"$HOME/fzf-calls\"\n[ \"$1\" = --version ] && echo '0.44.1 (debian)'\n");
    let mut settings = no_highlighting();
    settings.edit_plugin("fzf-tab", |p| p.enabled = false);
    let launch = sb.launch_with(settings, None);
    let probe = "print -r -- \"fzf=[${commands[fzf]-}] old=[${_goatty_too_old[fzf]-}]\"; goatty-status";

    let out = sb.run(&launch, probe);
    let text = stdout(&out);
    assert!(String::from_utf8_lossy(&out.stderr).trim().is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("old=[0.44.1]") && text.contains("\nfzf\tmissing"), "{text}");
    // The next shell knows the version without starting fzf.
    let text = stdout(&sb.run(&launch, probe));
    assert!(text.contains("old=[0.44.1]"), "{text}");
    let calls = std::fs::read_to_string(sb.home.join("fzf-calls")).unwrap();
    assert_eq!(calls, "--version\n", "asked once, then read from the versions file");

    let own = sb.dirs.tools_dir().join("fzf/0.74.5");
    std::fs::create_dir_all(&own).unwrap();
    exe(&own.join("fzf"), "#!/bin/sh\necho managed\n");
    std::fs::create_dir_all(sb.dirs.bin_dir()).unwrap();
    std::os::unix::fs::symlink(own.join("fzf"), sb.dirs.bin_dir().join("fzf")).unwrap();
    let text = stdout(&sb.run(&launch, probe));
    let want = std::fs::canonicalize(&own).unwrap().join("fzf");
    assert!(text.contains(&format!("fzf=[{}] old=[]", want.display())), "{text}");
    assert!(text.contains(&format!("\nfzf\tok\t{}", want.display())), "{text}");
}

/// fzf's variables: yours win, set before goatty's plugins load (here in
/// the environment, like a .zshenv export); goatty's own from the shell a
/// goatty-reload replaced are replaced again; fd missing and previews off
/// fall back to fzf's own directory walker.
#[test]
fn fzf_keeps_your_variables_and_replaces_its_own() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    exe(&sb.home.join("sysbin/fzf"), "#!/bin/sh\n[ \"$1\" = --version ] && { echo '0.74.5'; exit 0; }\n");
    let mut settings = no_highlighting();
    settings.edit_plugin("fzf", |p| {
        p.settings.insert("previews".into(), false.into());
        p.settings.insert("hidden_files".into(), false.into());
    });
    settings.edit_plugin("fzf-tab", |p| p.enabled = false);
    let mut launch = sb.launch_with(settings, None);
    launch.env.extend([
        ("FZF_DEFAULT_COMMAND".to_string(), "goatty-old".to_string()),
        ("_goatty_fzf_FZF_DEFAULT_COMMAND".into(), "goatty-old".into()),
        ("FZF_DEFAULT_OPTS_FILE".into(), String::new()),
    ]);
    let out = sb.run(
        &launch,
        "print -r -- \"cmd=[$FZF_DEFAULT_COMMAND] file=[${FZF_DEFAULT_OPTS_FILE-unset}] t=[$FZF_CTRL_T_OPTS] c=[$FZF_ALT_C_OPTS]\"; goatty-status",
    );
    let text = stdout(&out);
    assert!(String::from_utf8_lossy(&out.stderr).trim().is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    // On hosts whose /etc/profile appends /usr/bin, the host's fd shows up.
    if text.contains("helper:fd\tmissing") {
        assert!(text.contains("cmd=[]"), "goatty's old value is gone, fzf walks the directory itself: {text}");
        assert!(text.contains("t=['--walker=file,follow' '--walker-skip=.git'] c=['--walker=dir,follow' '--walker-skip=.git']"), "{text}");
    } else {
        assert!(text.contains("cmd=[fd --strip-cwd-prefix --follow --exclude .git --type f]"), "no --hidden: {text}");
    }
    assert!(text.contains("file=[]"), "your options file (even empty) wins: {text}");
    assert!(!text.contains("helper:bat") && !text.contains("helper:eza"), "previews are off: {text}");
}

/// The user's aliases from host.json (#88): defined in a real shell,
/// quoted intact, a switched-off one left out, one with a plugin alias's
/// name replacing it, and a plugin alias the user switched off missing.
#[test]
fn user_aliases_in_a_real_shell() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let dir = sb.home.join("plugins-src/kitty");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        "schema = 1\nid = \"kitty\"\nname = \"Kitty\"\nversion = \"1.0.0\"\nsummary = \"s\"\npublisher = \"tests\"\n[requires]\ncommands = [\"cat\"]\n\
         [[alias]]\nname = \"meow\"\ncommand = \"cat\"\n[[alias]]\nname = \"purr\"\ncommand = \"cat\"\nargs = [\"-n\"]\n[[alias]]\nname = \"hiss\"\ncommand = \"cat\"\n",
    )
    .unwrap();
    let none = goatty_plugin::fetch::Fixed::default();
    let p = goatty_shell::plugins::Plugins { dirs: &sb.dirs, fetch: &none, builtin: &[] };
    let c = goatty_shell::plugins::Candidate::local(&dir).unwrap();
    let plan = p.plan(&c, &HostSettings::default()).unwrap();
    p.install(&c, &plan.digest, &HostSettings::default()).unwrap();

    let mut settings = no_highlighting();
    let alias = |command: &str, group: &str, enabled: bool| goatty_config::UserAlias {
        group: group.into(),
        enabled,
        ..goatty_config::UserAlias::new(command)
    };
    settings.aliases.insert("say".into(), alias(r#"print -r -- "it's ok" | cat"#, "Fun", true));
    settings.aliases.insert("meow".into(), alias("print -r -- mine", "", true));
    settings.aliases.insert("nope".into(), alias("print -r -- nope", "Fun", false));
    settings.aliases.insert("..".into(), alias("cd ..", "", true));
    settings.plugins.entry("kitty".into()).or_default().disabled_aliases.insert("hiss".into());
    let launch = sb.launch_with(settings, None);
    let out =
        sb.run(&launch, "say; meow; print -r -- \"purr=$aliases[purr] hiss=${+aliases[hiss]} nope=${+aliases[nope]} dots=$aliases[..]\"");
    let text = stdout(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.trim().is_empty(), "startup printed errors:\n{stderr}");
    assert!(text.contains("it's ok\nmine\n"), "{text}");
    assert!(text.contains("purr=cat -n hiss=0 nope=0 dots=cd .."), "{text}");
}

/// Suffix aliases (#480): a plugin's `[[suffix_alias]]` and the user's
/// `suffix_aliases` make typing a file's name run a command with it; the
/// user's wins for the same extension, and switched-off ones are left out.
#[test]
fn suffix_aliases_in_a_real_shell() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let dir = sb.home.join("plugins-src/viewer");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        "schema = 1\nid = \"viewer\"\nname = \"Viewer\"\nversion = \"1.0.0\"\nsummary = \"s\"\npublisher = \"tests\"\n[requires]\ncommands = [\"cat\"]\n\
         [[suffix_alias]]\next = \"txt\"\ncommand = \"cat\"\nargs = [\"-n\"]\n[[suffix_alias]]\next = \"md\"\ncommand = \"cat\"\n\
         [[suffix_alias]]\next = \"log\"\ncommand = \"cat\"\n",
    )
    .unwrap();
    let none = goatty_plugin::fetch::Fixed::default();
    let p = goatty_shell::plugins::Plugins { dirs: &sb.dirs, fetch: &none, builtin: &[] };
    let c = goatty_shell::plugins::Candidate::local(&dir).unwrap();
    let plan = p.plan(&c, &HostSettings::default()).unwrap();
    assert!(plan.aliases.iter().any(|a| a == "*.txt → cat -n <file>"), "{:?}", plan.aliases);
    p.install(&c, &plan.digest, &HostSettings::default()).unwrap();

    let mut settings = no_highlighting();
    settings.suffix_aliases.insert("md".into(), goatty_config::UserAlias::new("print -r -- mine:"));
    settings
        .suffix_aliases
        .insert("pdf".into(), goatty_config::UserAlias { enabled: false, ..goatty_config::UserAlias::new("print -r -- nope") });
    settings.plugins.entry("viewer".into()).or_default().disabled_suffix_aliases.insert("log".into());
    let launch = sb.launch_with(settings, None);
    std::fs::write(sb.home.join("notes.txt"), "hello\n").unwrap();
    std::fs::write(sb.home.join("README.md"), "readme\n").unwrap();
    let out = sb.run(&launch, "cd ~; notes.txt; README.md; print -r -- \"txt=$saliases[txt] log=${+saliases[log]} pdf=${+saliases[pdf]}\"");
    let text = stdout(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.trim().is_empty(), "startup printed errors:\n{stderr}");
    assert!(text.contains("     1\thello\n"), "the plugin's runs the file: {text}");
    assert!(text.contains("mine: README.md\n"), "yours replaces the plugin's: {text}");
    assert!(text.contains("txt=cat -n log=0 pdf=0"), "{text}");
}

#[test]
fn added_folders_join_path_in_order() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    std::fs::create_dir_all(sb.home.join("my bin")).unwrap();
    std::fs::create_dir_all(sb.home.join("opt/it's")).unwrap();
    exe(&sb.home.join("my bin/hello-goatty"), "#!/bin/sh\necho hello from my bin\n");
    let mut settings = no_highlighting();
    let opt = sb.home.join("opt/it's").to_string_lossy().into_owned();
    settings.shell.path = vec!["~/my bin".into(), "~/missing".into(), opt.clone()];
    let launch = sb.launch_with(settings, None);
    let out = sb.run(&launch, "hello-goatty; print -rl -- $path");
    let text = stdout(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.trim().is_empty(), "startup printed errors:\n{stderr}");
    assert!(text.starts_with("hello from my bin\n"), "{text}");
    let path: Vec<&str> = text.lines().skip(1).collect();
    let mine = sb.home.join("my bin").to_string_lossy().into_owned();
    let at = |d: &str| path.iter().position(|p| *p == d).unwrap_or_else(|| panic!("{d} not in {path:?}"));
    assert!(at(&mine) < at(&opt), "in order: {path:?}");
    assert!(at(&opt) < at(&sb.dirs.bin_dir().to_string_lossy()), "before goatty's own tools: {path:?}");
    assert!(!path.iter().any(|p| p.ends_with("missing")), "missing folders are skipped: {path:?}");
}

/// The goattyd running the shell answers to `goattyd` even when no
/// `goattyd` is in PATH (#256), and one in PATH wins over it.
#[test]
fn goattyd_runs_even_when_not_in_path() {
    let Some(zsh) = zsh() else { return };
    // Some distros' /etc/profile puts /usr/bin in PATH, and a packaged
    // goattyd there would answer instead.
    if ["/usr/bin/goattyd", "/bin/goattyd"].iter().any(|p| Path::new(p).exists()) {
        return;
    }
    let sb = Sandbox::new(zsh);
    exe(&sb.home.join("goattyd"), "#!/bin/sh\necho \"daemon $*\"\n");
    let launch = sb.launch_with(no_highlighting(), None);
    let out = sb.run(&launch, "goattyd list 'a b'");
    assert_eq!(stdout(&out).trim(), "daemon list a b", "{}", String::from_utf8_lossy(&out.stderr));

    std::fs::create_dir_all(sb.dirs.bin_dir()).unwrap();
    exe(&sb.dirs.bin_dir().join("goattyd"), "#!/bin/sh\necho linked\n");
    let out = sb.run(&launch, "goattyd list");
    assert_eq!(stdout(&out).trim(), "linked", "{}", String::from_utf8_lossy(&out.stderr));
}

/// `icat` is goattyd's image viewer, unless the name is already taken: a
/// program called icat, or a function or alias of the user's. (Read from
/// the definition: a packaged goattyd in /usr/bin may be the one that would
/// answer.)
#[test]
fn icat_is_goattyds_unless_the_name_is_yours() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    exe(&sb.home.join("goattyd"), "#!/bin/sh\necho \"daemon $*\"\n");
    let launch = sb.launch_with(no_highlighting(), None);
    let what = |sb: &Sandbox| stdout(&sb.run(&launch, "whence -c icat")).trim().to_string();
    assert!(what(&sb).contains("goattyd icat \"$@\""), "{}", what(&sb));

    for (rc, want) in [("alias icat='echo mine' copy='echo mine'\n", "icat: aliased to echo mine"), ("icat() { echo mine }\n", "echo mine")]
    {
        std::fs::create_dir_all(sb.dirs.user_zshrc().parent().unwrap()).unwrap();
        std::fs::write(sb.dirs.user_zshrc(), rc).unwrap();
        assert!(what(&sb).contains(want), "{rc:?}: {}", what(&sb));
        // The rest of the startup still ran (an alias must not break parsing it).
        let out = sb.run(&launch, "whence -w TRAPURG");
        assert!(stdout(&out).contains("function"), "{rc:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
    std::fs::remove_file(sb.dirs.user_zshrc()).unwrap();

    std::fs::create_dir_all(sb.home.join("sysbin")).unwrap();
    exe(&sb.home.join("sysbin/icat"), "#!/bin/sh\necho installed\n");
    assert_eq!(what(&sb), sb.home.join("sysbin/icat").to_string_lossy(), "an installed icat stays");
}

/// The Environment page's marks: each folder is attributed to the startup step
/// that added it.
#[test]
fn path_marks_tell_where_folders_came_from() {
    use goatty_shell::path_report::{COMMAND, attribute, parse_marks};
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    for d in ["env-bin", "profile-bin", "mine", "additions-bin"] {
        std::fs::create_dir_all(sb.home.join(d)).unwrap();
    }
    sb.file(".zshenv", "path+=(~/env-bin)\n");
    sb.file(".zprofile", "path+=(~/profile-bin)\n");
    std::fs::create_dir_all(sb.dirs.user_zshrc().parent().unwrap()).unwrap();
    std::fs::write(sb.dirs.user_zshrc(), "path+=(~/additions-bin)\n").unwrap();
    let mut settings = no_highlighting();
    // ~/profile-bin is on PATH already: the setting changes nothing.
    settings.shell.path = vec!["~/mine".into(), "~/profile-bin".into()];
    let launch = sb.launch_with(settings, None);
    let out = sb.run(&launch, COMMAND);
    let text = stdout(&out);
    let mut steps = parse_marks(&text).unwrap_or_else(|| panic!("no marks: {text}"));
    steps.insert(0, ("inherited".into(), sb.home.join("sysbin").to_string_lossy().into_owned()));
    let found = attribute(&steps);
    let step = |d: &Path| {
        let d = d.to_string_lossy();
        found.iter().find(|(f, _)| *f == d).map(|(_, s)| *s).unwrap_or_else(|| panic!("{d} not in {found:?}"))
    };
    assert_eq!(step(&sb.home.join("sysbin")), "inherited");
    assert_eq!(step(&sb.home.join("env-bin")), "zshenv");
    assert_eq!(step(&sb.home.join("profile-bin")), "zprofile");
    assert_eq!(step(&sb.home.join("mine")), "settings");
    assert_eq!(step(&sb.dirs.bin_dir()), "tools");
    assert_eq!(step(&sb.home.join("additions-bin")), "additions");
}

/// A reload request that arrives while the prompt is being drawn (after
/// precmd, before the line editor reads input) must still reload an idle
/// shell right away, not wait for the next command. The user's additions
/// slow the prompt down so the signal reliably lands in that window.
#[test]
fn reloads_when_signaled_while_the_prompt_draws() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    std::fs::create_dir_all(&sb.dirs.config).unwrap();
    std::fs::write(sb.dirs.user_zshrc(), "setopt prompt_subst\nPROMPT='$(/bin/sleep 0.6)'$PROMPT\n").unwrap();
    let launch = sb.launch_with(no_highlighting(), None);
    let svc = goatty_shell::HostService::new(Launcher::new(Some(sb.dirs.clone()), None), None);
    let mut sh = PtyShell::start(&sb, &launch);
    let pid = sh.pty.pid().unwrap();
    svc.track_shell(pid);

    sh.run("x=1");
    let n = sh.prompts();
    sh.input.write(b"print -r -- drawing-next\r").unwrap();
    sh.wait_for(b"drawing-next\r\n");
    // The next prompt is now being drawn (its $(sleep) runs for 0.6 s).
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(sh.prompts(), n, "the prompt is still being drawn");
    assert_eq!(svc.reload_shells().unwrap(), 1);
    // That prompt, then the reloaded shell's.
    sh.wait_for_prompts(n + 2);
    sh.wait_for_idle();
    sh.run("print -r -- X=${x:-unset} P=$$");
    assert!(sh.text().contains(&format!("X=unset P={pid}")), "{}", sh.text());
    sh.input.write(b"exit\r").unwrap();
}

/// A new generation activated while a shell is still starting (a host's
/// first tab, while goatty brings the shared config along) sends its reload
/// request before the shell traps SIGURG, so the signal is lost. The shell
/// notices the change itself and reloads at its first prompt.
#[test]
fn reloads_when_the_configuration_changed_while_starting() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    std::fs::create_dir_all(&sb.dirs.config).unwrap();
    // The additions run before the reload trap exists: hold startup there
    // until the test says go, and say which generation this shell read.
    std::fs::write(
        sb.dirs.user_zshrc(),
        "print -r -- \"from-gen=${_goatty_dir:A:h:t}\"\n: >| $HOME/starting\nwhile [[ ! -e $HOME/go ]]; do /bin/sleep 0.02; done\n",
    )
    .unwrap();
    let launch = sb.launch_with(no_highlighting(), None);
    let first = goatty_shell::generation::current(&sb.dirs).unwrap();
    let svc = goatty_shell::HostService::new(Launcher::new(Some(sb.dirs.clone()), None), None);
    let mut sh = PtyShell::spawn(&sb, &launch);
    svc.track_shell(sh.pty.pid().unwrap());

    let deadline = Instant::now() + Duration::from_secs(10);
    while !sb.home.join("starting").exists() {
        assert!(Instant::now() < deadline, "the shell never reached its additions:\n{}", sh.text());
        std::thread::sleep(Duration::from_millis(10));
    }
    sh.wait_for(format!("from-gen={first}").as_bytes());
    // A new configuration while it starts, and the request that gets lost.
    let mut changed = no_highlighting();
    changed.aliases.insert("gen-two".into(), serde_json::from_value(serde_json::json!({ "command": "true" })).unwrap());
    sb.launch_with(changed, None);
    let second = goatty_shell::generation::current(&sb.dirs).unwrap();
    assert_ne!(first, second);
    assert_eq!(svc.reload_shells().unwrap(), 1);
    sb.file("go", "");

    sh.wait_for(format!("from-gen={second}").as_bytes());
    sh.wait_for_prompts(1);
    sh.wait_for_idle();
    sh.run("alias gen-two");
    assert!(sh.text().contains("gen-two=true"), "{}", sh.text());
    sh.input.write(b"exit\r").unwrap();
}

/// The import of the user's shell setup in a real managed shell: the PATH
/// folders and variables the user's `.zshrc` adds (harvested in its own
/// process) are there, its prompt framework never ran, its aliases aren't
/// applied (they're offered once instead), skipped names stay out, and
/// PATH folders goatty's shell has already keep their place.
#[test]
fn imported_setup_applies_in_the_managed_shell() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    for d in ["tools/bin", "late/bin", "early/bin"] {
        std::fs::create_dir_all(sb.home.join(d)).unwrap();
    }
    exe(&sb.home.join("tools/bin/my-tool"), "#!/bin/sh\necho my-tool ran\n");
    sb.file(".oh-my-zsh/oh-my-zsh.sh", "print -r -- OMZ-LOADED >> $HOME/trace\nalias gst='git status'\nalias -g G='| grep'\n");
    // .zprofile puts early/bin after the system folders; the .zshrc moves it
    // to the front, which goatty's shell leaves as .zprofile had it.
    sb.file(".zprofile", "path+=($HOME/early/bin)\n");
    sb.file(
        ".zshrc",
        &traced(
            "zshrc",
            "source $HOME/.oh-my-zsh/oh-my-zsh.sh\nexport PATH=\"$HOME/tools/bin:$HOME/early/bin:$PATH\"\nexport EDITOR=nvim\nexport SECRET=x\n\
             alias ll='ls -l'\n",
        ),
    );
    let mut settings = no_highlighting();
    settings.shell.import.skip_vars = vec!["SECRET".into()];
    settings.shell.path = vec!["~/late/bin".into()];
    let launch = sb.launch_importing(settings.clone());
    // The harvest ran the .zshrc (with oh-my-zsh) once, in its own process.
    assert_eq!(sb.trace(), ["zshrc:unset", "OMZ-LOADED"]);
    std::fs::remove_file(sb.home.join("trace")).unwrap();

    let record = goatty_shell::import::Record::load(&sb.dirs);
    let h = record.harvest.expect("harvested");
    let mine: Vec<(&str, bool)> = h.aliases.iter().map(|a| (a.name.as_str(), a.own)).collect();
    assert!(mine.contains(&("ll", true)) && mine.contains(&("gst", false)), "own aliases told apart: {mine:?}");
    let offer: Vec<&str> = goatty_shell::import::offer_aliases(&h, &settings).iter().map(|a| a.name.as_str()).collect();
    assert_eq!(offer.first(), Some(&"ll"), "{offer:?}");
    assert!(!offer.contains(&"G"), "no global aliases: {offer:?}");

    let out = sb.run(
        &launch,
        "my-tool; print -r -- \"E=$EDITOR S=${SECRET-unset} gst=${+aliases[gst]} G=${+galiases[G]} ll=${+aliases[ll]}\"; \
         print -rl -- $path; goatty-status",
    );
    let text = stdout(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.trim().is_empty(), "startup printed errors:\n{stderr}");
    assert!(sb.trace().is_empty(), "neither the .zshrc nor oh-my-zsh ran in goatty's shell: {:?}", sb.trace());
    assert!(text.contains("my-tool ran\n"), "{text}");
    assert!(text.contains("E=nvim S=unset gst=0 G=0 ll=0"), "{text}");
    let path: Vec<&str> = text.lines().filter(|l| l.starts_with('/')).collect();
    let at = |d: &Path| path.iter().position(|p| Path::new(p) == d).unwrap_or_else(|| panic!("{} not in {path:?}", d.display()));
    assert!(at(&sb.home.join("tools/bin")) < at(&sb.home.join("sysbin")), "added folders in front: {path:?}");
    assert!(at(&sb.home.join("sysbin")) < at(&sb.home.join("early/bin")), ".zprofile's place kept: {path:?}");
    assert!(at(&sb.home.join("tools/bin")) < at(&sb.home.join("late/bin")), "{path:?}");
    assert!(at(&sb.home.join("late/bin")) < at(&sb.dirs.bin_dir()), "goatty's tools still last: {path:?}");
    assert_eq!(path.iter().filter(|p| Path::new(p) == sb.home.join("sysbin")).count(), 1, "{path:?}");
    let status = goatty_shell::doctor::parse_status(&text);
    let import = status.iter().find(|f| f.name == "import").map(|f| f.state.clone());
    assert_eq!(import, Some(goatty_shell::doctor::State::Ok("~/.zprofile, ~/.zshrc".into())), "{status:?}");

    // Environment page: imported folders are attributed to the .zshrc.
    let marks = stdout(&sb.run(&launch, goatty_shell::path_report::COMMAND));
    let steps = goatty_shell::path_report::parse_marks(&marks).unwrap();
    let found = goatty_shell::path_report::attribute(&steps);
    let tools = sb.home.join("tools/bin").to_string_lossy().into_owned();
    assert_eq!(found.iter().find(|(d, _)| *d == tools).map(|(_, s)| *s), Some("imported"), "{found:?}");

    // Off: nothing of it.
    let launch = sb.launch_with(settings, None);
    let text = stdout(&sb.run(&launch, "print -r -- \"E=${EDITOR-unset}\""));
    assert!(text.contains("E=unset"), "{text}");
}

/// "Also use ~/.zshrc" runs it guarded: frameworks and prompts it sources
/// are skipped (and listed), the rest runs at top level, compinit and
/// `starship init` do nothing, and a prompt it sets stays when goatty has
/// none.
#[test]
fn guarded_zshrc_skips_frameworks_and_keeps_the_rest() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.file(".cache/p10k-instant-prompt-tester.zsh", "print -r -- P10K-LOADED >> $HOME/trace\n");
    sb.file(".oh-my-zsh/oh-my-zsh.sh", "print -r -- OMZ-LOADED >> $HOME/trace\nPROMPT='omz> '\n");
    sb.file(".zsh/mine.zsh", "typeset -A mine=(a 1)\nprint -r -- \"args=$#\" >> $HOME/trace\n");
    sb.file(".zsh/with-args.zsh", "print -r -- \"with=$*\" >> $HOME/trace\nsource ~/.zsh/nested.zsh\n");
    // Sourced without arguments: sees the arguments of the file that sourced it.
    sb.file(".zsh/nested.zsh", "print -r -- \"nested=$*\" >> $HOME/trace\n");
    sb.file(
        ".zshrc",
        "source \"$HOME/.cache/p10k-instant-prompt-tester.zsh\"\nexport ZSH=$HOME/.oh-my-zsh\nsource -- $ZSH/oh-my-zsh.sh\n\
         . ~/.zsh/mine.zsh\nsource ~/.zsh/with-args.zsh one two\nautoload -Uz compinit && compinit\neval \"$(starship init zsh)\"\n\
         source ~/.zinit/zinit.zsh\nzinit light zsh-users/zsh-completions\nomz update\n(( ! ${+functions[p10k]} )) || p10k finalize\n\
         export FROM_RC=1\nalias foo=bar\nprint -r -- rc-done >> $HOME/trace\n",
    );
    let mut settings = no_highlighting();
    settings.shell.zsh.user_rc = true;
    let launch = sb.launch_with(settings.clone(), None);
    let out = sb.run(
        &launch,
        "print -r -- \"rc=$FROM_RC foo=$aliases[foo] mine=$mine[a] source=${+aliases[source]} stub=${+functions[starship]} zinit=${+functions[zinit]}\"; print -r -- \"P=$PROMPT\"; goatty-status",
    );
    let text = stdout(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.trim().is_empty(), "startup printed errors:\n{stderr}");
    assert_eq!(sb.trace(), ["args=0", "with=one two", "nested=one two", "rc-done"], "frameworks skipped, the rest ran with its arguments");
    assert!(text.contains("rc=1 foo=bar mine=1 source=0 stub=0 zinit=0"), "typesets stay global, the guard and stubs are gone: {text}");
    assert!(!text.contains("compinit: initialization aborted"), "{text}");
    assert!(!text.contains("P=omz> "), "goatty's prompt plugin, not oh-my-zsh's: {text}");
    let status = goatty_shell::doctor::parse_status(&text);
    let off: Vec<&str> = status.iter().filter(|f| f.name.starts_with("rc:")).map(|f| f.name.as_str()).collect();
    assert_eq!(off, ["rc:oh-my-zsh", "rc:powerlevel10k", "rc:starship", "rc:zinit"], "{status:?}");

    // Without a prompt plugin, the .zshrc's own prompt stays.
    sb.file(".zshrc", "PROMPT='mine> '\n");
    settings.edit_plugin("starship", |p| p.enabled = false);
    let launch = sb.launch_with(settings, None);
    let text = stdout(&sb.run(&launch, "print -r -- \"P=$PROMPT\""));
    assert!(text.contains("P=mine> "), "{text}");
}

/// Where zsh keeps `compinit` defined after goatty ran it (Ubuntu's), a
/// guarded `.zshrc` calling it doesn't run it again (a second run asks
/// about insecure directories without a terminal and resets completion),
/// and the definition is back afterwards.
#[test]
fn guarded_zshrc_never_runs_compinit_twice() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    // A compinit that stays defined, like Ubuntu's.
    sb.file(".zshenv", "compinit() { print -r -- compinit-ran >> $HOME/trace }\ncompdef() { : }\n");
    sb.file(".zshrc", "autoload -Uz compinit\ncompinit\nprint -r -- rc-done >> $HOME/trace\n");
    let mut settings = no_highlighting();
    settings.edit_plugin("fzf-tab", |p| p.enabled = false);
    settings.shell.zsh.user_rc = true;
    let launch = sb.launch_with(settings, None);
    let out = sb.run(&launch, "print -r -- \"defined=${+functions[compinit]} body=${functions[compinit]}\"");
    let text = stdout(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.trim().is_empty(), "startup printed errors:\n{stderr}");
    assert_eq!(sb.trace(), ["compinit-ran", "rc-done"], "goatty's run only");
    assert!(text.contains("defined=1") && text.contains("compinit-ran"), "the user's definition is back: {text}");
}

/// Outdated managed tools (#45): detected in pure zsh when the active copy
/// lives under `tools/<id>/<old>/`, shown in the startup hint even if an
/// earlier GUI offered the setup, hidden under `--dismiss` or `GOATTY_GUI_SETUP`,
/// ignored when shadowed by a system copy, and passed to `goatty-setup`.
#[test]
fn outdated_managed_tools_hint_and_setup() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);

    // Seed an outdated managed binary (starship) and an outdated managed plugin script (fzf-tab),
    // plus a current managed script (autosuggestions) and a system fzf that shadows an old managed fzf.
    let starship_dir = sb.dirs.tools_dir().join("starship/1.0.0");
    std::fs::create_dir_all(&starship_dir).unwrap();
    exe(&starship_dir.join("starship"), "#!/bin/sh\n[ \"$1\" = init ] && echo 'PROMPT=\"managed-starship> \"'\n");
    std::fs::create_dir_all(sb.dirs.bin_dir()).unwrap();
    std::os::unix::fs::symlink(starship_dir.join("starship"), sb.dirs.bin_dir().join("starship")).unwrap();

    let tab_dir = sb.dirs.tools_dir().join("fzf-tab/1.0.0/fzf-tab-1.0.0");
    std::fs::create_dir_all(&tab_dir).unwrap();
    std::fs::write(tab_dir.join("fzf-tab.plugin.zsh"), "ftb_w() { :; }; zle -N ftb_w\n").unwrap();
    std::fs::create_dir_all(sb.dirs.plugins_dir()).unwrap();
    std::os::unix::fs::symlink(&tab_dir, sb.dirs.plugins_dir().join("fzf-tab")).unwrap();

    let current_as = goatty_shell::builtins::get("autosuggestions").unwrap().manifest().packages[0].version.clone();
    let as_root = sb.dirs.tools_dir().join(format!("autosuggestions/{current_as}/zsh-autosuggestions-{current_as}"));
    std::fs::create_dir_all(&as_root).unwrap();
    std::fs::write(as_root.join("zsh-autosuggestions.zsh"), "true\n").unwrap();
    std::os::unix::fs::symlink(&as_root, sb.dirs.plugins_dir().join("autosuggestions")).unwrap();

    // System fzf on PATH shadows an old managed fzf -> fzf must NOT be flagged outdated.
    let old_fzf_dir = sb.dirs.tools_dir().join("fzf/0.10.0");
    std::fs::create_dir_all(&old_fzf_dir).unwrap();
    exe(&old_fzf_dir.join("fzf"), "#!/bin/sh\n");
    std::os::unix::fs::symlink(old_fzf_dir.join("fzf"), sb.dirs.bin_dir().join("fzf")).unwrap();
    exe(&sb.home.join("sysbin/fzf"), "#!/bin/sh\n[ \"$1\" = --version ] && { echo '0.74.5'; exit 0; }\n");

    // Remove the fake starship from userbin (which Sandbox::new added for .zprofile tests)
    // and ensure only managed starship is used, and disable syntax-highlighting so nothing else is missing.
    let _ = std::fs::remove_file(sb.home.join("userbin/starship"));
    // Also mark shell-setup-offered to verify outdated hints still surface after earlier GUI offers.
    std::fs::create_dir_all(&sb.dirs.state).unwrap();
    std::fs::write(sb.dirs.offer_marker(), "").unwrap();

    let launch = sb.launch_with(no_highlighting(), None);
    // Derive expectations from the sandbox child's environment (the runner's PATH,
    // e.g. ~/.cargo/bin, isn't inherited, while /etc/profile may add /usr/bin).
    let status_out = sb.run(&launch, "goatty-status");
    let status = goatty_shell::doctor::parse_status(&stdout(&status_out));
    let is_managed = |id: &str| {
        status.iter().find(|f| f.name == id).is_some_and(|f| match &f.state {
            goatty_shell::doctor::State::Ok(detail) => goatty_shell::setup::is_managed_detail(&sb.dirs, detail),
            _ => false,
        })
    };
    let mut expected_outdated = Vec::new();
    if is_managed("fzf-tab") {
        expected_outdated.push("fzf-tab");
    }
    if is_managed("starship") {
        expected_outdated.push("starship");
    }
    let out = pty_session(&sb, &launch, &["goatty-setup"]);
    if !expected_outdated.is_empty() {
        assert!(out.contains(&format!("outdated: {}", expected_outdated.join(", "))), "expected outdated hint:\n{out}");
        assert!(out.contains("to update"), "expected update verb:\n{out}");
        assert!(out.contains("goatty-setup"), "expected goatty-setup hint:\n{out}");
        let trace = sb.trace();
        let setup = trace.iter().find(|l| l.starts_with("goattyd ")).expect("goatty-setup ran goattyd");
        assert_eq!(setup, &format!("goattyd shell install -- {}", expected_outdated.join(" ")));
    }
    assert!(!out.contains("not installed:"), "missing tools suppressed by offer marker & everything else installed:\n{out}");

    // Directly exercise `_goatty_outdated_tools` in real zsh for both a managed binary
    // symlink (`bin/starship -> tools/starship/1.0.0/starship`), a managed script symlink,
    // a current managed copy, and a system copy shadowing a managed copy.
    let direct = stdout(&sb.run(
        &launch,
        "typeset -gA _goatty_state; \
         _goatty_state[starship]=\"ok\t$_goatty_bin/starship\"; \
         _goatty_state[fzf-tab]=\"ok\t$_goatty_pkgs/fzf-tab/fzf-tab.plugin.zsh\"; \
         _goatty_state[autosuggestions]=\"ok\t$_goatty_pkgs/autosuggestions/zsh-autosuggestions.zsh\"; \
         _goatty_state[fzf]=\"ok\t/usr/bin/fzf\"; \
         _goatty_outdated_tools; \
         print -r -- \"out=${(j:,:)reply}\"",
    ));
    assert!(direct.contains("out=fzf-tab,starship\n"), "direct _goatty_outdated_tools check failed:\n{direct}");

    // Even when startup state shows nothing missing or outdated (e.g. goattyd was
    // upgraded with a new pin while this shell stayed open), `goatty-setup` with
    // no arguments delegates discovery to the current daemon.
    let _ = std::fs::remove_file(sb.home.join("trace"));
    let _ = sb.run(
        &launch,
        "typeset -gA _goatty_state; \
         _goatty_state[fzf]=ok; _goatty_state[fzf-tab]=ok; _goatty_state[autosuggestions]=ok; _goatty_state[starship]=ok; \
         goatty-setup",
    );
    assert_eq!(sb.trace(), ["goattyd shell install"]);

    // Quiet in GUI sessions that offer setup themselves.
    let mut gui_launch = sb.launch_with(no_highlighting(), None);
    goatty_shell::setup::gui_offers_setup(&mut gui_launch);
    let gui_out = pty_session(&sb, &gui_launch, &[]);
    assert!(!gui_out.contains("outdated:"), "{gui_out:?}");

    // Quiet when dismissed (`goatty-setup --dismiss`).
    std::fs::write(sb.dirs.hint_marker(), "").unwrap();
    let dismissed_out = pty_session(&sb, &launch, &[]);
    assert!(!dismissed_out.contains("outdated:"), "{dismissed_out:?}");
}

/// What the last command printed: the text after its OSC 133;C mark,
/// without OSC sequences (OSC 7's path holds the sandbox's random temp
/// folder, which can spell anything a check looks for: `.tmpAL3d9b`).
fn last_output(sh: &PtyShell) -> String {
    let t = sh.text();
    let start = t.rfind("\x1b]133;C").unwrap_or(0);
    let mut rest = &t[start..];
    let mut out = String::new();
    loop {
        let Some(i) = rest.find("\x1b]") else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..i]);
        let osc = &rest[i..];
        // An OSC still arriving ends the text.
        let Some(end) = [osc.find('\x07').map(|e| e + 1), osc.find("\x1b\\").map(|e| e + 2)].into_iter().flatten().min() else {
            return out;
        };
        rest = &osc[end..];
    }
}

/// Whether `out` has `line` as a whole line.
fn has_line(out: &str, line: &str) -> bool {
    out.split(['\r', '\n']).any(|l| l == line)
}

#[test]
fn expansions_rewrite_words_on_space_and_enter() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    // The built-in Basics pack brings the rules; autosuggestions and syntax
    // highlighting load too when the host has them, and wrap the widgets.
    let launch = sb.launch_with(HostSettings::default(), None);
    let mut sh = PtyShell::start(&sb, &launch);

    // Space expands `| top 2` into `| head -n 2` before it runs.
    sh.run("printf 'L%s\\n' 1 2 3 4 | top 2 ");
    let out = last_output(&sh);
    assert!(has_line(&out, "L2") && !has_line(&out, "L3"), "{out:?}");
    assert!(sh.text().contains("→  | head -n 2"), "the message says what happened: {:?}", sh.text());

    // Enter on a line ending in a rule expands it and stops; Enter again runs it.
    let before = sh.prompts();
    sh.input.write(b"printf 'L%s\\n' 1 2 3 | bottom 1\r").unwrap();
    sh.wait_for(b"| tail -n 1");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(sh.prompts(), before, "not run yet");
    sh.run("");
    let out = last_output(&sh);
    assert!(has_line(&out, "L3") && !has_line(&out, "L1"), "{out:?}");

    // Backspace right after an expansion brings back what was typed.
    sh.input.write(b"echo | unique \x7f").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    sh.run("x");
    assert!(last_output(&sh).contains("uniquex"), "{:?}", last_output(&sh));

    // Ctrl+Backspace (^H and Esc+Backspace) and Ctrl+Delete (^[[3;5~) kill words
    // in both emacs and viins even with expansions active (#248).
    sh.run("for km in emacs viins; do for k in '^H' '^[^?' '^[[3;5~'; do bindkey -M $km $k; done; done");
    let out = last_output(&sh);
    assert!(
        !out.contains("goatty-expand-backspace")
            && !out.contains("undefined-key")
            && out.contains("backward-kill-word")
            && out.contains("kill-word"),
        "expected word-kill bindings in emacs and viins: {out:?}"
    );

    sh.run("echo one zzzz\x08");
    let out = last_output(&sh);
    assert!(out.contains("one\r") && !out.contains("zz"), "Ctrl+Backspace (^H) kills a word: {out:?}");

    sh.run("echo three yyyy\x1b\x7f");
    let out = last_output(&sh);
    assert!(out.contains("three\r") && !out.contains("yy"), "Ctrl+Backspace (Esc+Backspace) kills a word: {out:?}");

    sh.run("echo alpha qqqq\x1b[D\x1b[D\x1b[D\x1b[D\x1b[3;5~");
    let out = last_output(&sh);
    assert!(out.contains("alpha\r") && !out.contains("qq"), "Ctrl+Delete kills a word forward: {out:?}");

    // Inside quotes nothing changes.
    sh.run("echo 'a | top 2 b'");
    assert!(last_output(&sh).contains("a | top 2 b"), "{:?}", last_output(&sh));

    // Pasted text is never rewritten, not by a Space or an Enter right after it.
    sh.run("\x1b[200~echo pasted | unique\x1b[201~");
    assert!(last_output(&sh).contains("unique"), "{:?}", last_output(&sh));
    sh.run("\x1b[200~echo pasted | unique\x1b[201~ ");
    assert!(last_output(&sh).contains("unique"), "{:?}", last_output(&sh));

    // A placeholder at the end: the word before it is the key.
    sh.run("printf 'L%s\\n' apple banana | without ban ");
    let out = last_output(&sh);
    assert!(out.contains("Lapple") && !out.contains("Lbanana"), "{out:?}");

    // One word is enough: `2null` hides errors.
    sh.run("ls /no/such/dir 2null ; echo after-$?");
    let out = last_output(&sh);
    assert!(out.contains("after-") && !out.contains("No such file"), "{out:?}");
    let _ = sh.input.write(b"exit\r");
}

/// #380: rules only where a command starts, a cursor position, and no
/// space after a rule that ends where you go on typing.
#[test]
fn expansions_at_the_start_of_a_command_with_a_cursor() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let mut s = no_highlighting();
    s.expansions = serde_json::from_value(serde_json::json!({
        "pe": {"say": "pe", "to": "printf '<%s>\\n' \"{cursor}\" done", "position": "command"},
        "eq": {"say": "eq", "to": "echo x=", "position": "command"}
    }))
    .unwrap();
    let launch = sb.launch_with(s, None);
    let mut sh = PtyShell::start(&sb, &launch);

    // Only where a command starts: `echo pe` stays as it is.
    sh.run("echo pe ");
    assert!(last_output(&sh).contains("pe"), "{:?}", last_output(&sh));

    // `pe` + Space puts the cursor between the quotes, without a space.
    sh.run("pe hi");
    let out = last_output(&sh);
    assert!(out.contains("<hi>") && out.contains("<done>"), "typed between the quotes: {out:?}");
    // After `true &&` and `sudo`-like words it's a command too.
    sh.run("true && pe a");
    assert!(last_output(&sh).contains("<a>"), "{:?}", last_output(&sh));

    // Enter expands and stops with the cursor in place; Enter again runs it.
    let before = sh.prompts();
    sh.input.write(b"pe\r").unwrap();
    sh.wait_for(b"done");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(sh.prompts(), before, "not run yet");
    sh.run("z");
    assert!(last_output(&sh).contains("<z>"), "{:?}", last_output(&sh));

    // Backspace brings back what was typed, on both sides of the cursor.
    sh.input.write(b"pe \x7f").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    sh.run("cho back");
    assert!(last_output(&sh).contains("pecho"), "{:?}", last_output(&sh));
    assert!(!last_output(&sh).contains("<"), "{:?}", last_output(&sh));

    // A cursor rule expanded by Enter: Backspace brings back what was typed.
    sh.input.write(b"pe\r").unwrap();
    sh.wait_for(b"done");
    std::thread::sleep(Duration::from_millis(200));
    sh.input.write(b"\x7f").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    sh.run("cho enter");
    assert!(last_output(&sh).contains("pecho"), "{:?}", last_output(&sh));
    assert!(!last_output(&sh).contains("<"), "{:?}", last_output(&sh));

    // Another widget running in between, like zsh-autosuggestions'
    // `autosuggest-suggest` when a suggestion arrives: Backspace still undoes.
    sh.run("goatty_test_noop() { : }; zle -N goatty-test-noop goatty_test_noop; bindkey '^X^N' goatty-test-noop");
    sh.input.write(b"pe ").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    sh.input.write(b"\x18\x0e\x7f").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    sh.run("cho between");
    assert!(last_output(&sh).contains("pecho"), "{:?}", last_output(&sh));
    // An edit after the expansion: Backspace is a plain Backspace again.
    sh.run("pe ab\x7f");
    assert!(last_output(&sh).contains("<a>"), "{:?}", last_output(&sh));

    // Ending in `=`: no space after it.
    sh.run("eq 1");
    assert!(last_output(&sh).contains("x=1"), "{:?}", last_output(&sh));
    let _ = sh.input.write(b"exit\r");
}

/// #341: Enter (goatty-expand-accept, with expansions on) clears the grey
/// autosuggestion before the line is run, so it isn't left on the
/// accepted command line above the output.
#[test]
fn enter_clears_the_autosuggestion() {
    let Some(zsh) = zsh() else { return };
    if !has_system_copy("autosuggestions") {
        eprintln!("skipped: no system zsh-autosuggestions");
        return;
    }
    let sb = Sandbox::new(zsh);
    let launch = sb.launch_with(no_highlighting(), None);
    let mut sh = PtyShell::start(&sb, &launch);
    sh.run("echo suggest-me-later");
    let start = sh.out.len();
    sh.input.write(b"echo sugg").unwrap();
    sh.wait_for_from(start, b"est-me-later");
    sh.wait_for_idle();
    sh.run("");

    let size = TermSize::new(120, 40);
    let (term, _ch) = goatty_term::Terminal::new(size, false, std::sync::Arc::new(goatty_term::Palette::default()));
    term.feed(&sh.out);
    let mut f = goatty_term::Frame::default();
    term.snapshot_into(&mut f);
    let rows: Vec<String> = (0..f.rows).map(|r| f.row(r).iter().map(|c| c.ch).collect::<String>().trim_end().to_string()).collect();
    let screen = rows.join("\n");
    assert_eq!(rows.iter().filter(|r| r.contains("suggest-me-later")).count(), 2, "first command and its output only:\n{screen}");
    assert!(rows.iter().any(|r| r.ends_with("echo sugg")), "the accepted line is what was typed:\n{screen}");
    let _ = sh.input.write(b"exit\r");
}

/// The line saying what was expanded is dim (a completion listing, since
/// `zle -M` can't have colors), and shell.expansion_hint turns it off.
#[test]
fn expansion_hint_is_dim_and_optional() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let launch = sb.launch_with(no_highlighting(), None);
    let mut sh = PtyShell::start(&sb, &launch);
    let start = sh.out.len();
    sh.input.write(b"echo | unique ").unwrap();
    sh.wait_for_from(start, b"(Backspace: undo)");
    let shown = String::from_utf8_lossy(&sh.out[start..]).into_owned();
    assert!(shown.contains("\x1b[90m| unique  →  | sort -u    (Backspace: undo)"), "{shown:?}");
    sh.run("");
    let _ = sh.input.write(b"exit\r");

    let mut s = no_highlighting();
    s.shell.expansion_hint = false;
    let launch = sb.launch_with(s, None);
    let mut sh = PtyShell::start(&sb, &launch);
    let start = sh.out.len();
    sh.run("echo | unique ");
    assert!(!String::from_utf8_lossy(&sh.out[start..]).contains("Backspace: undo"), "{:?}", sh.text());
    // Backspace still undoes.
    sh.input.write(b"echo | unique \x7f").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    sh.run("x");
    assert!(last_output(&sh).contains("uniquex"), "{:?}", last_output(&sh));
    let _ = sh.input.write(b"exit\r");
}

#[test]
fn expansions_can_be_turned_off() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let mut s = HostSettings::default();
    s.shell.expansions = false;
    let launch = sb.launch_with(s, None);
    let out = stdout(&sb.run(&launch, "print -r -- ${_goatty_state[expansions]} ${widgets[goatty-expand-space]-none} $#_goatty_exp_re"));
    assert_eq!(out.trim(), "off none 0");
    let launch = sb.launch_with(HostSettings::default(), None);
    let out = stdout(&sb.run(&launch, "print -r -- ${_goatty_state[expansions]%%$'\\t'*} ${widgets[goatty-expand-space]}"));
    assert_eq!(out.trim(), "ok user:goatty-expand-space");
}

/// A paste isn't shown in reverse video (zsh's `zle_highlight` default)
/// unless `shell.zsh.highlight_paste` asks for it, whichever plugins load:
/// autosuggestions happens to clear it, so it's off here.
#[test]
fn pasted_text_is_not_highlighted_by_default() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let paste = |highlight: bool| {
        let mut s = no_highlighting();
        s.edit_plugin("autosuggestions", |p| p.enabled = false);
        s.shell.zsh.highlight_paste = highlight;
        let launch = sb.launch_with(s, None);
        let mut sh = PtyShell::start(&sb, &launch);
        let start = sh.out.len();
        sh.input.write(b"\x1b[200~echo pasted\x1b[201~").unwrap();
        sh.wait_for_from(start, b"pasted");
        std::thread::sleep(Duration::from_millis(300));
        while let Ok(chunk) = sh.rx.try_recv() {
            sh.out.extend(chunk);
        }
        String::from_utf8_lossy(&sh.out[start..]).into_owned()
    };
    let out = paste(false);
    assert!(!out.contains("\x1b[7m"), "no standout: {out:?}");
    let out = paste(true);
    assert!(out.contains("\x1b[7m"), "standout when asked for: {out:?}");
}

/// Each prompt tells goatty's tabs the directory's git branch, found
/// without running git: through subdirectories, a worktree's `.git` file,
/// a detached HEAD, and nothing outside a repository.
#[test]
fn prompts_report_the_git_branch() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let repo = sb.home.join("proj");
    std::fs::create_dir_all(repo.join(".git/worktrees/wt")).unwrap();
    std::fs::create_dir_all(repo.join("src/deep")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/über\n").unwrap();
    std::fs::write(repo.join(".git/worktrees/wt/HEAD"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
    let wt = sb.home.join("wt");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(wt.join(".git"), "gitdir: ../proj/.git/worktrees/wt\n").unwrap();
    let launch = sb.launch_with(no_highlighting(), None);
    let mut sh = PtyShell::start(&sb, &launch);
    assert!(sh.text().contains("\x1b]7337;git=\x07"), "home isn't a repository");
    for (dir, want) in [("~/proj", "feat/%C3%BCber"), ("~/proj/src/deep", "feat/%C3%BCber"), ("~/wt", "0123456"), ("~", "")] {
        let start = sh.out.len();
        sh.run(&format!("cd {dir}"));
        sh.wait_for_from(start, format!("\x1b]7337;git={want}\x07").as_bytes());
    }
}

/// A program that leaves a block cursor behind (nvim and yazi send CSI 2 q
/// on exit) doesn't keep it at the next prompt: the shell resets the shape
/// to the one set in goatty (CSI 0 q).
#[test]
fn prompts_after_a_command_reset_the_cursor_shape() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let launch = sb.launch_with(no_highlighting(), None);
    let mut sh = PtyShell::start(&sb, &launch);
    let start = sh.out.len();
    sh.run(r"printf '\e[2 q'");
    sh.wait_for_from(start, b"\x1b]133;D;0\x07\x1b[0 q");
}

/// goatty's right-click menu (#186) reads and changes the typed line
/// through private key sequences bound to zle widgets.
#[test]
fn command_line_widgets_report_and_change_the_line() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let launch = sb.launch_with(no_highlighting(), None);
    let mut sh = PtyShell::start(&sb, &launch);
    assert!(sh.text().contains("\x1b]7337;zle=1\x07"), "the prompt says the widgets are there");
    // An "editor" that leaves the file as it is.
    sh.run("export VISUAL=true");

    // The typed line comes back percent-encoded, multibyte and all.
    let start = sh.out.len();
    sh.input.write("echo 'a%b' ✓".as_bytes()).unwrap();
    sh.input.write(b"\x1b[7337;1~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;line=echo %27a%25b%27 %E2%9C%93\x07");

    // sudo goes in front, and comes off again; the line stays as typed.
    sh.input.write(b"\x1b[7337;2~\x1b[7337;1~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;line=sudo echo %27a%25b%27 %E2%9C%93\x07");
    sh.input.write(b"\x1b[7337;2~\x1b[7337;1~").unwrap();
    let again = sh.out.len();
    sh.wait_for_from(again, b"\x1b]7337;line=echo %27a%25b%27 %E2%9C%93\x07");

    // Taking sudo away with the cursor at the end keeps it at the end.
    sh.input.write(b"\x1b[7337;2~X\x1b[7337;1~").unwrap();
    let again = sh.out.len();
    sh.wait_for_from(again, b"\x1b]7337;line=sudo echo %27a%25b%27 %E2%9C%93X\x07");
    sh.input.write(b"\x1b[7337;2~Y\x1b[7337;1~").unwrap();
    let again = sh.out.len();
    sh.wait_for_from(again, b"\x1b]7337;line=echo %27a%25b%27 %E2%9C%93XY\x07");

    // The editor owns the terminal while it runs: goatty hears so.
    let start = sh.out.len();
    sh.input.write(b"\x1b[7337;3~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;zle=0\x07");
    sh.wait_for_from(start, b"\x1b]7337;zle=1\x07");
    sh.wait_for_idle();
    sh.input.write(b"\x1b[7337;1~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;line=echo %27a%25b%27 %E2%9C%93XY\x07");

    // Clearing empties it; on an empty line, sudo takes the last command.
    sh.input.write(b"\x1b[7337;4~\x1b[7337;1~").unwrap();
    sh.wait_for_from(again, b"\x1b]7337;line=\x07");
    sh.run("true marker");
    let start = sh.out.len();
    sh.input.write(b"\x1b[7337;2~\x1b[7337;1~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;line=sudo true marker\x07");
    sh.input.write(b"\x1b[7337;4~").unwrap();

    // Clearing the terminal (#486): the scrollback goes after the screen
    // (whose erase moves it into the scrollback), and the line stays.
    sh.wait_for_idle();
    sh.input.write(b"echo kept").unwrap();
    sh.wait_for_idle();
    let start = sh.out.len();
    sh.input.write(b"\x1b[7337;5~").unwrap();
    sh.wait_for_from(start, b"\x1b[3J");
    let out = &sh.out[start..];
    let scrollback = out.windows(4).position(|w| w == b"\x1b[3J").unwrap();
    let before = &out[..scrollback];
    assert!(before.windows(4).any(|w| w == b"\x1b[2J") || before.windows(3).any(|w| w == b"\x1b[J"), "the screen clears first: {out:?}");
    sh.input.write(b"\x1b[7337;1~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;line=echo kept\x07");
    // Clearing everything empties the line too.
    let start = sh.out.len();
    sh.input.write(b"\x1b[7337;6~\x1b[7337;1~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;line=\x07");
    let _ = sh.input.write(b"exit\r");
}

fn cached_entries(init_dir: &Path, prefix: &str, zwc: bool) -> Vec<PathBuf> {
    let want_prefix = format!("{prefix}-");
    let want_suffix = if zwc { ".zsh.zwc" } else { ".zsh" };
    let Ok(rd) = std::fs::read_dir(init_dir) else { return Vec::new() };
    let mut paths: Vec<PathBuf> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let s = name.to_string_lossy();
            let rest = s.strip_prefix(&want_prefix)?;
            let tag = rest.strip_suffix(want_suffix)?;
            (!tag.is_empty() && !tag.contains('-')).then(|| e.path())
        })
        .collect();
    paths.sort();
    paths
}

#[test]
fn cached_tool_inits_hit_cache_and_preserve_global_scope() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    // Keep only our fake starship and fzf on PATH.
    let _ = std::fs::remove_file(sb.home.join("userbin/starship"));
    let sysbin = sb.home.join("sysbin");
    exe(
        &sysbin.join("starship"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo 'starship 1.27.0'; exit 0; }
echo \"starship:$*\" >> \"$HOME/init-calls\"
case \"$1\" in
  init)
    cat <<'EOF'
typeset starship_scoped=1
PROMPT='fake-starship-v1> '
PROMPT2=\"$(starship prompt --continuation)\"
EOF
    ;;
  prompt)
    if [ \"${STARSHIP_SHELL:-}\" = zsh ]; then
      printf '%%{\\033[90m%%}cont-v1>%%{\\033[0m%%} '
    else
      printf '\\033[90mcont-v1>\\033[0m '
    fi
    ;;
esac
",
    );
    exe(
        &sysbin.join("fzf"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo '0.74.5'; exit 0; }
echo \"fzf:$*\" >> \"$HOME/init-calls\"
if [ \"$1\" = --zsh ]; then
  cat <<'EOF'
typeset fzf_scoped=1
fzf_v=1
EOF
fi
",
    );

    let mut settings = no_highlighting();
    settings.edit_plugin("fzf-tab", |p| p.enabled = false);
    settings.edit_plugin("autosuggestions", |p| p.enabled = false);
    let launch = sb.launch_with(settings, None);

    let first = pty_session(
        &sb,
        &launch,
        &["print -r -- \"starship_scoped=$starship_scoped fzf_scoped=$fzf_scoped fzf_v=$fzf_v p2=[${(V)PROMPT2}]\""],
    );
    assert!(
        first.contains("starship_scoped=1 fzf_scoped=1 fzf_v=1 p2=[%{\\e[90m%}cont-v1>%{\\e[0m%} ]")
            || first.contains("starship_scoped=1 fzf_scoped=1 fzf_v=1 p2=[%{^[[90m%}cont-v1>%{^[[0m%} ]"),
        "{first}"
    );
    let calls_after_first = std::fs::read_to_string(sb.home.join("init-calls")).unwrap_or_default();
    assert_eq!(calls_after_first.lines().filter(|l| l.starts_with("starship:init")).count(), 1, "{calls_after_first}");
    assert_eq!(calls_after_first.lines().filter(|l| l.starts_with("starship:prompt --continuation")).count(), 1, "{calls_after_first}");
    assert_eq!(calls_after_first.lines().filter(|l| l.starts_with("fzf:--zsh")).count(), 1, "{calls_after_first}");

    let init_dir = sb.dirs.init_cache_dir();
    for (prefix, zwc) in [("starship", false), ("starship", true), ("fzf", false), ("fzf", true)] {
        let files = cached_entries(&init_dir, prefix, zwc);
        assert_eq!(files.len(), 1, "expected 1 {prefix} cache file (zwc={zwc}), got {files:?}");
        let meta = std::fs::metadata(&files[0]).unwrap();
        assert!(meta.len() > 0, "{} is empty", files[0].display());
    }

    // Second startup hits both caches without spawning starship or fzf.
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let second = pty_session(
        &sb,
        &launch,
        &["print -r -- \"starship_scoped=$starship_scoped fzf_scoped=$fzf_scoped fzf_v=$fzf_v p2=[${(V)PROMPT2}]\""],
    );
    assert!(
        second.contains("starship_scoped=1 fzf_scoped=1 fzf_v=1 p2=[%{\\e[90m%}cont-v1>%{\\e[0m%} ]")
            || second.contains("starship_scoped=1 fzf_scoped=1 fzf_v=1 p2=[%{^[[90m%}cont-v1>%{^[[0m%} ]"),
        "{second}"
    );
    let calls_after_second = std::fs::read_to_string(sb.home.join("init-calls")).unwrap_or_default();
    assert!(calls_after_second.trim().is_empty(), "expected cache hit with no subprocess spawns, got:\n{calls_after_second}");
}

#[test]
fn cached_tool_inits_invalidate_on_updates_and_config_changes() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let _ = std::fs::remove_file(sb.home.join("userbin/starship"));

    // Symlink in sysbin pointing into versioned directories (like bin/starship -> tools/starship/<ver>/starship)
    // so it always stays ahead of any host /usr/bin/starship on PATH.
    let v1_dir = sb.dirs.tools_dir().join("starship/1.0.0");
    std::fs::create_dir_all(&v1_dir).unwrap();
    exe(
        &v1_dir.join("starship"),
        "#!/bin/sh
echo \"v1:$*\" >> \"$HOME/init-calls\"
case \"$1\" in
  init) echo 'PROMPT=\"starship-v1> \"'; echo 'PROMPT2=\"$(starship prompt --continuation)\"' ;;
  prompt) printf 'cont-v1> ' ;;
esac
",
    );
    let starship_link = sb.home.join("sysbin/starship");
    std::os::unix::fs::symlink(v1_dir.join("starship"), &starship_link).unwrap();

    // fzf in sysbin so we can also test replacing a binary file directly.
    let fzf_path = sb.home.join("sysbin/fzf");
    exe(
        &fzf_path,
        "#!/bin/sh
[ \"$1\" = --version ] && { echo '0.74.5'; exit 0; }
echo \"fzf1:$*\" >> \"$HOME/init-calls\"
[ \"$1\" = --zsh ] && echo 'fzf_v=1'
",
    );

    let mut settings = no_highlighting();
    settings.edit_plugin("fzf-tab", |p| p.enabled = false);
    settings.edit_plugin("autosuggestions", |p| p.enabled = false);
    let launch = sb.launch_with(settings.clone(), None);

    let out1 = pty_session(&sb, &launch, &["print -r -- \"p=[$PROMPT] p2=[$PROMPT2] fzf=$fzf_v\""]);
    assert!(out1.contains("starship-v1> ") && out1.contains("p2=[cont-v1> ] fzf=1"), "{out1}");

    // 1) Update via symlink target switch (1.0.0 -> 2.0.0).
    let v2_dir = sb.dirs.tools_dir().join("starship/2.0.0");
    std::fs::create_dir_all(&v2_dir).unwrap();
    exe(
        &v2_dir.join("starship"),
        "#!/bin/sh
echo \"v2:$*\" >> \"$HOME/init-calls\"
case \"$1\" in
  init) echo 'PROMPT=\"starship-v2> \"'; echo 'PROMPT2=\"$(starship prompt --continuation)\"' ;;
  prompt) printf 'cont-v2> ' ;;
esac
",
    );
    let tmp_link = sb.home.join("sysbin/.starship.tmp");
    std::os::unix::fs::symlink(v2_dir.join("starship"), &tmp_link).unwrap();
    std::fs::rename(&tmp_link, &starship_link).unwrap();

    // 2) Update fzf in-place on disk with new content/size.
    exe(
        &fzf_path,
        "#!/bin/sh
[ \"$1\" = --version ] && { echo '0.74.5'; exit 0; }
echo \"fzf2:$*\" >> \"$HOME/init-calls\"
[ \"$1\" = --zsh ] && echo 'fzf_v=2_updated_binary'
",
    );

    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let out2 = pty_session(&sb, &launch, &["print -r -- \"p=[$PROMPT] p2=[$PROMPT2] fzf=$fzf_v\""]);
    assert!(out2.contains("starship-v2> ") && out2.contains("p2=[cont-v2> ] fzf=2_updated_binary"), "{out2}");
    let calls = std::fs::read_to_string(sb.home.join("init-calls")).unwrap_or_default();
    assert!(calls.contains("v2:init") && calls.contains("fzf2:--zsh"), "{calls}");

    // 3) Changing starship config invalidates the Starship cache even without binary update.
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let mut s_cfg = settings.clone();
    s_cfg.prompt.character.success = ">>".into();
    let launch_cfg = sb.launch_with(s_cfg, None);
    let out3 = pty_session(&sb, &launch_cfg, &["print -r -- \"p=[$PROMPT] p2=[$PROMPT2]\""]);
    assert!(out3.contains("starship-v2> "), "{out3}");
    let calls_cfg = std::fs::read_to_string(sb.home.join("init-calls")).unwrap_or_default();
    assert!(calls_cfg.contains("v2:init"), "config generation change should re-run starship init: {calls_cfg}");

    // 4) PATH shadowing by an earlier binary invalidates cache.
    let shadow_dir = sb.home.join("shadowbin");
    std::fs::create_dir_all(&shadow_dir).unwrap();
    exe(
        &shadow_dir.join("starship"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo 'starship 1.27.0'; exit 0; }
echo \"shadow:$*\" >> \"$HOME/init-calls\"
case \"$1\" in
  init) echo 'PROMPT=\"starship-shadow> \"'; echo 'PROMPT2=\"$(starship prompt --continuation)\"' ;;
  prompt) printf 'cont-shadow> ' ;;
esac
",
    );
    sb.file(".zshenv", "path=($HOME/shadowbin $path)\n");
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let out4 = pty_session(&sb, &launch_cfg, &["print -r -- \"p=[$PROMPT] p2=[$PROMPT2]\""]);
    assert!(out4.contains("starship-shadow> ") && out4.contains("p2=[cont-shadow> ]"), "{out4}");

    // 5) prefer_user_config=true watches $HOME/.config/starship.toml (even when XDG_CONFIG_HOME points elsewhere)
    //    and regenerates even on a same-size, same-second edit.
    let user_cfg_dir = sb.home.join(".config");
    let xdg_cfg_dir = sb.home.join("other-xdg-config");
    std::fs::create_dir_all(&user_cfg_dir).unwrap();
    std::fs::create_dir_all(&xdg_cfg_dir).unwrap();
    let user_toml = user_cfg_dir.join("starship.toml");
    std::fs::write(&user_toml, "continuation_prompt = 'u1> '\n").unwrap();
    std::fs::write(xdg_cfg_dir.join("starship.toml"), "continuation_prompt = 'xdg> '\n").unwrap();
    exe(
        &shadow_dir.join("starship"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo 'starship 1.27.0'; exit 0; }
echo \"usercfg:$*\" >> \"$HOME/init-calls\"
case \"$1\" in
  init) echo 'PROMPT=\"starship-user> \"'; echo 'PROMPT2=\"$(starship prompt --continuation)\"' ;;
  prompt) grep -q 'u2>' \"$HOME/.config/starship.toml\" && printf 'u2> ' || printf 'u1> ' ;;
esac
",
    );
    let mut s_user = settings.clone();
    s_user.edit_plugin("starship", |p| {
        p.settings.insert("prefer_user_config".into(), true.into());
    });
    let mut launch_user = sb.launch_with(s_user, None);
    launch_user.env.push(("XDG_CONFIG_HOME".into(), xdg_cfg_dir.to_string_lossy().into_owned()));
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let out5a = pty_session(&sb, &launch_user, &["print -r -- \"p2=[$PROMPT2]\""]);
    assert!(out5a.contains("p2=[u1> ]"), "{out5a}");
    // Same byte length as 'u1> ' to verify subsecond timestamps catch same-size edits too.
    std::fs::write(&user_toml, "continuation_prompt = 'u2> '\n").unwrap();
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let out5b = pty_session(&sb, &launch_user, &["print -r -- \"p2=[$PROMPT2]\""]);
    assert!(out5b.contains("p2=[u2> ]"), "{out5b}");
    let calls_u = std::fs::read_to_string(sb.home.join("init-calls")).unwrap_or_default();
    assert!(calls_u.contains("usercfg:init"), "editing ~/.config/starship.toml should re-run starship init: {calls_u}");

    // 6) TERM=dumb uses separate starship-dumb cache and doesn't poison TERM=xterm-256color PROMPT2.
    let mut launch_dumb = launch_user.clone();
    launch_dumb.env.push(("TERM".into(), "dumb".into()));
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let out_dumb = sb.run(&launch_dumb, "print -r -- \"p2=[$PROMPT2]\"");
    assert!(String::from_utf8_lossy(&out_dumb.stderr).trim().is_empty());
    let init_dir = sb.dirs.init_cache_dir();
    assert_eq!(cached_entries(&init_dir, "starship-dumb", false).len(), 1);
    assert!(!cached_entries(&init_dir, "starship", false).is_empty());
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let out_xterm = pty_session(&sb, &launch_user, &["print -r -- \"p2=[$PROMPT2]\""]);
    assert!(out_xterm.contains("p2=[u2> ]"), "{out_xterm}");
    assert!(
        std::fs::read_to_string(sb.home.join("init-calls")).unwrap_or_default().trim().is_empty(),
        "TERM=dumb run must not clobber TERM=xterm-256color cache"
    );

    // 7) ZSH_VERSION mismatch in cache header invalidates cache.
    let star_caches = cached_entries(&init_dir, "starship", false);
    let star_cache = star_caches
        .iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|c| c.contains("PROMPT2='u2> '")))
        .expect("missing active starship cache entry for u2");
    let contents = std::fs::read_to_string(star_cache).unwrap();
    let mut lines = contents.lines();
    let first_line = lines.next().unwrap();
    let rest: Vec<&str> = lines.collect();
    let stale_hdr = first_line.replacen("v2|", "v2|0.0.0-stale|", 1);
    std::fs::write(star_cache, format!("{stale_hdr}\n{}\n", rest.join("\n"))).unwrap();
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let out7 = pty_session(&sb, &launch_user, &["print -r -- \"p2=[$PROMPT2]\""]);
    assert!(out7.contains("p2=[u2> ]"), "{out7}");
    assert!(
        std::fs::read_to_string(sb.home.join("init-calls")).unwrap_or_default().contains("usercfg:init"),
        "header version mismatch must re-cache"
    );
}

#[test]
fn cached_tool_init_fallbacks_and_hostile_shell_options() {
    use std::os::unix::fs::PermissionsExt;
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh.clone());
    let _ = std::fs::remove_file(sb.home.join("userbin/starship"));
    let sysbin = sb.home.join("sysbin");
    exe(
        &sysbin.join("starship"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo 'starship 1.27.0'; exit 0; }
case \"$1\" in
  init)
    echo 'PROMPT=\"starship-ok> \"'
    echo 'PROMPT2=\"$(starship prompt --continuation)\"'
    ;;
  prompt)
    printf 'cont-strict> '
    ;;
esac
",
    );
    exe(
        &sysbin.join("fzf"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo '0.74.5'; exit 0; }
[ \"$1\" = --zsh ] && echo 'fzf_ok=1'
",
    );
    // Hostile user options, function shadows, and aliases (defined after functions)
    // must not break caching or sourcing.
    sb.file(
        ".zshenv",
        "setopt noclobber shwordsplit\n\
         function read { return 1 }\n\
         function zstat { return 1 }\n\
         alias mv='mv -i' rm='rm -i' mkdir='false' eval='false' source='false' read='false' zstat='false'\n",
    );
    let mut settings = no_highlighting();
    settings.edit_plugin("fzf-tab", |p| p.enabled = false);
    settings.edit_plugin("autosuggestions", |p| p.enabled = false);
    let launch = sb.launch_with(settings.clone(), None);

    // 1a) Verify cold-cache generation, zcompile, and _goatty_starship_post PROMPT2 rewriting
    //     all succeed under ksharrays + nounset + errexit with zero stderr.
    let init_dir = sb.dirs.init_cache_dir();
    let _ = std::fs::remove_dir_all(&init_dir);
    let strict_out = sb.run(
        &launch,
        "command rm -rf -- \"${_goatty_cache}/init\"\n\
         builtin eval \"$(command sed -n '/^_goatty_cached_init()/,/^}/p' \"$_goatty_dir/.zshrc\")\"\n\
         setopt ksharrays nounset errexit\n\
         typeset -A goatty_settings=()\n\
         builtin unset STARSHIP_CONFIG PROMPT PROMPT2\n\
         builtin source -- \"$_goatty_dir/plugins/starship/zsh/init.zsh\"\n\
         print -r -- \"strict-ok:$PROMPT|p2=$PROMPT2\"",
    );
    assert!(strict_out.status.success(), "strict opts failed: {}", String::from_utf8_lossy(&strict_out.stderr));
    assert!(
        String::from_utf8_lossy(&strict_out.stderr).trim().is_empty(),
        "strict stderr: {}",
        String::from_utf8_lossy(&strict_out.stderr)
    );
    assert!(stdout(&strict_out).contains("strict-ok:starship-ok> |p2=cont-strict> "), "{}", stdout(&strict_out));
    assert_eq!(cached_entries(&init_dir, "starship", false).len(), 1);

    // 1b) Normal run populates/hits cache cleanly under hostile options, aliases, and function shadows,
    //     and zcompile -U does not bake builder aliases into compiled .zwc entries.
    let _ = std::fs::remove_dir_all(&init_dir);
    sb.file(
        ".zshenv",
        "setopt noclobber shwordsplit\n\
         function read { return 1 }\n\
         function zstat { return 1 }\n\
         probe_cmd() { builtin print -r -- GOOD_FN }\n\
         alias mv='mv -i' rm='rm -i' mkdir='false' eval='false' source='false' read='false' zstat='false' probe_cmd='echo BAD_ALIAS'\n",
    );
    exe(
        &sysbin.join("starship"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo 'starship 1.27.0'; exit 0; }
[ \"$1\" = init ] && echo 'PROMPT=\"starship-ok:$(probe_cmd)> \"'
",
    );
    let out1 = sb.run(&launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(String::from_utf8_lossy(&out1.stderr).trim().is_empty(), "stderr: {}", String::from_utf8_lossy(&out1.stderr));
    assert_eq!(cached_entries(&init_dir, "starship", false).len(), 1);
    // Drop the alias for the second (cached .zwc) run: compiled code must resolve probe_cmd to GOOD_FN, not BAD_ALIAS.
    sb.file(
        ".zshenv",
        "setopt noclobber shwordsplit\n\
         function read { return 1 }\n\
         function zstat { return 1 }\n\
         alias mv='mv -i' rm='rm -i' mkdir='false' eval='false' source='false' read='false' zstat='false'\n\
         probe_cmd() { builtin print -r -- GOOD_FN }\n",
    );
    let out1_cached = sb.run(&launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(stdout(&out1_cached).contains("p=[starship-ok:GOOD_FN> ]"), "{}", stdout(&out1_cached));

    // 2) Failing tool (exit 1) and empty stdout (exit 0) do not cache broken state or delete valid entries.
    let valid_before = cached_entries(&init_dir, "starship", false);
    assert_eq!(valid_before.len(), 1);
    exe(&sysbin.join("starship"), "#!/bin/sh\n[ \"$1\" = --version ] && { echo 'starship 1.27.0'; exit 0; }\nexit 1\n");
    let out_broken = sb.run(&launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(!stdout(&out_broken).contains("starship-ok:"), "stale cache used after failure: {}", stdout(&out_broken));
    assert!(valid_before[0].exists(), "failing run must not remove an earlier valid cache entry");
    assert_eq!(cached_entries(&init_dir, "starship", false).len(), 1, "failing run must not write a new entry");

    exe(&sysbin.join("starship"), "#!/bin/sh\n[ \"$1\" = --version ] && { echo 'starship 1.27.0'; exit 0; }\nexit 0\n");
    let out_empty = sb.run(&launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(!stdout(&out_empty).contains("starship-ok:"), "stale cache used after empty exit 0: {}", stdout(&out_empty));
    assert_eq!(cached_entries(&init_dir, "starship", false).len(), 1, "empty output must not write a new entry");

    // 3) Syntactically invalid tool output (fails zcompile) is never promoted into the cache file.
    let _ = std::fs::remove_dir_all(&init_dir);
    exe(
        &sysbin.join("starship"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo 'starship 1.27.0'; exit 0; }
[ \"$1\" = init ] && echo 'if then broken'
",
    );
    let _ = sb.run(&launch, "true");
    assert!(cached_entries(&init_dir, "starship", false).is_empty(), "syntax-broken output must not be cached");

    // 4) Non-directory at init/ pathname forces cache creation to fail regardless of runner privileges,
    //    and falls back cleanly to in-memory eval with zero stderr.
    exe(
        &sysbin.join("starship"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo 'starship 1.27.0'; exit 0; }
echo \"ro:$*\" >> \"$HOME/init-calls\"
[ \"$1\" = init ] && echo 'PROMPT=\"starship-ro> \"'
",
    );
    let _ = std::fs::remove_dir_all(&init_dir);
    std::fs::write(&init_dir, b"not a directory").unwrap();
    let out_ro_parent = sb.run(&launch, "print -r -- \"p=[$PROMPT]\"");
    let out_ro_pty = pty_session(&sb, &launch, &["print -r -- \"p=[$PROMPT] fzf=$fzf_ok\""]);
    std::fs::remove_file(&init_dir).unwrap();
    assert!(
        String::from_utf8_lossy(&out_ro_parent.stderr).trim().is_empty(),
        "unwritable cache path leaked stderr: {}",
        String::from_utf8_lossy(&out_ro_parent.stderr)
    );
    assert!(stdout(&out_ro_parent).contains("starship-ro> "), "{}", stdout(&out_ro_parent));
    assert!(out_ro_pty.contains("starship-ro> ") && out_ro_pty.contains("fzf=1"), "{out_ro_pty}");

    // 5) Active advisory zsystem flock falls back to eval without hanging or failing;
    //    killing the lock holder releases the kernel lock cleanly for subsequent runs.
    use std::io::BufRead;
    std::fs::create_dir_all(&init_dir).unwrap();
    std::fs::set_permissions(&init_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lock_path = init_dir.join(".lock-starship");
    let mut holder = Command::new(&zsh)
        .env_clear()
        .envs(sb.base_env())
        .envs(launch.env.iter().cloned())
        .current_dir(&sb.home)
        .args([
            "-fc",
            "zmodload -F zsh/system b:zsystem && { : >>! \"$1\"; } && zsystem flock -t 0 -f fd -- \"$1\" && printf 'locked\\n' && IFS= read -r _",
            "_",
            lock_path.to_str().unwrap(),
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(holder.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "locked");

    let out_locked = sb.run(&launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(String::from_utf8_lossy(&out_locked.stderr).trim().is_empty());
    assert!(stdout(&out_locked).contains("starship-ro> "));
    assert!(cached_entries(&init_dir, "starship", false).is_empty(), "active lock prevented write");

    let _ = holder.kill();
    let _ = holder.wait();
    let out_unlocked = sb.run(&launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(String::from_utf8_lossy(&out_unlocked.stderr).trim().is_empty());
    assert!(stdout(&out_unlocked).contains("starship-ro> "));
    assert_eq!(cached_entries(&init_dir, "starship", false).len(), 1, "cache populated once lock released");

    // 6) Security: group/other-writable init dir, non-sticky 0o777 ancestor dir, or unsafe .zwc
    //    is never written to or sourced.
    let _ = std::fs::remove_dir_all(&init_dir);
    std::fs::create_dir_all(&init_dir).unwrap();
    std::fs::set_permissions(&init_dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    let out_unsafe_dir = sb.run(&launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(String::from_utf8_lossy(&out_unsafe_dir.stderr).trim().is_empty());
    assert!(stdout(&out_unsafe_dir).contains("starship-ro> "));
    assert!(cached_entries(&init_dir, "starship", false).is_empty(), "group/other-writable dir must not be used");

    let unsafe_parent = sb.home.join("shared-nonsticky");
    std::fs::create_dir_all(&unsafe_parent).unwrap();
    std::fs::set_permissions(&unsafe_parent, std::fs::Permissions::from_mode(0o777)).unwrap();
    let unsafe_xdg = unsafe_parent.join("xdg");
    let unsafe_dirs = goatty_shell::Dirs::under(&unsafe_xdg);
    let mut unsafe_settings = settings.clone();
    unsafe_settings.shell.import.enabled = false;
    unsafe_settings.shell.program = Some(zsh.clone());
    let unsafe_ctx = goatty_shell::import::Context::new(sb.home.clone(), Some(zsh.clone()), sb.base_env(), &unsafe_dirs.zsh_dir());
    let mut unsafe_launch = Launcher::new(Some(unsafe_dirs.clone()), Some(sb.home.join("goattyd")))
        .with_import_context(unsafe_ctx)
        .launch(&Effective::plain(unsafe_settings));
    assert!(unsafe_launch.managed);
    unsafe_launch.env.retain(|(k, _)| k != "GOATTY_ORIG_ZDOTDIR");
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let out_unsafe_parent = sb.run(&unsafe_launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(String::from_utf8_lossy(&out_unsafe_parent.stderr).trim().is_empty());
    assert!(stdout(&out_unsafe_parent).contains("starship-ro> "));
    assert!(!unsafe_dirs.init_cache_dir().exists(), "non-sticky 0777 ancestor must block cache dir creation");
    // Even if init_cache_dir() itself is pre-created with 0700 under the 0777 non-sticky ancestor, reject it.
    std::fs::create_dir_all(unsafe_dirs.init_cache_dir()).unwrap();
    std::fs::set_permissions(unsafe_dirs.init_cache_dir(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = sb.run(&unsafe_launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(
        cached_entries(&unsafe_dirs.init_cache_dir(), "starship", false).is_empty(),
        "non-sticky 0777 ancestor must block cache writes even when init/ is 0700"
    );
    std::fs::set_permissions(&unsafe_parent, std::fs::Permissions::from_mode(0o700)).unwrap();

    std::fs::set_permissions(&init_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = sb.run(&launch, "true");
    let zwc = cached_entries(&init_dir, "starship", true);
    assert_eq!(zwc.len(), 1);
    std::fs::set_permissions(&zwc[0], std::fs::Permissions::from_mode(0o664)).unwrap();
    // Overwrite the .zsh body with a sentinel (making it newer than .zwc too): if the
    // unsafe .zwc were ignored on cache hit, zsh would source the sentinel instead of regenerating.
    let zsh_cache = cached_entries(&init_dir, "starship", false);
    let mut lines: Vec<String> = std::fs::read_to_string(&zsh_cache[0]).unwrap().lines().map(str::to_string).collect();
    lines[1] = "PROMPT=\"from-stale-body> \"".into();
    std::fs::write(&zsh_cache[0], format!("{}\n", lines.join("\n"))).unwrap();
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let out_unsafe_zwc = sb.run(&launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(stdout(&out_unsafe_zwc).contains("starship-ro> "), "unsafe .zwc mode must reject cache hit: {}", stdout(&out_unsafe_zwc));
    assert!(
        std::fs::read_to_string(sb.home.join("init-calls")).unwrap_or_default().contains("ro:init"),
        "unsafe .zwc must force starship regeneration"
    );

    // 7) Missing .zwc with a syntax-broken .zsh body (retaining a valid key header) is rejected and regenerated.
    let zsh_cache2 = cached_entries(&init_dir, "starship", false);
    let zwc2 = cached_entries(&init_dir, "starship", true);
    assert_eq!(zsh_cache2.len(), 1);
    assert_eq!(zwc2.len(), 1);
    std::fs::remove_file(&zwc2[0]).unwrap();
    let hdr_only = std::fs::read_to_string(&zsh_cache2[0]).unwrap().lines().next().unwrap().to_string();
    std::fs::write(&zsh_cache2[0], format!("{hdr_only}\nif then broken\n")).unwrap();
    let _ = std::fs::remove_file(sb.home.join("init-calls"));
    let out_missing_zwc = sb.run(&launch, "print -r -- \"p=[$PROMPT]\"");
    assert!(
        String::from_utf8_lossy(&out_missing_zwc.stderr).trim().is_empty(),
        "missing .zwc leaked stderr: {}",
        String::from_utf8_lossy(&out_missing_zwc.stderr)
    );
    assert!(stdout(&out_missing_zwc).contains("starship-ro> "));
    assert!(
        std::fs::read_to_string(sb.home.join("init-calls")).unwrap_or_default().contains("ro:init"),
        "missing .zwc must trigger regeneration instead of sourcing broken .zsh"
    );
    assert_eq!(cached_entries(&init_dir, "starship", true).len(), 1, "missing .zwc must be rebuilt");

    // 8) fzf init warnings emitted at source time are preserved on cache hits.
    let _ = std::fs::remove_dir_all(&init_dir);
    exe(
        &sysbin.join("fzf"),
        "#!/bin/sh
[ \"$1\" = --version ] && { echo '0.74.5'; exit 0; }
[ \"$1\" = --zsh ] && printf '%s\\n' 'fzf_ok=warn' 'builtin print -u2 -- \"fzf-setup-warning\"'
",
    );
    let out_fzf_cold = pty_session(&sb, &launch, &["print -r -- \"fzf=$fzf_ok\""]);
    assert!(out_fzf_cold.contains("fzf=warn") && out_fzf_cold.contains("fzf-setup-warning"), "{out_fzf_cold}");
    let out_fzf_warm = pty_session(&sb, &launch, &["print -r -- \"fzf=$fzf_ok\""]);
    assert!(out_fzf_warm.contains("fzf=warn") && out_fzf_warm.contains("fzf-setup-warning"), "{out_fzf_warm}");
}

// ---- goatty's shell in every terminal (#283) ---------------------------------

impl Sandbox {
    /// Build the generation (import off) and add goatty's line to the
    /// sandbox's `.zshenv` (after `zshenv`, the user's own content).
    fn hook(&self, zshenv: &str) -> goatty_shell::everywhere::Hook<'_> {
        self.launch_with(no_highlighting(), None);
        self.file(".zshenv", zshenv);
        let files = goatty_shell::everywhere::zshenv_files(Some(&self.zsh), &self.home, &self.base_env(), &self.dirs.zsh_dir(), None);
        let hook = goatty_shell::everywhere::Hook::new(&self.dirs, &self.home, files);
        hook.enable().unwrap();
        self.refreshed_at(SystemTime::now() + Duration::from_secs(3600));
        // Finding the files ran the user's .zshenv once.
        let _ = std::fs::remove_file(self.home.join("trace"));
        hook
    }

    /// Pretend the last refresh happened `at` (in the future: nothing is
    /// newer, so hooked shells don't ask the sandbox's fake goattyd).
    fn refreshed_at(&self, at: SystemTime) {
        let stamp = self.dirs.refresh_stamp();
        std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
        std::fs::File::options().create(true).truncate(false).write(true).open(&stamp).unwrap().set_modified(at).unwrap();
    }

    /// A plain `zsh ARGS` as another terminal starts it: no ZDOTDIR, only
    /// the sandbox's environment plus `env`.
    fn plain(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        detached(Command::new(&self.zsh))
            .args(args)
            .env_clear()
            .envs(self.base_env())
            .envs(env.iter().map(|(k, v)| (*k, *v)))
            .current_dir(&self.home)
            .output()
            .unwrap()
    }
}

/// Prints whether goatty's shell loaded (its `goatty-reload`), then ZDOTDIR.
const MANAGED: &str = "print -r -- managed=${+functions[goatty-reload]} zd=${ZDOTDIR-unset}";

#[test]
fn hooked_zshenv_makes_interactive_shells_goattys() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.hook(&traced("zshenv", ""));
    sb.file(".zprofile", &traced("zprofile", "path=($HOME/userbin $path)\n"));
    sb.file(".zshrc", &traced("zshrc", ""));

    // An interactive login shell (an SSH login, a terminal): goatty's shell,
    // the user's .zshenv and .zprofile once, ZDOTDIR theirs again afterwards.
    let o = sb.plain(&["-l", "-i", "-c", MANAGED], &[]);
    assert_eq!(stdout(&o).trim(), "managed=1 zd=unset", "stderr: {}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(sb.trace(), ["zshenv:unset", "zprofile:unset"], ".zshrc stays out (shell.zsh.user_rc is off)");

    // Interactive, not login (VS Code on Linux, tmux with a default-command).
    let o = sb.plain(&["-i", "-c", MANAGED], &[]);
    assert_eq!(stdout(&o).trim(), "managed=1 zd=unset", "stderr: {}", String::from_utf8_lossy(&o.stderr));

    // Scripts and `zsh -c` stay plain, and so does the escape hatch.
    assert_eq!(stdout(&sb.plain(&["-c", MANAGED], &[])).trim(), "managed=0 zd=unset");
    for off in ["0", "false", "OFF"] {
        let o = sb.plain(&["-i", "-c", MANAGED], &[("GOATTY_SHELL_MANAGED", off)]);
        assert_eq!(stdout(&o).trim(), "managed=0 zd=unset", "GOATTY_SHELL_MANAGED={off}");
    }

    // Nested shells (and `exec zsh`) from a hooked shell are goatty's too, and
    // a shell goattyd started doesn't loop through the hook: the user's
    // .zshenv runs once per shell.
    std::fs::remove_file(sb.home.join("trace")).unwrap();
    let o = sb.plain(&["-i", "-c", &format!("{MANAGED}; {} -i -c '{MANAGED}'", sb.zsh)], &[]);
    assert_eq!(stdout(&o), "managed=1 zd=unset\nmanaged=1 zd=unset\n", "stderr: {}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(sb.trace(), ["zshenv:unset", "zshenv:unset"]);
    std::fs::remove_file(sb.home.join("trace")).unwrap();
    let launch = sb.launch_with(no_highlighting(), None);
    let o = sb.run(&launch, MANAGED);
    assert_eq!(stdout(&o).trim(), "managed=1 zd=unset", "stderr: {}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(sb.trace(), ["zshenv:unset", "zprofile:unset"]);
}

#[test]
fn hooked_zshenv_keeps_the_users_zdotdir() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    // The common ~/.config/zsh pattern: ~/.zshenv sets ZDOTDIR, the rest lives there.
    let zd = sb.home.join(".config/zsh");
    let hook_line = sb.hook(&format!("{}export ZDOTDIR={}\n", traced("zshenv", ""), zd.display())).lines[1].clone();
    sb.file(".config/zsh/.zprofile", &traced("zprofile", ""));
    sb.file(".config/zsh/.zlogin", &traced("zlogin", ""));
    let o = sb.plain(&["-l", "-i", "-c", MANAGED], &[]);
    assert_eq!(stdout(&o).trim(), format!("managed=1 zd={}", zd.display()), "stderr: {}", String::from_utf8_lossy(&o.stderr));
    let zd_shown = zd.display();
    assert_eq!(sb.trace(), ["zshenv:unset".to_owned(), format!("zprofile:{zd_shown}"), format!("zlogin:{zd_shown}")]);

    // goatty's line went into both files: shells started from a shell
    // inherit ZDOTDIR and read ~/.config/zsh/.zshenv, and stay goatty's.
    assert!(std::fs::read_to_string(zd.join(".zshenv")).unwrap().contains(&hook_line));
    let o = sb.plain(&["-l", "-i", "-c", &format!("{} -i -c '{MANAGED}'", sb.zsh)], &[]);
    assert_eq!(stdout(&o).trim(), format!("managed=1 zd={zd_shown}"), "stderr: {}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn hook_fails_safe_without_goattys_files() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.hook("export MINE=1\n");
    // goatty uninstalled, or its data gone: plain zsh, no errors.
    std::fs::remove_dir_all(&sb.dirs.data).unwrap();
    let o = sb.plain(&["-l", "-i", "-c", &format!("{MANAGED} mine=$MINE")], &[]);
    assert_eq!(stdout(&o).trim(), "managed=0 zd=unset mine=1");
    // Nothing from the hook (Debian's /etc/zsh/zshrc may still complain about
    // compinit in plain zsh without a terminal: that's the system's own).
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!err.contains("entry.zsh") && !err.contains("goatty") && !err.contains("no such file"), "no errors from the hook: {err}");

    // goatty's managed zsh turned off: the line stays and does nothing.
    let sb = Sandbox::new(sb.zsh.clone());
    sb.hook("");
    let mut off = no_highlighting();
    off.shell.managed = false;
    sb.launcher().apply(&Effective::plain(off)).unwrap();
    let o = sb.plain(&["-i", "-c", MANAGED], &[]);
    assert_eq!(stdout(&o).trim(), "managed=0 zd=unset", "stderr: {}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn harvest_with_the_hook_reads_the_users_own_files() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.hook("");
    sb.file(".zshrc", "export FROM_ZSHRC=yes\npath=($HOME/rcbin $path)\n");
    std::fs::create_dir_all(sb.home.join("rcbin")).unwrap();
    let ctx = goatty_shell::import::Context::new(sb.home.clone(), Some(sb.zsh.clone()), sb.base_env(), &sb.dirs.zsh_dir());
    let deadline = goatty_shell::import::Deadline::Wait(Duration::from_secs(20));
    let (ok, record) = goatty_shell::import::refresh(&sb.dirs, goatty_config::ImportFrom::Zsh, &ctx, deadline, true).unwrap().unwrap();
    let h = record.harvest.expect("a harvest");
    assert!(ok, "{:?}", record.failure);
    // goatty's .zshrc doesn't run the user's (user_rc is off), so these prove
    // the harvest bypassed the hook.
    assert!(h.vars.iter().any(|v| v.name == "FROM_ZSHRC" && v.value == "yes"), "{:?}", h.vars);
    assert!(h.added_path().iter().any(|d| d.ends_with("/rcbin")), "{:?}", h.added_path());
    assert!(!h.vars.iter().any(|v| v.name == "STARSHIP_LOG" || v.name.starts_with("FZF_")), "nothing of goatty's: {:?}", h.vars);
    assert_eq!(h.zdotdir, None);
}

/// A shell in a PTY with `env` on top of the sandbox's; returns what it
/// printed until `marker` (the prompt's end) showed `prompts` times after
/// typing each line, then `exit`.
fn pty_raw(sb: &Sandbox, args: &[&str], env: &[(&str, &str)], marker: &[u8], input: &[&str]) -> String {
    let mut all = sb.base_env();
    // The PTY passes the test runner's environment on: a developer's ZDOTDIR
    // must not lead zsh to their own startup files (callers may set one).
    all.push(("ZDOTDIR".into(), sb.home.to_string_lossy().into_owned()));
    all.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let mut cmd = ShellCommand::new(sb.zsh.clone(), args.iter().map(|a| a.to_string()).collect(), all);
    cmd.cwd = Some(sb.home.clone());
    let (pty, mut reader) = Pty::spawn(&cmd, TermSize::new(120, 40)).unwrap();
    let mut keys = pty.input().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut out = Vec::new();
    let wait_prompts = |n: usize, out: &mut Vec<u8>| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while out.windows(marker.len()).filter(|w| *w == marker).count() < n {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(chunk) => out.extend(chunk),
                Err(_) => panic!("waiting for prompt {n} ({:?}):\n{:?}", String::from_utf8_lossy(marker), String::from_utf8_lossy(out)),
            }
        }
    };
    wait_prompts(1, &mut out);
    for (i, line) in input.iter().enumerate() {
        keys.write(format!("{line}\r").as_bytes()).unwrap();
        wait_prompts(i + 2, &mut out);
    }
    keys.write(b"exit\r").unwrap();
    while let Ok(chunk) = rx.recv_timeout(Duration::from_secs(3)) {
        out.extend(chunk);
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn outside_goatty_only_standard_escape_codes_go_out() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.hook("");
    // Another terminal: TERM_PROGRAM and the pane's terminal aren't goatty's
    // (a GOATTY_TTY inherited from a goatty tab doesn't count either).
    let other = [("TERM_PROGRAM", "otherterm"), ("GOATTY_TTY", "/dev/pts/none")];
    let out = pty_raw(&sb, &["-i"], &other, b"\x1b]133;B", &["false", "print -r -- cfg=${STARSHIP_CONFIG:t}"]);
    assert!(!out.contains("7337"), "no goatty-only codes: {out:?}");
    assert!(out.contains("\x1b]133;A") && out.contains("\x1b]133;D;1\x07"), "OSC 133 marks: {out:?}");
    assert!(out.contains("\x1b]7;file://"), "OSC 7: {out:?}");
    // The same hooked shell in a goatty pane (the PTY sets GOATTY_TTY).
    let out = pty_raw(&sb, &["-i"], &[], b"\x1b]133;B", &[]);
    assert!(out.contains("\x1b]7337;zle=1\x07"), "{out:?}");
}

#[test]
fn other_terminals_get_the_prompt_without_nerd_font_icons() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.hook("");
    sb.file(".zprofile", "path=($HOME/userbin $path)\n");
    let plain = sb.dirs.zsh_dir().join("starship-plain.toml");
    let text = std::fs::read_to_string(&plain).unwrap();
    assert!(!text.chars().any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c) || c >= '\u{f0000}'), "no Nerd Font glyphs:\n{text}");
    let cfg = "print -r -- cfg=${STARSHIP_CONFIG:t}";
    let o = sb.plain(&["-l", "-i", "-c", cfg], &[]);
    assert_eq!(stdout(&o).trim(), "cfg=starship-plain.toml", "stderr: {}", String::from_utf8_lossy(&o.stderr));
    let out = pty_raw(&sb, &["-l", "-i"], &[], b"\x1b]133;B", &[cfg]);
    assert!(out.contains("cfg=starship.toml"), "goatty's pane draws the icons itself: {out:?}");
    let toml = |env: &[(&str, &str)]| {
        let o = sb.plain(&["-l", "-i", "-c", cfg], env);
        stdout(&o).trim().trim_start_matches("cfg=").to_owned()
    };
    // Automatic (#302): terminals with Nerd Font glyphs built in keep them,
    // also through SSH (TERM) and tmux (the outer terminal's variables).
    for env in [
        &[("TERM_PROGRAM", "ghostty")][..],
        &[("TERM_PROGRAM", "WezTerm")],
        &[("TERM", "xterm-kitty")],
        &[("TERM", "xterm-ghostty"), ("SSH_CONNECTION", "10.0.0.1 22 10.0.0.2 22")],
        &[("TERM_PROGRAM", "tmux"), ("TERM", "tmux-256color"), ("KITTY_WINDOW_ID", "1")],
    ] {
        assert_eq!(toml(env), "starship.toml", "{env:?}");
    }
    for env in [&[("TERM_PROGRAM", "vscode")][..], &[("TERM_PROGRAM", "tmux"), ("TERM", "tmux-256color")]] {
        assert_eq!(toml(env), "starship-plain.toml", "{env:?}");
    }
    // An installed Nerd Font: local terminals fall back to it, SSH logins
    // come from another machine's terminal.
    let mut fonts = no_highlighting();
    fonts.shell.program = Some(sb.zsh.clone());
    fonts.shell.import.enabled = false;
    assert!(sb.launcher().assume_nerd_font(true).launch(&Effective::plain(fonts)).managed);
    assert_eq!(toml(&[]), "starship.toml");
    assert_eq!(toml(&[("SSH_CONNECTION", "10.0.0.1 22 10.0.0.2 22")]), "starship-plain.toml");
    // Always keeps them everywhere, never drops them even where they'd draw.
    let mut keep = no_highlighting();
    keep.prompt.icons_elsewhere = IconsElsewhere::Always;
    sb.launch_with(keep, None);
    assert_eq!(toml(&[("TERM_PROGRAM", "vscode")]), "starship.toml");
    let mut never = no_highlighting();
    never.prompt.icons_elsewhere = IconsElsewhere::Never;
    sb.launch_with(never, None);
    assert_eq!(toml(&[("TERM_PROGRAM", "ghostty")]), "starship-plain.toml");
    let out = pty_raw(&sb, &["-l", "-i"], &[], b"\x1b]133;B", &[cfg]);
    assert!(out.contains("cfg=starship.toml"), "goatty's pane still draws them: {out:?}");
}

/// VS Code's shell integration (from an installed VS Code) on top of the
/// hook: both load, history stays in the user's file, ZDOTDIR comes back.
#[test]
fn hook_chains_with_vscode_shell_integration() {
    let Some(zsh) = zsh() else { return };
    let scripts = [
        "/usr/share/code/resources/app/out/vs/workbench/contrib/terminal/common/scripts",
        "/opt/visual-studio-code/resources/app/out/vs/workbench/contrib/terminal/common/scripts",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|d| d.join("shellIntegration-rc.zsh").is_file());
    let Some(scripts) = scripts else {
        eprintln!("VS Code not installed; skipping");
        return;
    };
    let sb = Sandbox::new(zsh);
    sb.hook(&traced("zshenv", ""));
    sb.file(".zlogin", &traced("zlogin", ""));
    // What VS Code does: its scripts as the startup files of a ZDOTDIR of its own.
    let vsc = sb.home.join("vscode-zdotdir");
    std::fs::create_dir_all(&vsc).unwrap();
    for (from, to) in [("rc", ".zshrc"), ("profile", ".zprofile"), ("env", ".zshenv"), ("login", ".zlogin")] {
        std::fs::copy(scripts.join(format!("shellIntegration-{from}.zsh")), vsc.join(to)).unwrap();
    }
    let home = sb.home.to_string_lossy().into_owned();
    let vsc = vsc.to_string_lossy().into_owned();
    let env = [
        ("ZDOTDIR", vsc.as_str()),
        ("USER_ZDOTDIR", home.as_str()),
        ("VSCODE_INJECTION", "1"),
        ("TERM_PROGRAM", "vscode"),
        ("GOATTY_TTY", "/dev/pts/none"),
    ];
    let probe = "print -r -- goatty=${+functions[goatty-reload]} vscode=${+functions[__vsc_precmd]} hist=${HISTFILE:t}:${${HISTFILE:h}:A} zd=${ZDOTDIR-unset} marks=$_goatty_marks";
    for args in [&["-i"][..], &["-l", "-i"][..]] {
        std::fs::remove_file(sb.home.join("trace")).ok();
        let out = pty_raw(&sb, args, &env, b"\x1b]633;B", &[probe]);
        // VS Code sets ZDOTDIR to $HOME (its "unset"), and points it at
        // goatty's directory after startup: the first prompt hands it back.
        let want = format!("goatty=1 vscode=1 hist=.zsh_history:{home} zd={home} marks=0\r\n");
        assert!(out.contains(&want), "{args:?}: want {want:?} in\n{out:?}");
        assert!(!out.contains("7337") && !out.contains("\x1b]133;"), "VS Code marks prompts itself: {out:?}");
        if args.contains(&"-l") {
            assert_eq!(sb.trace(), [format!("zshenv:{home}"), format!("zlogin:{home}")], "the user's .zlogin runs too");
        }
    }
}

/// kitty's shell integration (from an installed kitty): both load, and
/// goatty leaves the prompt marks to kitty.
#[test]
fn hook_chains_with_kitty_shell_integration() {
    let Some(zsh) = zsh() else { return };
    let kitty = Path::new("/usr/lib/kitty/shell-integration/zsh");
    if !kitty.join(".zshenv").is_file() {
        eprintln!("kitty not installed; skipping");
        return;
    }
    let sb = Sandbox::new(zsh);
    sb.hook("");
    let kitty = kitty.to_string_lossy().into_owned();
    let env =
        [("ZDOTDIR", kitty.as_str()), ("KITTY_SHELL_INTEGRATION", "enabled"), ("TERM_PROGRAM", "kitty"), ("GOATTY_TTY", "/dev/pts/none")];
    let o = sb.plain(
        &["-i", "-c", "print -r -- goatty=${+functions[goatty-reload]} kitty=${+functions[_ksi_deferred_init]} marks=$_goatty_marks"],
        &env,
    );
    assert_eq!(stdout(&o).trim(), "goatty=1 kitty=1 marks=0", "stderr: {}", String::from_utf8_lossy(&o.stderr));
    // kitty asked not to mark prompts: goatty does.
    let mut quiet = env;
    quiet[1] = ("KITTY_SHELL_INTEGRATION", "enabled no-prompt-mark");
    let probe = "print -r -- goatty=${+functions[goatty-reload]} kitty=${+functions[_ksi_deferred_init]} marks=$_goatty_marks";
    assert_eq!(stdout(&sb.plain(&["-i", "-c", probe], &quiet)).trim(), "goatty=1 kitty=1 marks=1");
}

#[test]
fn inherited_integration_variables_dont_turn_goattys_marks_off() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.hook("");
    // tmux started from kitty: the variable came along, kitty's integration didn't.
    let env = [("KITTY_SHELL_INTEGRATION", "enabled"), ("TERM_PROGRAM", "tmux")];
    let o = sb.plain(&["-i", "-c", "print -r -- marks=$_goatty_marks"], &env);
    assert_eq!(stdout(&o).trim(), "marks=1", "stderr: {}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn hooked_shells_ask_for_a_refresh_when_a_startup_file_changed() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.hook("");
    let asked = |sb: &Sandbox| sb.trace().iter().filter(|l| l.as_str() == "goattyd shell refresh --wait 2").count();
    sb.plain(&["-i", "-c", "true"], &[]);
    assert_eq!(asked(&sb), 0, "nothing changed since the last refresh");
    // An installer appended to .zshrc after the last refresh.
    sb.refreshed_at(SystemTime::now() - Duration::from_secs(60));
    sb.file(".zshrc", "export PATH=$HOME/.new/bin:$PATH\n");
    let o = sb.plain(&["-i", "-c", MANAGED], &[]);
    assert_eq!(stdout(&o).trim(), "managed=1 zd=unset", "a failing goattyd doesn't break the shell");
    assert_eq!(asked(&sb), 1);
    // Never for scripts, nor in goatty's own sessions (they refresh when they start).
    sb.plain(&["-c", "true"], &[]);
    sb.run(&sb.launch_with(no_highlighting(), None), "true");
    assert_eq!(asked(&sb), 1);
}

/// #478: Ctrl+Z undoes the last edit at the prompt (or resumes a suspended job
/// on an empty line), Ctrl+Shift+Z redoes, and Ctrl+Z while a program runs
/// still sends SIGTSTP to suspend it.
#[test]
fn ctrl_z_undoes_or_resumes_and_ctrl_shift_z_redoes() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    let launch = sb.launch_with(no_highlighting(), None);

    // Both emacs and viins bind ^Z to the undo/fg widget and Ctrl+Shift+Z to redo.
    let out = stdout(&sb.run(
        &launch,
        "for km in emacs viins; do print -r -- \"${km}:z=$(bindkey -M $km '^Z')\"; print -r -- \"${km}:redo=$(bindkey -M $km '^[[122;6u')\"; done",
    ));
    for km in ["emacs", "viins"] {
        assert!(out.contains(&format!("{km}:z=\"^Z\" _goatty_undo_or_fg")), "missing ^Z binding in {km}: {out:?}");
        assert!(out.contains(&format!("{km}:redo=\"^[[122;6u\" redo")), "missing Ctrl+Shift+Z redo binding in {km}: {out:?}");
    }

    let mut sh = PtyShell::start(&sb, &launch);

    // Type, kill a word, undo with Ctrl+Z, redo with Ctrl+Shift+Z (CSI u).
    let start = sh.out.len();
    sh.input.write(b"echo alpha beta\x17\x1a\x1b[7337;1~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;line=echo alpha beta\x07");

    let start = sh.out.len();
    sh.input.write(b"\x1b[122;6u\x1b[7337;1~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;line=echo alpha \x07");

    // On an empty line with no suspended job, Ctrl+Z undoes instead of running fg.
    let start = sh.out.len();
    sh.input.write(b"\x15\x1a\x1b[7337;1~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;line=echo alpha \x07");
    sh.input.write(b"\x15").unwrap();
    sh.wait_for_idle();

    // A running background job must not hijack Ctrl+Z undo on an empty line.
    sh.run("zmodload zsh/zselect && zselect -t 3000 &");
    let start = sh.out.len();
    sh.input.write(b"echo kept\x15\x1a\x1b[7337;1~").unwrap();
    sh.wait_for_from(start, b"\x1b]7337;line=echo kept\x07");
    sh.input.write(b"\x15").unwrap();
    sh.wait_for_idle();
    sh.run("kill %1 2>/dev/null; wait 2>/dev/null");

    // While a foreground program runs, Ctrl+Z still sends SIGTSTP to suspend it,
    // and pressing Ctrl+Z on the empty prompt resumes it with `fg`.
    // The program reads with zsh's `read`, which retries a read interrupted
    // by the stop: macOS's `cat` gives up with EINTR after `fg`.
    let before = sh.prompts();
    let start = sh.out.len();
    sh.input.write(b"( read -r l; print -r -- \"got:$l\" )\r").unwrap();
    // Wait for preexec (OSC 133;C) and cooked mode so it owns the TTY before ^Z.
    sh.wait_for_from(start, b"\x1b]133;C\x07");
    let deadline = Instant::now() + Duration::from_secs(5);
    while sh.raw_mode() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(50));
    sh.input.write(b"\x1a").unwrap();
    sh.wait_for_prompts(before + 1);
    sh.wait_for_idle();
    assert!(sh.text().contains("suspended"), "expected suspended job notice: {:?}", sh.text());

    // Ctrl+Z on the empty prompt runs `fg` and brings it back to the foreground.
    let before_fg = sh.prompts();
    let start = sh.out.len();
    sh.input.write(b"\x1a").unwrap();
    sh.wait_for_from(start, b"\x1b]133;C\x07");
    let deadline = Instant::now() + Duration::from_secs(5);
    while sh.raw_mode() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(50));
    sh.input.write(b"resumed\r").unwrap();
    sh.wait_for_prompts(before_fg + 1);
    sh.wait_for_idle();
    assert!(last_output(&sh).contains("got:resumed"), "the program should have read the line after fg: {:?}", last_output(&sh));
    let _ = sh.input.write(b"exit\r");
}

/// Opt-in command spelling correction (`shell.correct_commands`, #482): off by
/// default; when on, enables `correct` (never `correct_all`), sets `SPROMPT`
/// and defaults `CORRECT_IGNORE` to `_*` without clobbering a user's own value.
#[test]
fn command_correction_is_opt_in_and_prompts_on_typo() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);

    // Default: `correct` and `correct_all` are both off.
    let launch_off = sb.launch_with(HostSettings::default(), None);
    let out = stdout(&sb.run(
        &launch_off,
        "print -r -- \"correct=$([[ -o correct ]] && echo on || echo off) \
         all=$([[ -o correct_all ]] && echo on || echo off) \
         ignore=${CORRECT_IGNORE-unset}\"",
    ));
    assert_eq!(out.trim(), "correct=off all=off ignore=unset");

    // Enabled: `correct` on, `correct_all` still off, friendly SPROMPT, default CORRECT_IGNORE='_*'.
    let mut on = HostSettings::default();
    on.shell.correct_commands = true;
    let launch_on = sb.launch_with(on.clone(), None);
    let out = stdout(&sb.run(
        &launch_on,
        "print -r -- \"correct=$([[ -o correct ]] && echo on || echo off) \
         all=$([[ -o correct_all ]] && echo on || echo off) \
         ignore=${CORRECT_IGNORE-unset}\"\nprint -r -- \"sprompt=$SPROMPT\"",
    ));
    let mut lines = out.lines();
    assert_eq!(lines.next().unwrap_or(""), "correct=on all=off ignore=_*");
    let sprompt = lines.next().unwrap_or("");
    assert!(sprompt.contains("goatty:") && sprompt.contains("did you mean") && sprompt.contains("%r"), "unexpected SPROMPT: {sprompt:?}");

    // User's own CORRECT_IGNORE from ~/.zshenv is kept.
    sb.file(".zshenv", "CORRECT_IGNORE='custom_*'\n");
    let launch_custom = sb.launch_with(on.clone(), None);
    let out = stdout(&sb.run(&launch_custom, "print -r -- \"$CORRECT_IGNORE\""));
    assert_eq!(out.trim(), "custom_*");
    sb.file(".zshenv", "");

    // Interactive PTY check: mistyping a command prompts and runs the fix on `y`.
    let mut pty_settings = no_highlighting();
    pty_settings.shell.correct_commands = true;
    let launch_pty = sb.launch_with(pty_settings, None);
    let mut sh = PtyShell::start(&sb, &launch_pty);
    sh.run("goattyprobe() { print -r -- \"PROBED:$*\"; }");
    let before = sh.prompts();
    let start = sh.out.len();
    sh.input.write(b"goattyprboe ok-arg\r").unwrap();
    sh.wait_for_from(start, b"did you mean");
    let prompt_text = String::from_utf8_lossy(&sh.out[start..]);
    assert!(prompt_text.contains("goattyprobe"), "expected suggestion in prompt: {prompt_text:?}");
    // zsh prints SPROMPT before it reads the answer, and its getquery answers
    // `n` by itself if a key is already waiting, so only answer once it reads.
    sh.wait_until_reading_keys();
    sh.input.write(b"y").unwrap();
    sh.wait_for_prompts(before + 1);
    sh.wait_for_idle();
    assert!(last_output(&sh).contains("PROBED:ok-arg"), "corrected command should run with args: {:?}", last_output(&sh));
    let _ = sh.input.write(b"exit\r");
}

/// `shell.editor` (#479): unset leaves `EDITOR`/`VISUAL` to the environment;
/// set, it wins over the user's `.zshenv`, and the user's additions can
/// still change it.
#[test]
fn editor_setting_exports_editor_and_visual() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    sb.file(".zshenv", "export EDITOR=from-env VISUAL=from-env\n");
    let show = "print -r -- \"$EDITOR|$VISUAL\"";

    let launch = sb.launch_with(no_highlighting(), None);
    assert_eq!(stdout(&sb.run(&launch, show)).trim(), "from-env|from-env", "unset: the environment's editor");

    let mut s = no_highlighting();
    s.shell.editor = Some("code --wait".into());
    let launch = sb.launch_with(s.clone(), None);
    let out = sb.run(&launch, show);
    assert!(String::from_utf8_lossy(&out.stderr).trim().is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out).trim(), "code --wait|code --wait");

    std::fs::create_dir_all(sb.dirs.user_zshrc().parent().unwrap()).unwrap();
    std::fs::write(sb.dirs.user_zshrc(), "export EDITOR=mine\n").unwrap();
    let launch = sb.launch_with(s, None);
    assert_eq!(stdout(&sb.run(&launch, show)).trim(), "mine|code --wait", "the additions come after");
}

/// On WSL, goatty replaces zsh-syntax-highlighting's `_zsh_highlight_main__type`
/// so command-word misses don't fork a subshell and trigger a full `/mnt/*`
/// rehash on every keystroke (#574).
#[test]
fn wsl_syntax_highlighting_type_override_resolves_commands_and_win_cache() {
    let Some(zsh) = zsh() else { return };
    let sb = Sandbox::new(zsh);
    exe(&sb.home.join("userbin/mytool"), "#!/bin/sh\nexit 0\n");

    // Simulate zsh-syntax-highlighting having defined `_zsh_highlight_main__type`
    // (user_zshrc runs right before plugins-last.zsh).
    std::fs::create_dir_all(sb.dirs.user_zshrc().parent().unwrap()).unwrap();
    std::fs::write(
        sb.dirs.user_zshrc(),
        "_zsh_highlight_main__type() { REPLY=sentinel; }\n\
         alias myalias='echo hi'\n\
         myfn() { :; }\n\
         path+=(\"$HOME/userbin\")\n",
    )
    .unwrap();

    let mut launch = sb.launch_with(no_highlighting(), None);
    launch.env.push(("WSL_DISTRO_NAME".into(), "Ubuntu".into()));

    let script = r#"
        _goatty_wsl_win_cmds[code]=1
        _zsh_highlight_main__type echo; r_builtin=$REPLY
        _zsh_highlight_main__type myalias 1; r_alias=$REPLY
        _zsh_highlight_main__type myalias 0; r_noalias=$REPLY
        _zsh_highlight_main__type myfn; r_fn=$REPLY
        _zsh_highlight_main__type if; r_res=$REPLY
        _zsh_highlight_main__type mytool; r_path=$REPLY
        _zsh_highlight_main__type "$HOME/userbin/mytool"; r_explicit=$REPLY
        _zsh_highlight_main__type "$HOME/userbin/nope"; r_explicit_miss=$REPLY
        _zsh_highlight_main__type code; r_win=$REPLY
        _zsh_highlight_main__type definitely_missing_cmd_xyz; r_miss=$REPLY
        print -r -- "$r_builtin|$r_alias|$r_noalias|$r_fn|$r_res|$r_path|$r_explicit|$r_explicit_miss|$r_win|$r_miss"
    "#;
    let out = sb.run(&launch, script);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out).trim(), "builtin|alias|none|function|reserved|command|command|none|command|none");
}
