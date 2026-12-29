//! `goatty -e CMD ARG…` (#697): a window of its own that runs one program,
//! the way other terminals do it, so goatty can be a desktop's default
//! terminal.
//!
//! The program runs in a PTY of the process that shows the window, never in a
//! goattyd: the window joins no workspace, isn't reopened later, and closing
//! it ends the program. A running goatty opens the window when there is one
//! (`links::send_program`), with the caller's directory and environment; the
//! caller waits for the program either way and exits with its status.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use goatty_shell::HostService;
use goatty_term::TermSize;
use gpui::{Bounds, Pixels, WindowBounds};
use serde::{Deserialize, Serialize};

use crate::cli::Cli;
use crate::session::Session;

/// goatty's app id (Wayland) and window class (X11).
pub const APP_ID: &str = "dev.goatty.goatty";

/// How the command line asked for a window to look (`--title`, `--app-id`, …).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowLook {
    /// Replaces the title the programs in the window set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    pub maximized: bool,
    pub fullscreen: bool,
}

impl WindowLook {
    pub fn from_cli(cli: &Cli) -> Self {
        Self {
            title: cli.title.clone(),
            // `--class GENERAL,INSTANCE` as in alacritty: Wayland has only the first.
            app_id: cli.app_id.as_deref().map(|id| id.split(',').next().unwrap_or(id).trim().to_string()).filter(|id| !id.is_empty()),
            maximized: cli.maximized,
            fullscreen: cli.fullscreen,
        }
    }

    pub fn app_id(&self) -> String {
        self.app_id.clone().unwrap_or_else(|| APP_ID.into())
    }

    pub fn bounds(&self, bounds: Bounds<Pixels>) -> WindowBounds {
        match (self.fullscreen, self.maximized) {
            (true, _) => WindowBounds::Fullscreen(bounds),
            (false, true) => WindowBounds::Maximized(bounds),
            (false, false) => WindowBounds::Windowed(bounds),
        }
    }
}

/// A program to run in a window of its own, as its caller sees the world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub argv: Vec<String>,
    /// `None`: the home directory.
    pub cwd: Option<String>,
    /// The caller's environment ([`caller_env`]).
    pub env: Vec<(String, String)>,
    /// Keep the window open after the program ends.
    pub hold: bool,
}

/// A started [`Program`] on its way into a window.
pub struct ProgramWindow {
    pub session: Arc<Session>,
    pub host: Arc<HostService>,
}

impl Program {
    /// The program of `goatty -e`, or `None` without one. `cwd`: where to run it.
    pub fn from_cli(cli: &Cli, cwd: Option<String>) -> Option<Self> {
        if cli.exec.is_empty() {
            return None;
        }
        Some(Self { argv: cli.exec.clone(), cwd, env: caller_env(), hold: cli.hold })
    }

    /// Start it. `done` gets its exit status when it ends (with `hold`, when
    /// its window closes; 0 if that was first). Blocks: not on the UI thread.
    pub fn start(self, done: SyncSender<i32>) -> Result<ProgramWindow> {
        let daemon = goatty_client::sibling(&format!("goattyd{}", std::env::consts::EXE_SUFFIX));
        let host = Arc::new(HostService::from_env(daemon));
        // A guess, like every first pane's: the window sets the real size.
        let session = Session::program(TermSize::new(100, 30), &host, self, done)?;
        Ok(ProgramWindow { session, host })
    }
}

/// `argv` as a command line for a shell, when it's one argument with several
/// words (`-e 'htop -d 5'`): some launchers pass it like that, and xterm and
/// others run it.
pub fn as_command_line(argv: &[String]) -> Option<Vec<String>> {
    let [line] = argv else { return None };
    if !line.trim().contains(char::is_whitespace) {
        return None;
    }
    if cfg!(windows) {
        // No `sh`, and cmd.exe has quoting rules of its own.
        return goatty_client::split_words(line).ok().filter(|w| w.len() > 1);
    }
    Some(vec!["sh".into(), "-c".into(), line.clone()])
}

/// Windows' variable names ignore case (`Path`).
fn same_name(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// The value of `name` in `env`.
pub fn var<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| same_name(k, name)).map(|(_, v)| v.as_str())
}

