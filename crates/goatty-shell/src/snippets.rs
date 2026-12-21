//! Snippets and expansions on this host (#89): the user's own from
//! `host.json` and the enabled plugins', listed for the picker
//! ([`list`]), and suggestion sources run for it ([`suggest`]; plugins'
//! palette commands' too, [`suggest_command`]). The expansions' table and
//! rendering are [`crate::expansions`].
//!
//! The format is `goatty_plugin::snippets`. What this module adds is the
//! host's side of the trust rule: a client only ever names a snippet and
//! an input; the program that runs is looked up here, in a plugin's
//! lock-verified manifest or in the user's own `host.json`, and runs
//! without a shell (a plugin's), in the pane's directory, on goatty's
//! managed PATH, with a time limit and an output cap.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Stdio;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use goatty_config::HostSettings;
use goatty_plugin::api::{HostExpansion, HostSnippet, Origin, SnippetList, Suggestions};
use goatty_plugin::commands::InputKind;
use goatty_plugin::snippets::{self, Command, Owner, Snippet, SnippetInput};

use crate::dirs::Dirs;
use crate::plugins::{self, Active};

/// The owner of the user's own snippets in [`Origin`] and `Suggest`.
pub const MINE: &str = "";

fn yours() -> Origin {
    Origin { owner: MINE.into(), name: "Yours".into() }
}

fn origin_of(a: &Active) -> Origin {
    Origin { owner: a.manifest.id.clone(), name: a.manifest.name.clone() }
}

/// Every user snippet from `host.json`: `(id, parsed or error, enabled)`.
pub fn user_snippets_all(settings: &HostSettings) -> Vec<(String, Result<Snippet, String>, bool)> {
    settings
        .snippets
        .iter()
        .map(|(id, v)| {
            let (parsed, enabled) = Snippet::from_user_with_enabled(id, v);
            let checked = parsed.and_then(|s| {
                let problems = snippets::check_snippet(&s, &format!("snippets.{id}"), Owner::User);
                if let Some(p) = problems.first() { Err(p.to_string()) } else { Ok(s) }
            });
            (id.clone(), checked, enabled)
        })
        .collect()
}

/// The user's enabled snippets from `host.json`, checked; the broken ones are
/// left out and reported, and disabled ones are skipped (still shown in
/// Settings → Snippets and `goattyd snippet list`).
pub fn user_snippets(settings: &HostSettings) -> (Vec<Snippet>, Vec<String>) {
    let mut out = Vec::new();
    let mut issues = Vec::new();
    for (id, res, enabled) in user_snippets_all(settings) {
        match res {
            Err(e) => issues.push(format!("{e}; left out")),
            Ok(s) if enabled => out.push(s),
            Ok(_) => {
                let _ = id;
            }
        }
    }
    (out, issues)
}

/// Shell builtins and keywords a snippet line may use: never "missing".
const BUILTINS: &[&str] = &[
    "cd",
    "echo",
    "printf",
    "print",
    "export",
    "source",
    "alias",
    "unalias",
    "eval",
    "exec",
    "exit",
    "history",
    "jobs",
    "fg",
    "bg",
    "kill",
    "pwd",
    "read",
    "set",
    "unset",
    "test",
    "type",
    "wait",
    "which",
    "where",
    "whence",
    "pushd",
    "popd",
    "dirs",
    "time",
    "ulimit",
    "umask",
    "true",
    "false",
    "for",
    "while",
    "if",
    "then",
    "do",
    "done",
    "fi",
    "case",
    "esac",
    "noglob",
    "sudo",
    "builtin",
    "command",
    "local",
    "typeset",
    "fc",
    "r",
    "z",
    // Common PowerShell cmdlets & built-in aliases.
    "ls",
    "dir",
    "cat",
    "ps",
    "cls",
    "clear",
    "select",
    "sort",
    "where-object",
    "foreach-object",
    "get-childitem",
    "get-content",
    "get-process",
    "stop-process",
    "set-location",
    "select-string",
    "write-output",
];

/// Whether the shell runs `word` itself, so it's never "missing": one of
/// [`BUILTINS`], or on Windows (PowerShell, which ignores case) also
/// PowerShell's own aliases and any cmdlet (`Get-ChildItem`, #655).
fn runs_in_shell(word: &str) -> bool {
    if cfg!(windows) {
        BUILTINS.iter().any(|b| b.eq_ignore_ascii_case(word))
            || goatty_plugin::powershell::builtin_alias(word).is_some()
            || goatty_plugin::powershell::is_cmdlet_name(word)
    } else {
        BUILTINS.contains(&word)
    }
}

/// The PATH a new managed shell gets, closely enough to tell which programs
/// it finds: the folders the import adds, goattyd's own PATH, `shell.path`
/// and goatty's tools.
pub fn managed_path(dirs: &Dirs, settings: &HostSettings) -> String {
    let env_path = std::env::var("PATH").ok();
    managed_path_with(dirs, settings, env_path.as_deref())
}

pub(crate) fn managed_path_with(dirs: &Dirs, settings: &HostSettings, env_path: Option<&str>) -> String {
    let mut folders: Vec<String> = Vec::new();
    if settings.shell.import.enabled && !settings.shell.import.skip_vars.iter().any(|v| v == "PATH") {
        let record = crate::import::Record::load(dirs);
        if let Some(h) = &record.harvest {
            folders.extend(h.added_path().into_iter().map(str::to_string));
        }
    }
    folders.extend(
        std::env::split_paths(env_path.unwrap_or_default()).filter(|d| !d.as_os_str().is_empty()).map(|d| d.to_string_lossy().into_owned()),
    );
    let home = Dirs::home_dir();
    folders.extend(settings.shell.path.iter().map(|p| crate::path_report::expand(p, home.as_deref())));
    folders.push(dirs.bin_dir().to_string_lossy().into_owned());
    // Plugins' scripts (#564), from the active generation.
    folders.push(dirs.shell_dir().join(crate::zsh::SCRIPTS_DIR).to_string_lossy().into_owned());
    let mut seen = BTreeSet::new();
    folders.retain(|f| seen.insert(f.clone()));
    std::env::join_paths(&folders)
        .map(|os| os.to_string_lossy().into_owned())
        .unwrap_or_else(|_| folders.join(if cfg!(windows) { ";" } else { ":" }))
}