/// This process's environment, for a program another goatty process may run.
/// Without what describes the terminal goatty was started from (the
/// program's is a new one) and what's meant for goatty itself.
fn caller_env() -> Vec<(String, String)> {
    let vars = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
    pass_on(vars, &goatty_proto::process::suppressed_env_names())
}

fn pass_on(vars: impl Iterator<Item = (String, String)>, suppressed: &[&str]) -> Vec<(String, String)> {
    let terminal = goatty_term::pty::TERMINAL_ENV.map(|(k, _)| k);
    let own = [
        goatty_term::pty::TTY_ENV,
        goatty_config::SESSION_ID_VAR,
        goatty_config::AGENT_REPORT_VAR,
        // One use each, and for goatty's window.
        "XDG_ACTIVATION_TOKEN",
        "DESKTOP_STARTUP_ID",
    ];
    vars.filter(|(k, _)| {
        // Windows keeps each drive's directory in variables like `=C:`.
        !k.is_empty() && !k.starts_with('=') && !terminal.iter().chain(&own).chain(suppressed).any(|n| same_name(k, n))
    })
    .collect()
}

/// The environment of a program: the `caller`'s, plus what goatty sets up for
/// programs (`managed`: PATH with goatty's tools, the variables of the user's
/// shell and plugins) where the caller has nothing. The second list: what of
/// this process's own variables (`own`) the program must not inherit.
pub fn merge_env(
    caller: Vec<(String, String)>,
    managed: Vec<(String, String)>,
    own: impl Iterator<Item = String>,
) -> (Vec<(String, String)>, Vec<String>) {
    let mut env = caller;
    for (k, v) in managed {
        match env.iter_mut().find(|(e, _)| same_name(e, &k)) {
            // Made from the caller's PATH.
            Some(slot) if same_name(&k, "PATH") => slot.1 = v,
            Some(_) => {}
            None => env.push((k, v)),
        }
    }
    // Set for every pane, whatever this process has.
    let set = goatty_term::pty::TERMINAL_ENV.map(|(k, _)| k);
    let remove = own
        .filter(|k| !k.starts_with('=') && k != goatty_term::pty::TTY_ENV && !set.iter().any(|n| same_name(n, k)) && var(&env, k).is_none())
        .collect();
    (env, remove)
}

/// `--working-directory DIR` as an absolute path of this computer that exists.
pub fn working_directory(dir: &Path) -> Result<String> {
    let home = goatty_shell::Dirs::home_dir();
    let dir = match (dir.strip_prefix("~"), home) {
        // `--working-directory=~/src` reaches goatty unexpanded.
        (Ok(rest), Some(home)) if rest.as_os_str().is_empty() => home,
        (Ok(rest), Some(home)) => home.join(rest),
        _ => std::path::absolute(dir).with_context(|| format!("--working-directory {}", dir.display()))?,
    };
    if !dir.is_dir() {
        bail!("--working-directory: there is no folder {}", dir.display());
    }
    Ok(dir.to_string_lossy().into_owned())
}

/// The exit status of the program this process was started for.
static OWN: Mutex<Option<Receiver<i32>>> = Mutex::new(None);

/// Start `program` for a window of this process, which exits with its status
/// ([`own_exit_status`]).
pub fn start_own(program: Program) -> Result<ProgramWindow> {
    let (tx, rx) = sync_channel(1);
    let window = program.start(tx)?;
    *OWN.lock().unwrap_or_else(|p| p.into_inner()) = Some(rx);
    Ok(window)
}

/// The status [`start_own`]'s program ended with; 0 when its window closed first.
pub fn own_exit_status() -> i32 {
    OWN.lock().unwrap_or_else(|p| p.into_inner()).take().and_then(|rx| rx.try_recv().ok()).unwrap_or(0)
}

/// End this process.
///
/// Without the exit handlers on Unix: a program can be done before goatty's
/// GPU threads finished warming up, and NVIDIA's driver crashes when its exit
/// handler runs while they use it. Windows stops the threads first.
pub fn exit(status: i32) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    #[cfg(unix)]
    // SAFETY: `_exit` only ends the process; nothing after it relies on the
    // state its other threads leave behind.
    unsafe {
        libc::_exit(status)
    }
    #[cfg(not(unix))]
    std::process::exit(status)
}