fn is_executable(p: &Path) -> bool {
    if !p.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c_path) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c_path` is a NUL-terminated path passed to POSIX `faccessat` for reading.
        unsafe { libc::faccessat(libc::AT_FDCWD, c_path.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
    }
    #[cfg(not(unix))]
    true
}

/// `program` in `path` (or itself when it's a path), requiring execute permission.
pub(crate) fn find_in(path: &str, program: &str) -> Option<PathBuf> {
    find_in_with_cwd(path, program, None)
}

/// Like [`find_in`], resolving relative paths containing a path separator against `cwd`.
pub(crate) fn find_in_with_cwd(path: &str, program: &str, cwd: Option<&str>) -> Option<PathBuf> {
    let has_sep = program.contains('/') || (cfg!(windows) && program.contains('\\'));
    if has_sep {
        let p = Path::new(program);
        let resolved = if p.is_absolute() {
            p.to_path_buf()
        } else if let Some(dir) = cwd.filter(|d| !d.is_empty()) {
            Path::new(dir).join(p)
        } else {
            p.to_path_buf()
        };
        return is_executable(&resolved).then_some(resolved);
    }
    // PowerShell, goatty's shell on Windows, also runs a `.ps1` on PATH by
    // its bare name, before a `PATHEXT` program of the same name in that
    // folder; plugins' Windows scripts are mostly `.ps1` files (#655).
    #[cfg(windows)]
    let exts: Vec<String> = if Path::new(program).extension().is_some() {
        Vec::new()
    } else {
        let mut exts = vec![".ps1".to_string()];
        for e in std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into()).split(';').filter(|e| !e.is_empty()) {
            if !exts.iter().any(|x| x.eq_ignore_ascii_case(e)) {
                exts.push(e.to_string());
            }
        }
        exts
    };
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let direct = dir.join(program);
        if is_executable(&direct) {
            return Some(direct);
        }
        #[cfg(windows)]
        for ext in &exts {
            let candidate = dir.join(format!("{program}{ext}"));
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Whether `p` is a PowerShell script: Windows can't start one itself, so
/// goatty runs it with PowerShell ([`crate::launch::powershell_script`]).
pub(crate) fn is_ps1(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ps1"))
}

/// Every snippet and expansion on this host, with the programs each
/// snippet needs that aren't here.
pub fn list(dirs: &Dirs, settings: &HostSettings) -> SnippetList {
    // Problems of the plugins themselves show on the Plugins page.
    let (active, _) = plugins::active(dirs, settings);
    let mut issues = Vec::new();
    let path = managed_path(dirs, settings);
    let mut found: std::collections::BTreeMap<String, bool> = std::collections::BTreeMap::new();
    let mut missing_of = |s: &Snippet| -> Vec<String> {
        s.programs()
            .into_iter()
            .filter(|p| !runs_in_shell(p))
            .filter(|p| !*found.entry(p.clone()).or_insert_with(|| find_in(&path, p).is_some()))
            .collect()
    };
    let mut list = SnippetList { expansions_on: settings.shell.expansions, ..SnippetList::default() };
    let (mine, problems) = user_snippets(settings);
    issues.extend(problems);
    for s in mine {
        list.snippets.push(HostSnippet { origin: yours(), missing: missing_of(&s), snippet: s });
    }
    for a in &active {
        for s in &a.manifest.snippets {
            list.snippets.push(HostSnippet { origin: origin_of(a), missing: missing_of(s), snippet: s.clone() });
        }
    }
    for (id, e, enabled) in crate::expansions::user_expansions(settings) {
        match e {
            Ok(e) => list.expansions.push(HostExpansion::new(yours(), id, e, enabled)),
            Err(err) => issues.push(format!("expansions.{id}: {err}; left out")),
        }
    }
    for a in &active {
        for e in &a.manifest.expansions {
            let enabled = !crate::expansions::plugin_disabled(settings, &a.manifest.id, &e.key());
            list.expansions.push(HostExpansion::new(origin_of(a), String::new(), e.clone(), enabled));
        }
    }
    list.issues = issues;
    list
}

/// Find a snippet and its input on this host: the user's own (`owner` ""),
/// or an enabled plugin's.
fn find(dirs: &Dirs, settings: &HostSettings, owner: &str, snippet: &str, input: &str) -> Result<(Snippet, SnippetInput, bool)> {
    let (s, user) = if owner == MINE {
        let (mine, _) = user_snippets(settings);
        (mine.into_iter().find(|s| s.id == snippet).with_context(|| format!("you have no snippet {snippet:?} on this host"))?, true)
    } else {
        let (active, _) = plugins::active(dirs, settings);
        let a = active.iter().find(|a| a.manifest.id == owner).with_context(|| format!("plugin {owner:?} isn't on (or installed) here"))?;
        let s = a.manifest.snippets.iter().find(|s| s.id == snippet).with_context(|| format!("{owner} has no snippet {snippet:?}"))?;
        (s.clone(), false)
    };
    let i = s.input(input).cloned().with_context(|| format!("{} has no input {input:?}", s.title))?;
    Ok((s, i, user))
}

/// Run `input`'s source (looked up on this host) with the earlier
/// `values`, in `cwd` (the pane's directory; the home directory when it's
/// missing or gone).
pub fn suggest(
    dirs: &Dirs,
    settings: &HostSettings,
    owner: &str,
    snippet: &str,
    input: &str,
    values: &snippets::Answers,
    cwd: Option<&str>,
) -> Result<Suggestions> {
    let (s, i, user) = find(dirs, settings, owner, snippet, input)?;
    let src = i.source.clone().ok_or_else(|| anyhow!("{} has no suggestions", i.label))?;
    let values = expand_paths(values, |id| s.input(id).map(|i| i.kind));
    let cmd = match snippets::source_command(&s, &i, &values) {
        Ok(c) => c,
        Err(why) => return Ok(Suggestions { items: Vec::new(), note: Some(why), truncated: false, pending: false }),
    };
    // The manifest was checked when it was installed; check again what runs.
    if !user && matches!(cmd, Command::Shell(_)) {
        bail!("plugins can't run a shell");
    }
    run_source(dirs, settings, &src, &cmd, cwd)
}

/// Run the source of input `input` of plugin `plugin`'s palette command
/// `command` (`[command.input.source]`, looked up in the enabled plugin's
/// manifest here) with the earlier `values`, in `cwd`.
pub fn suggest_command(
    dirs: &Dirs,
    settings: &HostSettings,
    plugin: &str,
    command: &str,
    input: &str,
    values: &snippets::Answers,
    cwd: Option<&str>,
) -> Result<Suggestions> {
    let (active, _) = plugins::active(dirs, settings);
    let a = active.iter().find(|a| a.manifest.id == plugin).with_context(|| format!("plugin {plugin:?} isn't on (or installed) here"))?;
    let c = a.manifest.commands.iter().find(|c| c.id == command).with_context(|| format!("{plugin} has no command {command:?}"))?;
    let i = c.inputs.iter().find(|i| i.id == input).with_context(|| format!("{} has no input {input:?}", c.title))?;
    let src = i.source.clone().ok_or_else(|| anyhow!("{} has no suggestions", i.label))?;
    let values = expand_paths(values, |id| c.inputs.iter().find(|i| i.id == id).map(|i| i.kind));
    let argv = match goatty_plugin::commands::source_argv(c, i, &values) {
        Ok(argv) => argv,
        Err(why) => return Ok(Suggestions { items: Vec::new(), note: Some(why), truncated: false, pending: false }),
    };
    run_source(dirs, settings, &src, &Command::Argv(argv), cwd)
}

/// The answers with a leading `~` of path and folder values (`kind_of`
/// an input's type) made the home directory: a source runs without a
/// shell, which would have expanded it. The stored answers keep their `~`.
fn expand_paths(values: &snippets::Answers, kind_of: impl Fn(&str) -> Option<InputKind>) -> snippets::Answers {
    let home = Dirs::home_dir();
    values
        .iter()
        .map(|(id, v)| {
            let path = matches!(kind_of(id), Some(InputKind::Path | InputKind::Folder));
            let v = if path {
                v.split('\n').map(|p| crate::path_report::expand(p, home.as_deref())).collect::<Vec<_>>().join("\n")
            } else {
                v.clone()
            };
            (id.clone(), v)
        })
        .collect()
}

/// Run a source's `cmd` in `cwd` (the pane's directory; the home directory
/// when it's missing, gone, or the source says so) and read its output.
fn run_source(dirs: &Dirs, settings: &HostSettings, src: &snippets::Source, cmd: &Command, cwd: Option<&str>) -> Result<Suggestions> {
    let home = Dirs::home_dir().unwrap_or_else(|| PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" }));
    let dir = match (src.cwd, cwd) {
        (snippets::SourceCwd::Pane, Some(c)) if Path::new(c).is_dir() => PathBuf::from(c),
        _ => home,
    };
    let path = managed_path(dirs, settings);
    let fail =
        |what: String| Suggestions { items: Vec::new(), note: Some(src.on_fail.clone().unwrap_or(what)), truncated: false, pending: false };
    let out = match run(cmd, &dir, &path, src.timeout(), settings.shell.program.as_deref()) {
        Ok(o) => o,
        Err(e) => return Ok(fail(format!("{e:#}"))),
    };
    if out.exit_code == Some(snippets::PENDING_EXIT_CODE) {
        // Not ready yet, but it may already list what it has (a stale cache
        // while it refreshes, #657): the picker shows those and asks again.
        let note = out.stderr.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string);
        let (items, truncated) = snippets::parse_output(&out.stdout, src);
        return Ok(Suggestions { items, note, truncated: truncated || out.capped, pending: true });
    }
    if out.exit_code != Some(0) {
        let first = out.stderr.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it failed").to_string();
        return Ok(fail(first));
    }
    let (items, truncated) = snippets::parse_output(&out.stdout, src);
    if items.is_empty() {
        return Ok(Suggestions { items, note: src.on_fail.clone().or(Some("Nothing to suggest".into())), truncated, pending: false });
    }
    Ok(Suggestions {
        items,
        note: (out.capped || truncated).then(|| "Showing the first ones".into()),
        truncated: truncated || out.capped,
        pending: false,
    })
}

#[derive(Debug)]
struct Output {
    stdout: String,
    stderr: String,
    exit_code: Option<i32>,
    /// Stopped reading at [`snippets::MAX_OUTPUT`].
    capped: bool,
}

/// How long to wait for a pending source's stdout and stderr pipes to hit
/// EOF in case a surviving background child inherited them (#652). Its
/// stdout may carry items (#657).
const PENDING_PIPE_DRAIN: Duration = Duration::from_millis(50);

#[derive(Default)]
struct PipeState {
    buf: Vec<u8>,
    eof: bool,
}

/// Reads up to `limit` bytes from a subprocess pipe on a background thread so
/// a pending exit can snapshot what was written without blocking forever on a
/// surviving descendant that inherited the pipe (#652).
struct PipeReader {
    state: Arc<(Mutex<PipeState>, Condvar)>,
    handle: std::thread::JoinHandle<()>,
}

impl PipeReader {
    fn spawn(mut r: impl Read + Send + 'static, limit: usize) -> Self {
        let state = Arc::new((Mutex::new(PipeState::default()), Condvar::new()));
        let shared = Arc::clone(&state);
        let handle = std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            loop {
                let remaining = {
                    let guard = shared.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    limit.saturating_sub(guard.buf.len())
                };
                if remaining == 0 {
                    break;
                }
                let want = remaining.min(chunk.len());
                match r.read(&mut chunk[..want]) {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut guard = shared.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        guard.buf.extend_from_slice(&chunk[..n]);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let mut guard = shared.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.eof = true;
            shared.1.notify_all();
        });
        Self { state, handle }
    }

    /// Wait for EOF and return everything read.
    fn finish(self) -> Vec<u8> {
        let _ = self.handle.join();
        let mut guard = self.state.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut guard.buf)
    }

    /// Wait up to `wait` for EOF, then return whatever was read so far.
    fn finish_within(self, wait: Duration) -> Vec<u8> {
        let (lock, cvar) = &*self.state;
        let deadline = Instant::now() + wait;
        let mut guard = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while !guard.eof {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (g, res) = cvar.wait_timeout(guard, left).unwrap_or_else(std::sync::PoisonError::into_inner);
            guard = g;
            if res.timed_out() {
                break;
            }
        }
        let eof = guard.eof;
        let data = std::mem::take(&mut guard.buf);
        drop(guard);
        if eof {
            let _ = self.handle.join();
        }
        data
    }
}

#[cfg(windows)]
mod win_proc {
    use std::collections::BTreeMap;
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use std::time::Duration;

    use anyhow::{Context, Result, bail};
    use goatty_plugin::snippets;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GENERIC_READ, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, TRUE, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
        UpdateProcThreadAttribute, WaitForSingleObject,
    };

    use super::{Output, PENDING_PIPE_DRAIN, PipeReader};

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: `self.0` is a valid Win32 handle owned exclusively by `self`.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    struct JobObject(HANDLE);
    impl JobObject {
        fn new() -> io::Result<Self> {
            // SAFETY: null attributes and unnamed job object are valid.
            let h = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Self(h);
            // SAFETY: plain C struct; zeroed initialization is valid.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `job.0` is valid and `info` has exact size.
            if unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        fn raw(&self) -> HANDLE {
            self.0
        }

        fn terminate(&self) {
            // SAFETY: `self.0` is a valid job handle owned by `self`.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }

        /// Clear the job's limits (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) so
        /// closing the handle leaves surviving background processes running (#652).
        fn detach(&self) {
            // SAFETY: plain C struct; zeroed initialization sets `LimitFlags = 0`.
            let info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: `self.0` is a valid job handle and `info` has exact size.
            unsafe {
                SetInformationJobObject(
                    self.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
        }
    }

    impl Drop for JobObject {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a valid handle owned exclusively by `self`.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    fn to_wide_nul(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn quote_windows_arg(arg: &str) -> String {
        if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '"')) {
            return arg.to_string();
        }
        let mut out = String::with_capacity(arg.len() + 2);
        out.push('"');
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            match ch {
                '\\' => backslashes += 1,
                '"' => {
                    for _ in 0..(backslashes * 2 + 1) {
                        out.push('\\');
                    }
                    backslashes = 0;
                    out.push('"');
                }
                c => {
                    for _ in 0..backslashes {
                        out.push('\\');
                    }
                    backslashes = 0;
                    out.push(c);
                }
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
        out
    }

    fn build_cmdline(program: &Path, args: &[String]) -> Vec<u16> {
        let mut line = quote_windows_arg(&program.to_string_lossy());
        for arg in args {
            line.push(' ');
            line.push_str(&quote_windows_arg(arg));
        }
        to_wide_nul(OsStr::new(&line))
    }

    fn build_env_block(path_env: &str) -> Vec<u16> {
        let mut map: BTreeMap<String, (String, String)> = BTreeMap::new();
        for (k, v) in std::env::vars_os() {
            let ks = k.to_string_lossy().into_owned();
            let vs = v.to_string_lossy().into_owned();
            map.insert(ks.to_ascii_lowercase(), (ks, vs));
        }
        map.remove("goatty_socket");
        for (k, v) in [("PATH", path_env), ("GIT_TERMINAL_PROMPT", "0"), ("GIT_PAGER", "cat"), ("PAGER", "cat")] {
            map.insert(k.to_ascii_lowercase(), (k.to_string(), v.to_string()));
        }
        let mut block = Vec::new();
        for (_, (k, v)) in map {
            block.extend(OsStr::new(&k).encode_wide());
            block.push(b'=' as u16);
            block.extend(OsStr::new(&v).encode_wide());
            block.push(0);
        }
        block.push(0);
        block
    }

    fn create_output_pipe() -> io::Result<(std::fs::File, OwnedHandle)> {
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: TRUE,
        };
        let mut read_h: HANDLE = std::ptr::null_mut();
        let mut write_h: HANDLE = std::ptr::null_mut();
        // SAFETY: `read_h`, `write_h`, and `sa` are valid pointers.
        if unsafe { CreatePipe(&raw mut read_h, &raw mut write_h, &raw mut sa, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let read = OwnedHandle(read_h);
        let write = OwnedHandle(write_h);
        // Prevent the child from inheriting the parent's read end of the pipe.
        // SAFETY: `read.0` is a valid pipe handle.
        if unsafe { SetHandleInformation(read.0, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let raw_read = read.0;
        std::mem::forget(read);
        // SAFETY: `raw_read` is a valid, exclusively owned pipe read handle.
        let file = unsafe { std::fs::File::from_raw_handle(raw_read) };
        Ok((file, write))
    }

    fn open_nul_stdin() -> io::Result<OwnedHandle> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: TRUE,
        };
        let nul = to_wide_nul(OsStr::new("NUL"));
        // SAFETY: `nul` is NUL-terminated UTF-16 and `sa` stays alive across the call.
        let h = unsafe {
            CreateFileW(
                nul.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &raw const sa,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedHandle(h))
    }

    struct ProcThreadAttrList {
        _buf: Vec<usize>,
        _handles: Box<[HANDLE]>,
        _job: Box<[HANDLE; 1]>,
        ptr: LPPROC_THREAD_ATTRIBUTE_LIST,
    }

    impl ProcThreadAttrList {
        fn with_handles_and_job(handles: Vec<HANDLE>, job: HANDLE) -> io::Result<Self> {
            let mut bytes = 0usize;
            // SAFETY: probing the required buffer size with a null attribute list is documented.
            unsafe {
                InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &raw mut bytes);
            }
            if bytes == 0 {
                return Err(io::Error::last_os_error());
            }
            let words = bytes.div_ceil(std::mem::size_of::<usize>()).max(1);
            let mut buf = vec![0usize; words];
            let ptr: LPPROC_THREAD_ATTRIBUTE_LIST = buf.as_mut_ptr().cast();
            // SAFETY: `buf` is pointer-aligned and holds at least `bytes` writable bytes.
            if unsafe { InitializeProcThreadAttributeList(ptr, 2, 0, &raw mut bytes) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let handles = handles.into_boxed_slice();
            let handles_ptr = handles.as_ptr().cast();
            let handles_bytes = std::mem::size_of_val(handles.as_ref());
            let job = Box::new([job]);
            let job_ptr = job.as_ptr().cast();
            let job_bytes = std::mem::size_of::<[HANDLE; 1]>();
            // Moving `handles` and `job` into `Self` preserves their heap addresses
            // until after `Drop::drop` deletes the attribute list.
            let list = Self { _buf: buf, _handles: handles, _job: job, ptr };
            // SAFETY: `list.ptr` is initialized and `list._handles` stays alive at the same
            // heap address until after `DeleteProcThreadAttributeList` runs in `Drop`.
            if unsafe {
                UpdateProcThreadAttribute(
                    list.ptr,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles_ptr,
                    handles_bytes,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `list.ptr` is initialized and `list._job` stays alive at the same
            // heap address until after `DeleteProcThreadAttributeList` runs in `Drop`.
            if unsafe {
                UpdateProcThreadAttribute(
                    list.ptr,
                    0,
                    PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                    job_ptr,
                    job_bytes,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(list)
        }

        fn as_mut_ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            self.ptr
        }
    }

    impl Drop for ProcThreadAttrList {
        fn drop(&mut self) {
            // SAFETY: `self.ptr` was initialized by `InitializeProcThreadAttributeList`;
            // `_buf`, `_handles`, and `_job` are dropped only after `Drop::drop` returns.
            unsafe {
                DeleteProcThreadAttributeList(self.ptr);
            }
        }
    }

    /// Spawn `program` directly into a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
    /// Job Object via `PROC_THREAD_ATTRIBUTE_JOB_LIST` (so no descendant can
    /// escape job membership without needing `CREATE_SUSPENDED`/`ResumeThread`).
    /// On timeout or ordinary exit, terminate the entire job tree before
    /// joining the stdout/stderr reader threads. On [`snippets::PENDING_EXIT_CODE`]
    /// (#652), clear the job's limits so background work survives closing it.
    pub(super) fn run_in_job(program: &Path, args: &[String], dir: &Path, path_env: &str, timeout: Duration) -> Result<Output> {
        let job = JobObject::new().context("create Windows job object")?;
        let (stdout, stdout_write) = create_output_pipe().context("create stdout pipe")?;
        let (stderr, stderr_write) = create_output_pipe().context("create stderr pipe")?;
        let stdin_nul = open_nul_stdin().context("open NUL for stdin")?;

        // Restrict inheritance strictly to this child's three standard handles so
        // concurrent snippet spawns never inherit another run's pipe write ends,
        // and assign the child to `job` atomically at creation time.
        let attrs = ProcThreadAttrList::with_handles_and_job(vec![stdin_nul.0, stdout_write.0, stderr_write.0], job.raw())
            .context("init PROC_THREAD_ATTRIBUTE_LIST")?;

        // SAFETY: `STARTUPINFOEXW` is plain C data; zero-init + `cb` is required.
        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = stdin_nul.0;
        si.StartupInfo.hStdOutput = stdout_write.0;
        si.StartupInfo.hStdError = stderr_write.0;
        si.lpAttributeList = attrs.as_mut_ptr();

        let app_wide = to_wide_nul(program.as_os_str());
        let mut cmdline = build_cmdline(program, args);
        let env_block = build_env_block(path_env);
        let cwd_wide = to_wide_nul(dir.as_os_str());
        // SAFETY: `PROCESS_INFORMATION` is plain C data.
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

        // SAFETY: all wide strings, env block, attribute list, job, and handles live across `CreateProcessW`.
        let ok = unsafe {
            CreateProcessW(
                app_wide.as_ptr(),
                cmdline.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                TRUE,
                CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                env_block.as_ptr().cast(),
                cwd_wide.as_ptr(),
                &raw const si.StartupInfo,
                &raw mut pi,
            )
        };
        // Delete the attribute list before closing the handles it referenced,
        // and close our copies of the child's stdio handles immediately so pipes
        // hit EOF as soon as the job's process tree exits.
        drop(attrs);
        drop(stdin_nul);
        drop(stdout_write);
        drop(stderr_write);
        if ok == 0 {
            return Err(io::Error::last_os_error()).context("couldn't start it");
        }
        let proc_handle = OwnedHandle(pi.hProcess);
        drop(OwnedHandle(pi.hThread));

        let out_reader = PipeReader::spawn(stdout, snippets::MAX_OUTPUT + 1);
        let err_reader = PipeReader::spawn(stderr, 4096);

        let wait_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: `proc_handle.0` is a valid waitable process handle.
        let timed_out = match unsafe { WaitForSingleObject(proc_handle.0, wait_ms) } {
            WAIT_OBJECT_0 => false,
            WAIT_TIMEOUT => true,
            _ => {
                job.terminate();
                let _ = out_reader.finish();
                let _ = err_reader.finish();
                return Err(io::Error::last_os_error()).context("wait for snippet subprocess");
            }
        };

        if timed_out {
            job.terminate();
            // SAFETY: wait briefly for process teardown before joining pipe readers.
            unsafe {
                WaitForSingleObject(proc_handle.0, 5_000);
            }
            let _ = out_reader.finish();
            let _ = err_reader.finish();
            bail!("it took longer than {} s", timeout.as_secs_f64());
        }

        let mut raw_exit_code = 1u32;
        // SAFETY: `proc_handle.0` has exited and `raw_exit_code` is a valid out-pointer.
        let exit_code = (unsafe { GetExitCodeProcess(proc_handle.0, &raw mut raw_exit_code) } != 0).then_some(raw_exit_code as i32);
        let pending = exit_code == Some(snippets::PENDING_EXIT_CODE);
        let (mut out, err) = if pending {
            // A pending source (#652) leaves its slow work running in the
            // background: clear KILL_ON_JOB_CLOSE before dropping `job`, and
            // don't hang if a surviving child inherited a pipe.
            job.detach();
            let err = err_reader.finish_within(PENDING_PIPE_DRAIN);
            let out = out_reader.finish_within(PENDING_PIPE_DRAIN);
            (out, err)
        } else {
            // Terminate any lingering descendants that inherited stdout/stderr pipes
            // before joining the reader threads.
            job.terminate();
            (out_reader.finish(), err_reader.finish())
        };
        let capped = out.len() > snippets::MAX_OUTPUT;
        if capped {
            out.truncate(snippets::MAX_OUTPUT);
            if let Some(i) = out.iter().rposition(|&b| b == b'\n') {
                out.truncate(i + 1);
            }
        }
        Ok(Output {
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
            exit_code,
            capped,
        })
    }
}

/// Run `cmd` in its own process group: no stdin, output capped, killed
/// (with everything it started) at `timeout`. `shell_program`
/// (`shell.program`) picks the PowerShell that runs a `.ps1` on Windows.
fn run(cmd: &Command, dir: &Path, path: &str, timeout: Duration, shell_program: Option<&str>) -> Result<Output> {
    #[cfg(not(windows))]
    let _ = shell_program;
    #[cfg(windows)]
    {
        match cmd {
            Command::Argv(argv) => {
                let first = argv.first().context("nothing to run")?;
                let program = find_in(path, first).with_context(|| format!("{first} isn't installed here"))?;
                if is_ps1(&program) {
                    // A plugin's script (`gw-tasks.ps1`, #655).
                    let (pwsh, args) = crate::launch::powershell_script(shell_program, &program, &argv[1..], false)?;
                    return win_proc::run_in_job(Path::new(&pwsh), &args, dir, path, timeout);
                }
                win_proc::run_in_job(&program, &argv[1..], dir, path, timeout)
            }
            Command::Shell(_) => {
                // Snippet shell templates are rendered with POSIX single-quoting,
                // which `cmd.exe` does not treat as quoting (command injection risk).
                bail!("shell snippet sources aren't supported on Windows yet (tracked in #278)")
            }
        }
    }
    #[cfg(not(windows))]
    {
        let mut c = match cmd {
            Command::Argv(argv) => {
                let first = argv.first().context("nothing to run")?;
                let program = find_in(path, first).with_context(|| format!("{first} isn't installed here"))?;
                let mut c = std::process::Command::new(program);
                c.args(&argv[1..]);
                c
            }
            Command::Shell(text) => {
                #[cfg(unix)]
                {
                    let mut c = std::process::Command::new("/bin/sh");
                    c.arg("-c").arg(text);
                    c
                }
                #[cfg(not(unix))]
                {
                    let _ = text;
                    bail!("shell snippet sources aren't supported on this platform")
                }
            }
        };
        c.current_dir(dir)
            .env("PATH", path)
            // Never wait for a password or a pager.
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_PAGER", "cat")
            .env("PAGER", "cat")
            .env_remove("GOATTY_SOCKET")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            c.process_group(0);
        }
        let mut child = c.spawn().context("couldn't start it")?;
        #[cfg(unix)]
        let pid = child.id();
        let stdout = child.stdout.take().context("no stdout")?;
        let stderr = child.stderr.take().context("no stderr")?;
        let out_reader = PipeReader::spawn(stdout, snippets::MAX_OUTPUT + 1);
        let err_reader = PipeReader::spawn(stderr, 4096);
        let deadline = Instant::now() + timeout;
        let kill = |child: &mut std::process::Child| {
            #[cfg(unix)]
            {
                let _ = child;
                // SAFETY: kill(2) with a negative pid signals the process group the
                // child leads (`process_group(0)`); no memory is involved.
                unsafe {
                    libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
                }
            }
            #[cfg(not(unix))]
            {
                let _ = child.kill();
            }
        };
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break s;
            }
            if Instant::now() >= deadline {
                kill(&mut child);
                let _ = child.wait();
                let _ = out_reader.finish();
                let _ = err_reader.finish();
                bail!("it took longer than {} s", timeout.as_secs_f64());
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let exit_code = status.code();
        let pending = exit_code == Some(snippets::PENDING_EXIT_CODE);
        let (mut out, err) = if pending {
            // A pending source (#652) leaves its slow work running in the
            // background: skip the process-group kill, and don't hang if a
            // surviving child inherited a pipe.
            let err = err_reader.finish_within(PENDING_PIPE_DRAIN);
            let out = out_reader.finish_within(PENDING_PIPE_DRAIN);
            (out, err)
        } else {
            // Whatever it left running in its group (a pager, a subshell) goes too.
            kill(&mut child);
            (out_reader.finish(), err_reader.finish())
        };
        let capped = out.len() > snippets::MAX_OUTPUT;
        if capped {
            out.truncate(snippets::MAX_OUTPUT);
            // Up to the last whole line.
            if let Some(i) = out.iter().rposition(|&b| b == b'\n') {
                out.truncate(i + 1);
            }
        }
        Ok(Output {
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
            exit_code,
            capped,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(snippets: serde_json::Value) -> HostSettings {
        HostSettings { snippets: serde_json::from_value(snippets).unwrap(), ..HostSettings::default() }
    }

    #[test]
    fn sources_get_paths_with_the_home_directory() {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
        let values: snippets::Answers = [("dir".to_string(), "~/src\n/opt".to_string()), ("text".to_string(), "~/src".to_string())].into();
        let out = expand_paths(&values, |id| Some(if id == "dir" { InputKind::Folder } else { InputKind::Text }));
        assert_eq!(out["dir"], format!("{}/src\n/opt", home.display()));
        assert_eq!(out["text"], "~/src", "only paths");
    }

    #[test]
    fn lists_user_and_builtin_snippets_with_missing_programs() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let h = settings(json!({
            "mine": {"title": "Mine", "line": "goatty-no-such-program {x} | sort", "input": [{"id": "x", "label": "X"}]},
            "broken": {"title": "Broken", "line": "echo '{x}'", "input": [{"id": "x", "label": "X"}]}
        }));
        let l = list(&dirs, &h);
        let m = l.snippets.iter().find(|s| s.origin.mine()).unwrap();
        assert_eq!(m.snippet.id, "mine");
        assert_eq!(m.missing, ["goatty-no-such-program"], "sort is there");
        assert!(l.issues.iter().any(|i| i.starts_with("snippets.broken.line") && i.contains("inside quotes")), "{:?}", l.issues);
        // The basics pack comes with goatty.
        assert!(l.snippets.iter().any(|s| s.origin.owner == "basics"));
        assert!(l.expansions.iter().any(|e| e.origin.owner == "basics" && e.rule().say == "| top {n}" && e.rule().id == "top"));
    }

    /// #655: plugins' Windows scripts are `.ps1` files, which PowerShell runs
    /// by name, and cmdlets aren't programs on PATH.
    #[cfg(windows)]
    #[test]
    fn windows_ps1_scripts_and_cmdlets_are_not_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let bin = dirs.shell_dir().join(crate::zsh::SCRIPTS_DIR);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("goatty-test-gw.ps1"), "Write-Output gw\r\n").unwrap();
        std::fs::write(bin.join("goatty-test-gw.cmd"), "@echo cmd\r\n").unwrap();
        assert_eq!(find_in(&bin.to_string_lossy(), "goatty-test-gw"), Some(bin.join("goatty-test-gw.ps1")), "as PowerShell picks");
        let h = settings(json!({
            "gw": {"title": "Gw", "line": "goatty-test-gw {t}", "input": [{"id": "t", "label": "T"}]},
            "grep": {"title": "Grep", "line": "Get-ChildItem -Recurse | Select-String {x} | sls y | where-object z", "input": [{"id": "x", "label": "X"}]}
        }));
        let l = list(&dirs, &h);
        for id in ["gw", "grep"] {
            let s = l.snippets.iter().find(|s| s.origin.mine() && s.snippet.id == id).unwrap();
            assert!(s.missing.is_empty(), "{id}: {:?}", s.missing);
        }
    }

    /// #655: a source that is a plugin's `.ps1` runs with PowerShell, gets
    /// its arguments, and can answer "pending".
    #[cfg(windows)]
    #[test]
    fn windows_ps1_source_runs_with_powershell() {
        if crate::launch::find_powershell().is_none() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(
            bin.join("goatty-test-tasks.ps1"),
            "if ($args[0] -eq 'wait') { [Console]::Error.WriteLine('Gradle is still listing'); exit 75 }\r\n\
             Write-Output \"build`tAssembles ($($args -join ','))\"\r\n",
        )
        .unwrap();
        let path_env = format!("{};{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        let argv = |a: &[&str]| Command::Argv(std::iter::once("goatty-test-tasks").chain(a.iter().copied()).map(str::to_string).collect());
        let out = run(&argv(&["a b", "-p"]), tmp.path(), &path_env, Duration::from_secs(10), None).unwrap();
        assert_eq!(out.exit_code, Some(0), "stderr: {}", out.stderr);
        assert_eq!(out.stdout.trim(), "build\tAssembles (a b,-p)");
        let out = run(&argv(&["wait"]), tmp.path(), &path_env, Duration::from_secs(10), None).unwrap();
        assert_eq!(out.exit_code, Some(snippets::PENDING_EXIT_CODE), "stderr: {}", out.stderr);
        assert!(out.stderr.contains("Gradle is still listing"), "{:?}", out.stderr);
    }

    #[cfg(unix)]
    #[test]
    fn suggestions_come_from_the_hosts_own_definition() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let work = tmp.path().join("work");
        std::fs::create_dir(&work).unwrap();
        std::fs::write(work.join("b.txt"), "").unwrap();
        std::fs::write(work.join("a.txt"), "").unwrap();
        let h = settings(json!({
            "files": {"title": "Pick a file", "line": "cat {f}", "input": [{"id": "f", "label": "File", "source": {"run": ["ls", "-1"]}}]},
            "dep": {"title": "Dependent", "line": "echo {a} {b}", "input": [
                {"id": "a", "label": "A"},
                {"id": "b", "label": "B", "source": {"run": ["printf", "%s\\t%s\\n", "{a}", "detail"], "split": "\t"}}
            ]},
            "slow": {"title": "Slow", "line": "echo {x}", "input": [{"id": "x", "label": "X", "source": {"sh": "sleep 5; echo late", "timeout": 0.3}}]},
            "fails": {"title": "Fails", "line": "echo {x}", "input": [{"id": "x", "label": "X", "source": {"sh": "echo nope >&2; exit 3"}}]},
            "polite": {"title": "Polite", "line": "echo {x}", "input": [{"id": "x", "label": "X", "source": {"sh": "exit 1", "on_fail": "Not in a git repository"}}]},
            "pending": {"title": "Pending", "line": "echo {x}", "input": [{"id": "x", "label": "X", "source": {"sh": "printf 'build\\tAssembles\\nclean\\n'; echo 'Updating the task list' >&2; exit 75", "split": "\t", "on_fail": "Not a Gradle project"}}]},
            "pending-none": {"title": "Pending none", "line": "echo {x}", "input": [{"id": "x", "label": "X", "source": {"sh": "echo 'Gradle is still listing the tasks (25 s so far)' >&2; exit 75", "on_fail": "Not a Gradle project"}}]},
            "pending-quiet": {"title": "Pending quiet", "line": "echo {x}", "input": [{"id": "x", "label": "X", "source": {"sh": "exit 75", "on_fail": "Not a Gradle project"}}]}
        }));
        let s = |id: &str, input: &str, values: &[(&str, &str)]| {
            let v = values.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect();
            suggest(&dirs, &h, MINE, id, input, &v, Some(work.to_str().unwrap())).unwrap()
        };
        let r = s("files", "f", &[]);
        assert!(!r.pending);
        assert_eq!(r.items.iter().map(|i| i.value.as_str()).collect::<Vec<_>>(), ["a.txt", "b.txt"], "in the pane's directory");
        assert_eq!(s("dep", "b", &[]).note.as_deref(), Some("Fill in A first"));
        let r = s("dep", "b", &[("a", "x; rm -rf ~ $(id)")]);
        assert_eq!(r.items[0].value, "x; rm -rf ~ $(id)", "one argument, no shell");
        assert_eq!(r.items[0].detail.as_deref(), Some("detail"));
        let t = Instant::now();
        let r = s("slow", "x", &[]);
        assert!(t.elapsed() < Duration::from_secs(3), "killed at the time limit");
        assert!(!r.pending && r.items.is_empty() && r.note.unwrap().contains("longer than"));
        let r = s("fails", "x", &[]);
        assert!(!r.pending && r.note.as_deref() == Some("nope"));
        let r = s("polite", "x", &[]);
        assert!(!r.pending && r.note.as_deref() == Some("Not in a git repository"));
        // Exit 75 (EX_TEMPFAIL) reports pending with stderr's first line, never
        // `on_fail`, and the items it printed so far (a stale list, #657).
        let r = s("pending", "x", &[]);
        assert!(r.pending);
        assert_eq!(
            r.items.iter().map(|i| (i.value.as_str(), i.detail.as_deref())).collect::<Vec<_>>(),
            [("build", Some("Assembles")), ("clean", None)]
        );
        assert_eq!(r.note.as_deref(), Some("Updating the task list"));
        let r = s("pending-none", "x", &[]);
        assert!(r.pending);
        assert!(r.items.is_empty(), "no items is no \"Nothing to suggest\"");
        assert_eq!(r.note.as_deref(), Some("Gradle is still listing the tasks (25 s so far)"));
        let r = s("pending-quiet", "x", &[]);
        assert!(r.pending);
        assert!(r.items.is_empty());
        assert_eq!(r.note, None);
        // Only what the host has: no such snippet, owner or input.
        let none = snippets::Answers::new();
        assert!(suggest(&dirs, &h, MINE, "nope", "x", &none, None).is_err());
        assert!(suggest(&dirs, &h, "no-such-plugin", "files", "f", &none, None).is_err());
        assert!(suggest(&dirs, &h, MINE, "files", "nope", &none, None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn pending_source_leaves_background_work_running() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let work = tmp.path().join("work");
        std::fs::create_dir(&work).unwrap();
        // Neither background subshell uses `setsid`, and the pending one keeps
        // inherited stdio pipes open to verify `run` neither kills it nor hangs.
        let h = settings(json!({
            "pending-bg": {"title": "Pending BG", "line": "echo {x}", "input": [{"id": "x", "label": "X", "source": {
                "sh": "(sleep 0.35; echo ok > survived.txt) & echo stale; echo 'Still working' >&2; exit 75"
            }}]},
            "normal-bg": {"title": "Normal BG", "line": "echo {x}", "input": [{"id": "x", "label": "X", "source": {
                "sh": "(sleep 0.25; echo nope > killed.txt) & echo ready"
            }}]}
        }));
        let empty = snippets::Answers::new();
        let cwd = work.to_str().unwrap();

        let start = Instant::now();
        let r = suggest(&dirs, &h, MINE, "pending-bg", "x", &empty, Some(cwd)).unwrap();
        assert!(start.elapsed() < Duration::from_secs(2), "pending run hung on inherited pipe: {:?}", start.elapsed());
        assert!(r.pending);
        assert_eq!(r.note.as_deref(), Some("Still working"));
        // The background subshell still holds stdout: what was printed comes anyway.
        assert_eq!(r.items.iter().map(|i| i.value.as_str()).collect::<Vec<_>>(), ["stale"]);

        let survived = work.join("survived.txt");
        let wait_until = Instant::now() + Duration::from_secs(3);
        while !survived.exists() && Instant::now() < wait_until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(survived.exists(), "background work of pending source should survive");

        let r = suggest(&dirs, &h, MINE, "normal-bg", "x", &empty, Some(cwd)).unwrap();
        assert!(!r.pending);
        assert_eq!(r.items.iter().map(|i| i.value.as_str()).collect::<Vec<_>>(), ["ready"]);
        std::thread::sleep(Duration::from_millis(400));
        assert!(!work.join("killed.txt").exists(), "ordinary exit must still kill leftover descendants");
    }

    #[cfg(windows)]
    #[test]
    fn windows_descendant_holding_inherited_pipe_does_not_hang_run() {
        let tmp = tempfile::tempdir().unwrap();
        let path_env = std::env::var("PATH").unwrap_or_default();
        // Spawn a background descendant (`start /B ping -n 30`) that inherits
        // stdout/stderr handles while the parent `cmd.exe` prints a marker and
        // exits immediately. Because the child is assigned to the Job Object
        // at creation time via `PROC_THREAD_ATTRIBUTE_JOB_LIST`, the descendant
        // joins the job automatically and `job.terminate()` closes its inherited
        // pipe handles so `run` does not hang for 30 seconds.
        let cmd = Command::Argv(vec![
            "cmd.exe".into(),
            "/C".into(),
            "start /B cmd.exe /C \"ping -n 30 127.0.0.1 >nul\" & echo SNIPPET_DESCENDANT_OK".into(),
        ]);
        let start = Instant::now();
        let out = run(&cmd, tmp.path(), &path_env, Duration::from_secs(10), None).unwrap();
        assert!(start.elapsed() < Duration::from_secs(5), "run hung waiting for descendant pipe: {:?}", start.elapsed());
        assert_eq!(out.exit_code, Some(0), "stderr: {}", out.stderr);
        assert!(out.stdout.contains("SNIPPET_DESCENDANT_OK"), "stdout: {:?}", out.stdout);

        // Also verify timeout terminates the entire process tree promptly.
        let slow = Command::Argv(vec!["cmd.exe".into(), "/C".into(), "ping -n 30 127.0.0.1 >nul".into()]);
        let start = Instant::now();
        let err = run(&slow, tmp.path(), &path_env, Duration::from_millis(300), None).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(5), "timeout cleanup hung: {:?}", start.elapsed());
        assert!(err.to_string().contains("longer than"), "{err:#}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_pending_source_leaves_background_work_running() {
        let tmp = tempfile::tempdir().unwrap();
        let path_env = std::env::var("PATH").unwrap_or_default();
        let marker = tmp.path().join("survived.txt");
        std::fs::write(tmp.path().join("bg.cmd"), "@echo off\r\nping -n 2 127.0.0.1 >nul\r\necho ok > survived.txt\r\n").unwrap();
        std::fs::write(tmp.path().join("run.cmd"), "@echo off\r\nstart /B cmd.exe /C bg.cmd\r\necho Still working 1>&2\r\nexit 75\r\n")
            .unwrap();
        let cmd = Command::Argv(vec!["cmd.exe".into(), "/C".into(), "run.cmd".into()]);
        let start = Instant::now();
        let out = run(&cmd, tmp.path(), &path_env, Duration::from_secs(10), None).unwrap();
        assert!(start.elapsed() < Duration::from_secs(5), "pending run hung on descendant pipe: {:?}", start.elapsed());
        assert_eq!(out.exit_code, Some(snippets::PENDING_EXIT_CODE));
        assert!(out.stderr.contains("Still working"), "stderr: {:?}", out.stderr);

        let wait_until = Instant::now() + Duration::from_secs(5);
        while !marker.exists() && Instant::now() < wait_until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(marker.exists(), "background work of pending source should survive job close");
    }

    /// #657: a `.ps1` source that answers with its stale list and exit 75
    /// (the gradle plugin's `gw-tasks.ps1`): the items come with the pending
    /// answer, and what it started with `Start-Process` survives.
    #[cfg(windows)]
    #[test]
    fn windows_pending_ps1_source_lists_items_and_keeps_its_refresh() {
        if crate::launch::find_powershell().is_none() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let bin = dirs.bin_dir();
        std::fs::create_dir_all(&bin).unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir(&work).unwrap();
        std::fs::write(
            bin.join("goatty-test-stale.ps1"),
            "if (Test-Path fresh.txt) { Write-Output \"build`tFresh\"; exit 0 }\r\n\
             Start-Process -FilePath (Get-Process -Id $PID).Path -WindowStyle Hidden \
               -ArgumentList '-NoProfile','-NonInteractive','-Command','Start-Sleep -Milliseconds 500; Set-Content fresh.txt ok'\r\n\
             Write-Output \"build`tStale\"\r\nWrite-Output 'clean'\r\n\
             [Console]::Error.WriteLine('Updating the task list')\r\nexit 75\r\n",
        )
        .unwrap();
        let h = settings(json!({
            "tasks": {"title": "Tasks", "line": "gw {t}", "input": [{"id": "t", "label": "Task", "source": {
                "run": ["goatty-test-stale"], "split": "\t", "timeout": 10
            }}]}
        }));
        let empty = snippets::Answers::new();
        let cwd = work.to_str().unwrap();
        let r = suggest(&dirs, &h, MINE, "tasks", "t", &empty, Some(cwd)).unwrap();
        assert!(r.pending, "{r:?}");
        assert_eq!(r.note.as_deref(), Some("Updating the task list"));
        assert_eq!(
            r.items.iter().map(|i| (i.value.as_str(), i.detail.as_deref())).collect::<Vec<_>>(),
            [("build", Some("Stale")), ("clean", None)]
        );
        // Asked again like the picker does, until the refresh is done.
        let deadline = Instant::now() + Duration::from_secs(20);
        let r = loop {
            std::thread::sleep(Duration::from_millis(500));
            let r = suggest(&dirs, &h, MINE, "tasks", "t", &empty, Some(cwd)).unwrap();
            if !r.pending || Instant::now() > deadline {
                break r;
            }
        };
        assert!(!r.pending, "the refresh should survive the pending answer: {r:?}");
        assert_eq!(r.items.iter().map(|i| (i.value.as_str(), i.detail.as_deref())).collect::<Vec<_>>(), [("build", Some("Fresh"))]);
    }
}