/// `path` for `PWD`, which shells take over when it names the directory they're in.
pub fn pwd(cwd: Option<&PathBuf>) -> Option<(String, String)> {
    let cwd = cwd.filter(|_| cfg!(unix))?;
    Some(("PWD".into(), cwd.to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(vars: &[(&str, &str)]) -> Vec<(String, String)> {
        vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn the_callers_environment_leaves_its_terminal_behind() {
        let vars = env(&[("TERM", "xterm-kitty"), ("GOATTY_SESSION_ID", "4"), ("=C:", "C:\\"), ("EGL", "x"), ("EDITOR", "hx")]);
        assert_eq!(pass_on(vars.into_iter(), &["EGL"]), env(&[("EDITOR", "hx")]));
    }

    #[test]
    fn the_callers_variables_win_except_path() {
        let caller = env(&[("PATH", "/venv/bin"), ("EDITOR", "hx")]);
        let managed = env(&[("PATH", "/venv/bin:/goatty/bin"), ("EDITOR", "vi"), ("BAT_THEME", "x")]);
        let own = ["PATH", "EDITOR", "TERM", "GOATTY_SESSION_ID", "GUI_ONLY"].map(String::from);
        let (merged, remove) = merge_env(caller, managed, own.into_iter());
        assert_eq!(merged, env(&[("PATH", "/venv/bin:/goatty/bin"), ("EDITOR", "hx"), ("BAT_THEME", "x")]));
        assert_eq!(remove, ["GOATTY_SESSION_ID", "GUI_ONLY"]);
    }

    #[test]
    fn one_argument_with_words_is_a_command_line() {
        let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(as_command_line(&argv(&["htop"])), None);
        assert_eq!(as_command_line(&argv(&["my prog", "x"])), None);
        let want = if cfg!(windows) { argv(&["htop", "-d", "5"]) } else { argv(&["sh", "-c", "htop -d 5"]) };
        assert_eq!(as_command_line(&argv(&["htop -d 5"])), Some(want));
    }

    #[test]
    fn working_directories() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(working_directory(tmp.path()).unwrap(), tmp.path().to_string_lossy());
        assert!(working_directory(&tmp.path().join("gone")).unwrap_err().to_string().contains("there is no folder"));
        let here = std::env::current_dir().unwrap();
        assert_eq!(working_directory(Path::new("src")).unwrap(), here.join("src").to_string_lossy());
        if let Some(home) = goatty_shell::Dirs::home_dir().filter(|h| h.is_dir()) {
            assert_eq!(working_directory(Path::new("~")).unwrap(), home.to_string_lossy());
        }
    }

    /// The whole program side, without a window: its directory, its
    /// environment, its output and its status.
    #[cfg(unix)]
    #[test]
    fn runs_as_its_caller_would() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let start = |script: &str, hold: bool| {
            let program = Program {
                argv: vec!["sh".into(), "-c".into(), script.into(), "sh".into(), "a b".into()],
                cwd: Some(dir.to_string_lossy().into_owned()),
                env: env(&[("PATH", &std::env::var("PATH").unwrap()), ("FROM_CALLER", "yes")]),
                hold,
            };
            let (tx, rx) = sync_channel(1);
            let host = HostService::new(goatty_shell::Launcher::new(None, None), None);
            (Session::program(TermSize::new(80, 24), &host, program, tx).unwrap(), rx)
        };
        let wait = std::time::Duration::from_secs(10);
        let (_s, rx) = start(r#"printf '%s|' "$PWD" "$FROM_CALLER" "$TERM" "$HOME" "$1" > out; exit 7"#, false);
        assert_eq!(rx.recv_timeout(wait), Ok(7));
        let out = std::fs::read_to_string(dir.join("out")).unwrap();
        assert_eq!(out, format!("{}|yes|xterm-256color||a b|", dir.display()));

        // Held: the caller waits for the window.
        let (s, rx) = start("exit 3", true);
        let end = std::time::Instant::now() + wait;
        while !s.exited.load(std::sync::atomic::Ordering::Acquire) {
            assert!(std::time::Instant::now() < end, "still running");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(rx.try_recv().is_err());
        s.kill();
        assert_eq!(rx.recv_timeout(wait), Ok(3));

        // Closed before the program ended.
        let (s, rx) = start("sleep 30", false);
        s.kill();
        assert_eq!(rx.recv_timeout(wait), Ok(0));
    }
}
