//! Which program runs in the foreground of a PTY: the shell while it waits
//! at the prompt, `nvim` while that runs. Tabs show it (title fallback and
//! icon), `goattyd list` reports it.
//!
//! On Unix, the foreground process group comes from the PTY (`tcgetpgrp`), the
//! name and arguments from `/proc` on Linux, libproc and `KERN_PROCARGS2` on
//! macOS, and `sysctl(kern.proc…)` on FreeBSD, NetBSD, OpenBSD and DragonFly
//! (one module per platform under `process/`). On Windows, which has no
//! foreground process group, we follow the session shell's newest child in
//! its Win32 process tree (`CreateToolhelp32Snapshot` +
//! `QueryFullProcessImageNameW` + `NtQueryInformationProcess` with
//! `ProcessCommandLineInformation` for coding agents under `node`/`python`)
//! and strip `.exe`.
//!
//! [`ForegroundWatch`] checks again a little after something happened on the
//! PTY (output, input), so it costs nothing while the session is idle and at
//! most a couple of probes per second during a flood.

use std::time::{Duration, Instant};

/// After a poke: a quick check (a command that just started), then a later
/// one (a command that starts slowly or prints nothing).
const FIRST_CHECK: Duration = Duration::from_millis(40);
const SECOND_CHECK: Duration = Duration::from_millis(450);

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as sys;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as sys;
#[cfg(target_os = "freebsd")]
mod freebsd;
#[cfg(target_os = "freebsd")]
use freebsd as sys;
#[cfg(target_os = "netbsd")]
mod netbsd;
#[cfg(target_os = "netbsd")]
use netbsd as sys;
#[cfg(target_os = "openbsd")]
mod openbsd;
#[cfg(target_os = "openbsd")]
use openbsd as sys;
#[cfg(target_os = "dragonfly")]
mod dragonfly;
#[cfg(target_os = "dragonfly")]
use dragonfly as sys;

/// Platforms without a reader (Windows has its own below; illumos…):
/// nothing is known.
#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
)))]
mod sys {
    use std::path::PathBuf;

    #[cfg(not(windows))]
    pub(super) fn comm(_pid: u32) -> Option<String> {
        None
    }
    #[cfg(not(windows))]
    pub(super) fn args(_pid: u32) -> Option<Vec<String>> {
        None
    }
    pub(super) fn env(_pid: u32) -> Option<Vec<String>> {
        None
    }
    pub(super) fn cwd(_pid: u32) -> Option<PathBuf> {
        None
    }
    pub(super) fn children() -> impl Fn(u32) -> Vec<u32> {
        |_| Vec::new()
    }
    pub(super) fn open_files(_pid: u32, _max: usize) -> Vec<PathBuf> {
        Vec::new()
    }
}

/// The name to show for process `pid`, if it can be found: the kernel's
/// name for it and its arguments, through [`display_name`].
pub fn process_name(pid: u32) -> Option<String> {
    #[cfg(windows)]
    {
        windows_impl::process_name(pid)
    }
    #[cfg(not(windows))]
    {
        let comm = sys::comm(pid).unwrap_or_default();
        let cmdline = sys::args(pid).map(|a| a.join("\0")).unwrap_or_default();
        display_name(&comm, cmdline.as_bytes())
    }
}

/// The working directory of process `pid` (`/proc` on Linux, libproc on
/// macOS, `kern.proc.cwd` or `kern.proc_cwd` on the BSDs; `None` on Windows
/// where goatty relies on OSC 7).
pub fn cwd(pid: u32) -> Option<std::path::PathBuf> {
    sys::cwd(pid)
}

/// What a process looks like from outside, for telling which program runs
/// and how to start it again (`goattyd`'s session resurrection, #344).
/// Each read is a few small `/proc` files on Linux, libproc and `sysctl`
/// calls on macOS and the BSDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process(pub u32);

impl Process {
    /// The name [`process_name`] shows for it.
    pub fn name(self) -> Option<String> {
        process_name(self.0)
    }

    /// Its arguments, `argv[0]` first (Linux, macOS, the BSDs, Windows).
    pub fn args(self) -> Option<Vec<String>> {
        #[cfg(windows)]
        let args = windows_impl::read_cmdline(self.0).map(|c| split_windows_cmdline(&c));
        #[cfg(not(windows))]
        let args = sys::args(self.0);
        args.filter(|a| !a.is_empty())
    }

    /// One of its environment variables as it started (Linux, macOS,
    /// FreeBSD, NetBSD, OpenBSD; only a process of the same user).
    pub fn env(self, name: &str) -> Option<String> {
        sys::env(self.0)?.iter().find_map(|kv| Some(kv.strip_prefix(name)?.strip_prefix('=')?.to_string()))
    }

    /// The process and its descendants, parents first, at most `max` (Linux,
    /// macOS, FreeBSD, NetBSD; elsewhere only the process).
    pub fn tree(self, max: usize) -> Vec<Process> {
        let children = sys::children();
        let mut out = vec![self];
        let mut i = 0;
        while i < out.len() && out.len() < max {
            let pid = out[i].0;
            i += 1;
            for c in children(pid) {
                if out.len() < max && !out.contains(&Process(c)) {
                    out.push(Process(c));
                }
            }
        }
        out
    }

    /// The files (and directories) it has open, at most `max` (Linux, macOS,
    /// FreeBSD).
    pub fn open_files(self, max: usize) -> Vec<std::path::PathBuf> {
        sys::open_files(self.0, max)
    }
}

/// Split NUL-separated strings (`/proc/<pid>/cmdline`, `kern.proc.args`):
/// the last one ends in a NUL too, and an empty argument stays.
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "netbsd", target_os = "dragonfly", test))]
fn split_nul(raw: &[u8]) -> Vec<String> {
    let raw = raw.strip_suffix(&[0]).unwrap_or(raw);
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

/// Read a `sysctl` by its MIB. The size is asked for first; a value that
/// grew since (a process table) is read again with more room.
#[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "dragonfly"))]
fn sysctl(mib: &[libc::c_int]) -> Option<Vec<u8>> {
    let mut mib = mib.to_vec();
    let len = mib.len() as libc::c_uint;
    for _ in 0..4 {
        let mut size: libc::size_t = 0;
        // SAFETY: a null buffer asks for the size needed; `mib` and `size` are valid.
        if unsafe { libc::sysctl(mib.as_mut_ptr(), len, std::ptr::null_mut(), &raw mut size, std::ptr::null_mut(), 0) } != 0 {
            return None;
        }
        size += size / 8 + 64;
        let mut buf = vec![0u8; size];
        // SAFETY: `buf` is valid for writes of `size` bytes.
        if unsafe { libc::sysctl(mib.as_mut_ptr(), len, buf.as_mut_ptr().cast(), &raw mut size, std::ptr::null_mut(), 0) } == 0 {
            buf.truncate(size);
            return Some(buf);
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOMEM) {
            return None;
        }
    }
    None
}

/// OpenBSD's `KERN_PROC_ARGS`: a NULL-terminated array of pointers, then the
/// strings they point at, all inside the buffer, which the kernel placed at
/// address `base`. Pointers are turned into offsets and bounds-checked
/// rather than followed.
#[cfg(any(target_os = "openbsd", test))]
fn parse_ptr_vector(buf: &[u8], base: usize, ptr_size: usize) -> Vec<String> {
    let mut out = Vec::new();
    for chunk in buf.chunks_exact(ptr_size) {
        let ptr = match ptr_size {
            8 => u64::from_ne_bytes(chunk.try_into().unwrap_or_default()) as usize,
            _ => u32::from_ne_bytes(chunk.try_into().unwrap_or_default()) as usize,
        };
        if ptr == 0 {
            break;
        }
        let Some(s) = ptr.checked_sub(base).and_then(|off| buf.get(off..)) else { break };
        let s = s.split(|&b| b == 0).next().unwrap_or_default();
        out.push(String::from_utf8_lossy(s).into_owned());
    }
    out
}

#[cfg(any(target_os = "macos", test))]
fn parse_procargs(buf: &[u8]) -> Option<(Vec<String>, Vec<String>)> {
    let argc = usize::try_from(i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?)).ok()?;
    let rest = &buf[4..];
    let rest = &rest[rest.iter().position(|&b| b == 0)?..];
    let rest = &rest[rest.iter().position(|&b| b != 0)?..];
    let mut parts = rest.split(|&b| b == 0);
    let text = |p: &[u8]| String::from_utf8_lossy(p).into_owned();
    let args: Vec<String> = parts.by_ref().take(argc).map(text).collect();
    let env = parts.take_while(|p| !p.is_empty()).map(text).collect();
    Some((args, env))
}

/// Strip a trailing `.exe` (case-insensitive) from a Windows image name so tab
/// icons and shell checks match Unix names (`pwsh`, `nvim`, `node`, `cmd`).
#[cfg(any(windows, test))]
pub(crate) fn strip_exe_suffix(name: &str) -> &str {
    if name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(".exe") { &name[..name.len() - 4] } else { name }
}

/// Pick a name from `/proc/<pid>/comm` and `/proc/<pid>/cmdline`.
///
/// `comm` is usually right: for a script it's the script's name (`ranger`,
/// not `python3`), and programs that rename themselves (Node's
/// `process.title`) update it. But the kernel cuts it to 15 bytes, so a
/// longer name comes from `argv[0]` when that starts with it. A login
/// shell's leading `-` (`-zsh`) is dropped. A runtime (`node`, `bun`,
/// `python3`…) running a known coding agent's package is reported as the
/// agent (`cursor-agent` runs as `node …/cursor-agent/…/index.js`).
pub fn display_name(comm: &str, cmdline: &[u8]) -> Option<String> {
    let argv0 = cmdline.split(|&b| b == 0).next().map(String::from_utf8_lossy).unwrap_or_default();
    let base = argv0.rsplit(['/', '\\']).next().unwrap_or_default().trim_start_matches('-').to_string();
    let comm = comm.trim_start_matches('-');
    let name = if comm.is_empty() || (comm.len() >= 15 && base.starts_with(comm)) { base } else { comm.to_string() };
    if is_runtime(&name)
        && let Some(agent) = agent_package(cmdline)
    {
        return Some(agent.to_string());
    }
    (!name.is_empty()).then_some(name)
}

/// Resolve a Windows image filename and optional raw command-line string into
/// the display name shown on tabs.
#[cfg(any(windows, test))]
pub(crate) fn display_name_windows(image_name: &str, cmdline: Option<&str>) -> Option<String> {
    let leaf = image_name.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = strip_exe_suffix(leaf);
    if name.is_empty() {
        return None;
    }
    if is_runtime(name)
        && let Some(cmd) = cmdline
        && let Some(agent) = agent_package_str(cmd)
    {
        return Some(agent.to_string());
    }
    Some(name.to_string())
}

/// Interpreters that run other programs' code (`node`, `bun`, `python3`, …).
pub fn is_runtime(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    matches!(stem, "node" | "nodejs" | "bun" | "deno" | "python" | "uv" | "uvx")
}

/// Where coding agents installed as packages live, and the name each goes
/// by: npm/bun packages under a `node_modules` folder, Cursor's installer's
/// versions folder. Only an installed package matches, not a project
/// folder that happens to have the name.
const AGENT_PACKAGES: &[(&str, &str)] = &[
    ("/node_modules/@anthropic-ai/claude-code/", "claude"),
    ("/node_modules/@openai/codex/", "codex"),
    ("/node_modules/opencode-ai/", "opencode"),
    ("/node_modules/@google/gemini-cli/", "gemini"),
    ("/node_modules/@github/copilot/", "copilot"),
    ("/cursor-agent/versions/", "cursor-agent"),
    ("/node_modules/@mariozechner/pi-coding-agent/", "pi"),
    ("/node_modules/@sourcegraph/amp/", "amp"),
    ("/node_modules/@qwen-code/qwen-code/", "qwen"),
];

/// Match a single path/argument against [`AGENT_PACKAGES`], normalizing
/// backslashes so Windows paths match too.
fn match_agent_path(arg: &str) -> Option<&'static str> {
    if arg.contains('\\') {
        let norm = arg.replace('\\', "/");
        AGENT_PACKAGES.iter().find(|(dir, _)| norm.contains(dir)).map(|(_, name)| *name)
    } else {
        AGENT_PACKAGES.iter().find(|(dir, _)| arg.contains(dir)).map(|(_, name)| *name)
    }
}

/// The agent whose package an argument of a NUL-separated command line is in.
fn agent_package(cmdline: &[u8]) -> Option<&'static str> {
    let args = cmdline.split(|&b| b == 0).skip(1).take(8).map(String::from_utf8_lossy);
    for arg in args {
        if let Some(name) = match_agent_path(&arg) {
            return Some(name);
        }
    }
    None
}

/// The agent whose package appears in a Windows command-line string.
#[cfg(any(windows, test))]
fn agent_package_str(cmdline: &str) -> Option<&'static str> {
    // Split on whitespace/quotes conservatively: skip argv[0] by taking tokens
    // after the first.
    let mut parts = split_windows_cmdline(cmdline).into_iter().skip(1).take(8);
    parts.find_map(|arg| match_agent_path(&arg))
}

#[cfg(any(windows, test))]
fn split_windows_cmdline(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in cmd.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Console hosts ConPTY starts next to the shell; never the foreground.
#[cfg(any(windows, test))]
fn is_console_helper(exe_name: &str) -> bool {
    let name = strip_exe_suffix(exe_name);
    name.eq_ignore_ascii_case("conhost") || name.eq_ignore_ascii_case("openconsole")
}

/// Shells and `cmd /c` wrappers (npm's `.cmd` shims): with a single child,
/// that child is what runs in the foreground, as with a nested shell on Unix.
#[cfg(any(windows, test))]
fn is_shell_or_shim(exe_name: &str) -> bool {
    let name = strip_exe_suffix(exe_name).to_ascii_lowercase();
    matches!(name.as_str(), "cmd" | "pwsh" | "powershell" | "bash" | "sh" | "zsh" | "fish" | "nu")
}

/// Windows has no foreground process group, so pick what Unix's
/// `tcgetpgrp` would roughly give: the shell's newest child (by creation
/// time, then PID), followed down through shells and `cmd` wrappers that
/// have exactly one child. A program's own children (opencode's `git`, an
/// editor's language servers) never count, so the tab keeps the program's
/// name and icon. `children` maps a PID to its `(pid, exe name)` children.
#[cfg(any(windows, test))]
fn pick_foreground(shell_pid: u32, children: &std::collections::HashMap<u32, Vec<(u32, String)>>, created: impl Fn(u32) -> u64) -> u32 {
    let kids = |pid: u32| -> Vec<&(u32, String)> {
        children.get(&pid).map(|k| k.iter().filter(|(_, name)| !is_console_helper(name)).collect()).unwrap_or_default()
    };
    let Some((mut cur, mut name)) =
        kids(shell_pid).into_iter().max_by_key(|(pid, _)| (created(*pid), *pid)).map(|(pid, name)| (*pid, name.as_str()))
    else {
        return shell_pid;
    };
    // Bounded so a PID-reuse cycle in the snapshot can't loop forever.
    for _ in 0..8 {
        if !is_shell_or_shim(name) {
            break;
        }
        match kids(cur).as_slice() {
            [(pid, n)] => (cur, name) = (*pid, n.as_str()),
            _ => break,
        }
    }
    cur
}

#[cfg(windows)]
mod windows_impl {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::Foundation::{
        CloseHandle, FALSE, FILETIME, HANDLE, INVALID_HANDLE_VALUE, STATUS_BUFFER_OVERFLOW, STATUS_BUFFER_TOO_SMALL,
        STATUS_INFO_LENGTH_MISMATCH,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    use super::display_name_windows;

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a valid Win32 handle owned exclusively by `self`.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    fn process_creation_time(pid: u32) -> u64 {
        // SAFETY: plain Win32 call; handle is checked and closed.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) };
        if raw.is_null() {
            return 0;
        }
        let handle = OwnedHandle(raw);
        let mut created = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut exit = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut kernel = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut user = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        // SAFETY: `handle.0` is open and all four `FILETIME` pointers are valid writable locals.
        let ok = unsafe { GetProcessTimes(handle.0, &raw mut created, &raw mut exit, &raw mut kernel, &raw mut user) };
        if ok == 0 {
            return 0;
        }
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
    }

    /// Walk the Win32 process tree rooted at `shell_pid` and return the
    /// program running in its foreground (see [`super::pick_foreground`]),
    /// or `shell_pid` itself when idle.
    pub(crate) fn foreground_pid(shell_pid: u32) -> Option<u32> {
        // SAFETY: plain Win32 snapshot call; returned handle is validated before use.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return Some(shell_pid);
        }
        let snap = OwnedHandle(snap);

        // SAFETY: `PROCESSENTRY32W` is plain C data; zero-initialization + `dwSize` is required.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        let mut children: HashMap<u32, Vec<(u32, String)>> = HashMap::new();
        let mut shell_seen = false;

        // SAFETY: `snap.0` is a valid snapshot handle and `entry` has `dwSize` set.
        let mut ok = unsafe { Process32FirstW(snap.0, &raw mut entry) };
        while ok != 0 {
            let pid = entry.th32ProcessID;
            let parent = entry.th32ParentProcessID;
            if pid == shell_pid {
                shell_seen = true;
            }
            let nul = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = OsString::from_wide(&entry.szExeFile[..nul]).to_string_lossy().into_owned();
            if pid != 0 && pid != parent {
                children.entry(parent).or_default().push((pid, name));
            }
            // SAFETY: same valid snapshot handle and `entry`.
            ok = unsafe { Process32NextW(snap.0, &raw mut entry) };
        }

        if !shell_seen {
            return None;
        }

        Some(super::pick_foreground(shell_pid, &children, process_creation_time))
    }

    fn query_image_path(handle: HANDLE) -> Option<String> {
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `handle` is open and `buf` has space for `len` UTF-16 code units.
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &raw mut len) };
        if ok == 0 || len == 0 {
            return None;
        }
        Some(OsString::from_wide(&buf[..len as usize]).to_string_lossy().into_owned())
    }

    /// Query a process's command line from the kernel via
    /// `NtQueryInformationProcess(ProcessCommandLineInformation)` (Windows 8.1+).
    /// Needs only `PROCESS_QUERY_LIMITED_INFORMATION` (avoiding `PROCESS_VM_READ`
    /// and `ReadProcessMemory`) and handles cross-bitness (WOW64) targets.
    fn read_cmdline_from_handle(handle: HANDLE) -> Option<String> {
        const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
        const INITIAL_BYTES: usize = 512;
        const MAX_BUF_BYTES: usize = 64 * 1024;
        // Cap at 8 KiB (4096 UTF-16 code units) — plenty for agent package paths.
        const MAX_CMDLINE_BYTES: usize = 8192;

        #[repr(C)]
        struct UnicodeString {
            length: u16,
            _maximum_length: u16,
            buffer: *const u16,
        }

        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn NtQueryInformationProcess(
                process_handle: HANDLE,
                process_information_class: u32,
                process_information: *mut std::ffi::c_void,
                process_information_length: u32,
                return_length: *mut u32,
            ) -> i32;
        }

        let buf = (|| {
            let mut capacity = INITIAL_BYTES;
            for _ in 0..4 {
                let words = capacity.div_ceil(std::mem::size_of::<usize>()).max(1);
                let mut buf = vec![0usize; words];
                let buf_bytes = words * std::mem::size_of::<usize>();
                let mut ret_len = 0u32;
                // SAFETY: `handle` is open with `PROCESS_QUERY_LIMITED_INFORMATION`,
                // `buf` is pointer-aligned with `buf_bytes` writable bytes, and `ret_len`
                // is a valid out-pointer.
                let status = unsafe {
                    NtQueryInformationProcess(
                        handle,
                        PROCESS_COMMAND_LINE_INFORMATION,
                        buf.as_mut_ptr().cast(),
                        buf_bytes as u32,
                        &raw mut ret_len,
                    )
                };
                if status >= 0 {
                    return Some(buf);
                }
                if matches!(status, STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_TOO_SMALL | STATUS_BUFFER_OVERFLOW) {
                    let needed = ret_len as usize;
                    if needed > buf_bytes && needed <= MAX_BUF_BYTES {
                        capacity = needed;
                        continue;
                    }
                }
                return None;
            }
            None
        })()?;

        let buf_bytes = buf.len() * std::mem::size_of::<usize>();
        if buf_bytes < std::mem::size_of::<UnicodeString>() {
            return None;
        }
        // SAFETY: `buf` is `usize`-aligned (satisfying `UnicodeString` alignment)
        // and was populated by a successful `NtQueryInformationProcess` call.
        let us = unsafe { &*buf.as_ptr().cast::<UnicodeString>() };
        if us.length == 0 || us.buffer.is_null() {
            return None;
        }
        let start = buf.as_ptr() as usize;
        let end = start.checked_add(buf_bytes)?;
        let ptr = us.buffer as usize;
        let byte_len = usize::from(us.length);
        if ptr < start || !us.buffer.is_aligned() || ptr.checked_add(byte_len).is_none_or(|e| e > end) {
            return None;
        }
        let word_len = byte_len.min(MAX_CMDLINE_BYTES) / 2;
        if word_len == 0 {
            return None;
        }
        // SAFETY: verified above that `us.buffer` is 2-byte aligned and points to at
        // least `word_len` UTF-16 code units wholly inside `buf`.
        let wide = unsafe { std::slice::from_raw_parts(us.buffer, word_len) };
        Some(OsString::from_wide(wide).to_string_lossy().into_owned())
    }

    pub(crate) fn read_cmdline(pid: u32) -> Option<String> {
        // SAFETY: plain Win32 call; returned handle is validated and closed on drop.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) };
        if raw.is_null() {
            return None;
        }
        let handle = OwnedHandle(raw);
        read_cmdline_from_handle(handle.0)
    }

    pub(crate) fn process_name(pid: u32) -> Option<String> {
        // SAFETY: plain Win32 call; handle is validated and closed on drop.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) };
        if raw.is_null() {
            return None;
        }
        let handle = OwnedHandle(raw);
        let image = query_image_path(handle.0)?;
        let leaf = image.rsplit(['/', '\\']).next().unwrap_or_default();
        let stem = super::strip_exe_suffix(leaf);
        let cmdline = if super::is_runtime(stem) { read_cmdline_from_handle(handle.0) } else { None };
        display_name_windows(&image, cmdline.as_deref())
    }
}

#[cfg(windows)]
pub(crate) fn windows_foreground_pid(shell_pid: u32) -> Option<u32> {
    windows_impl::foreground_pid(shell_pid)
}

/// Watches a PTY's foreground process on its own thread.
///
/// The thread sleeps until [`poke`](Self::poke)d, then checks after
/// [`FIRST_CHECK`] and again after [`SECOND_CHECK`] (repeating while pokes
/// keep coming), calling `on_change` whenever the name differs from the last
/// one it reported. Dropping the watch ends the thread.
pub struct ForegroundWatch {
    tx: flume::Sender<()>,
}

impl ForegroundWatch {
    /// `probe` returns the current foreground name. `on_change` gets the
    /// first value right away (on the watch thread) and every change after.
    pub fn spawn(
        thread_name: String,
        probe: impl Fn() -> Option<String> + Send + 'static,
        on_change: impl Fn(Option<String>) + Send + 'static,
    ) -> std::io::Result<Self> {
        // One pending poke is enough: they all mean "look again soon".
        let (tx, rx) = flume::bounded::<()>(1);
        std::thread::Builder::new().name(thread_name).spawn(move || {
            let mut last = probe();
            on_change(last.clone());
            let mut check = || {
                let now = probe();
                if now != last {
                    last = now.clone();
                    on_change(now);
                }
            };
            while rx.recv().is_ok() {
                loop {
                    if wait(&rx, FIRST_CHECK).is_none() {
                        return;
                    }
                    check();
                    let Some(poked) = wait(&rx, SECOND_CHECK) else { return };
                    check();
                    if !poked {
                        break;
                    }
                }
            }
        })?;
        Ok(Self { tx })
    }

    /// Something happened on the PTY; look again soon. Cheap and never
    /// blocks (call it on every read).
    pub fn poke(&self) {
        let _ = self.tx.try_send(());
    }
}

/// Sleep for `d`, swallowing pokes. `Some(poked)`, or `None` once the watch
/// was dropped.
fn wait(rx: &flume::Receiver<()>, d: Duration) -> Option<bool> {
    let deadline = Instant::now() + d;
    let mut poked = false;
    loop {
        match rx.recv_deadline(deadline) {
            Ok(()) => poked = true,
            Err(flume::RecvTimeoutError::Timeout) => return Some(poked),
            Err(flume::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn macos_procargs() {
        let mut buf = 3i32.to_ne_bytes().to_vec();
        buf.extend_from_slice(b"/usr/local/bin/claude\0\0\0claude\0--resume\0abc\0HOME=/Users/me\0CLAUDE_CONFIG_DIR=/c\0\0junk");
        let (args, env) = parse_procargs(&buf).unwrap();
        assert_eq!(args, ["claude", "--resume", "abc"]);
        assert_eq!(env, ["HOME=/Users/me", "CLAUDE_CONFIG_DIR=/c"]);
        assert_eq!(parse_procargs(&[1, 0]), None);
    }

    #[test]
    fn openbsd_args() {
        // Two pointers and a NULL, then the strings, at address 0x1000.
        let base = 0x1000usize;
        let mut buf = Vec::new();
        for p in [base + 24, base + 29, 0] {
            buf.extend_from_slice(&(p as u64).to_ne_bytes());
        }
        buf.extend_from_slice(b"nvim\0a.rs\0");
        assert_eq!(parse_ptr_vector(&buf, base, 8), ["nvim", "a.rs"]);
        // A pointer outside the buffer ends the list instead of being read.
        let mut bad = (base as u64 - 8).to_ne_bytes().to_vec();
        bad.extend_from_slice(&[0; 8]);
        assert!(parse_ptr_vector(&bad, base, 8).is_empty());
    }

    #[test]
    fn nul_separated() {
        assert_eq!(split_nul(b"vim\0\0file.rs\0"), ["vim", "", "file.rs"]);
        assert_eq!(split_nul(b"a\0b"), ["a", "b"]);
        assert!(split_nul(b"").is_empty());
        assert!(split_nul(b"\0").is_empty());
    }

    /// The test process itself: its name, arguments, environment, cwd, a
    /// child, and a file it holds open.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd", target_os = "netbsd"))]
    #[test]
    fn reads_a_live_process() {
        let me = Process(std::process::id());
        assert!(me.name().is_some_and(|n| !n.is_empty()));
        let exe = std::env::current_exe().unwrap();
        let args = me.args().unwrap();
        assert!(exe.ends_with(std::path::Path::new(&args[0]).file_name().unwrap()), "{args:?}");
        assert_eq!(me.env("PATH"), std::env::var("PATH").ok());
        #[cfg(not(target_os = "netbsd"))]
        assert_eq!(cwd(me.0).map(|p| p.canonicalize().unwrap()), Some(std::env::current_dir().unwrap().canonicalize().unwrap()));

        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let tree = me.tree(4096);
        child.kill().ok();
        child.wait().ok();
        assert!(tree.contains(&Process(child.id())), "{tree:?}");

        #[cfg(not(target_os = "netbsd"))]
        {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("held"), b"x").unwrap();
            let path = dir.path().join("held").canonicalize().unwrap();
            let _held = std::fs::File::open(&path).unwrap();
            let open: Vec<_> = me.open_files(4096).into_iter().filter_map(|p| p.canonicalize().ok()).collect();
            assert!(open.contains(&path), "{open:?}");
        }
    }

    /// Threads that exit while the tree is read don't hide a child that a
    /// later thread started.
    #[cfg(target_os = "linux")]
    #[test]
    fn finds_a_child_while_threads_exit() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};
        let me = Process(std::process::id());
        let (mut missed, mut reads) = (0, 0);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            // These exit one after another once `go` is dropped.
            let (go, threads): (Vec<_>, Vec<_>) = (0..64u64)
                .map(|i| {
                    let (tx, rx) = mpsc::channel::<()>();
                    let exit = move || {
                        rx.recv().ok();
                        std::thread::sleep(Duration::from_micros(i * 50));
                    };
                    (tx, std::thread::spawn(exit))
                })
                .unzip();
            // The child belongs to the thread that started it, which stays.
            let (started, child) = mpsc::channel();
            let (done, wait) = mpsc::channel::<()>();
            let parent = std::thread::spawn(move || {
                let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
                started.send(child.id()).unwrap();
                wait.recv().ok();
                child.kill().ok();
                child.wait().ok();
            });
            let child = Process(child.recv().unwrap());
            drop(go);
            while threads.iter().any(|t| !t.is_finished()) {
                reads += 1;
                missed += usize::from(!me.tree(4096).contains(&child));
            }
            drop(done);
            parent.join().unwrap();
            threads.into_iter().for_each(|t| t.join().unwrap());
        }
        assert_eq!(missed, 0, "of {reads} reads");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_children_by_parent() {
        assert_eq!(sys::parent(b"12 (a) R 9 (b\xff) S 34 12 12 0"), Some(34));
        assert_eq!(sys::parent(b"12 (cut"), None);
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let found = sys::children_by_parent(std::process::id());
        child.kill().ok();
        child.wait().ok();
        assert!(found.contains(&child.id()), "{found:?}");
    }

    #[test]
    fn names() {
        assert_eq!(display_name("nvim", b"nvim\0file.rs\0").as_deref(), Some("nvim"));
        // Scripts: comm is the script, argv[0] the interpreter.
        assert_eq!(display_name("ranger", b"/usr/bin/python3\0/usr/bin/ranger\0").as_deref(), Some("ranger"));
        // Login shells.
        assert_eq!(display_name("zsh", b"-zsh\0").as_deref(), Some("zsh"));
        assert_eq!(display_name("", b"-zsh\0").as_deref(), Some("zsh"));
        // comm is cut to 15 bytes.
        assert_eq!(display_name("rust-analyzer-p", b"/x/rust-analyzer-proc-macro-srv\0").as_deref(), Some("rust-analyzer-proc-macro-srv"));
        assert_eq!(display_name("", b"").as_deref(), None);
        // Coding agents under a runtime go by their own name.
        let cursor = b"/home/me/.local/share/cursor-agent/versions/1/node\0--use-system-ca\0/home/me/.local/share/cursor-agent/versions/1/index.js\0";
        assert_eq!(display_name("node", cursor).as_deref(), Some("cursor-agent"));
        let gemini = b"node\0/usr/lib/node_modules/@google/gemini-cli/dist/index.js\0";
        assert_eq!(display_name("node", gemini).as_deref(), Some("gemini"));
        assert_eq!(display_name("node", b"node\0server.js\0").as_deref(), Some("node"));
        let project = b"node\0/home/me/src/cursor-agent/index.js\0/home/me/opencode-ai/x.js\0";
        assert_eq!(display_name("node", project).as_deref(), Some("node"), "a project folder isn't the package");
        assert_eq!(display_name("vim", b"vim\0/x/@openai/codex/a.js\0").as_deref(), Some("vim"), "only runtimes");
    }

    #[test]
    fn windows_names_strip_exe_and_detect_agents() {
        assert_eq!(display_name_windows(r"C:\Program Files\PowerShell\7\pwsh.exe", None).as_deref(), Some("pwsh"));
        assert_eq!(display_name_windows(r"C:\Windows\System32\CMD.EXE", None).as_deref(), Some("CMD"));
        assert_eq!(
            display_name_windows(
                r"C:\Program Files\nodejs\node.exe",
                Some(
                    r#""C:\Program Files\nodejs\node.exe" "C:\Users\me\AppData\Roaming\npm\node_modules\@anthropic-ai\claude-code\cli.js""#
                )
            )
            .as_deref(),
            Some("claude")
        );
        assert_eq!(
            display_name_windows(r"C:\Program Files\nodejs\node.exe", Some(r#"node.exe C:\Users\me\app\server.js"#)).as_deref(),
            Some("node")
        );
    }

    #[test]
    fn windows_foreground_is_the_shells_program_not_its_helpers() {
        use std::collections::HashMap;
        let tree = |edges: &[(u32, u32, &str)]| {
            let mut m: HashMap<u32, Vec<(u32, String)>> = HashMap::new();
            for &(parent, pid, name) in edges {
                m.entry(parent).or_default().push((pid, name.to_string()));
            }
            m
        };
        // Creation time grows with the PID.
        let created = |pid: u32| u64::from(pid);

        // Idle shell next to its console host.
        assert_eq!(pick_foreground(1, &tree(&[(1, 2, "conhost.exe")]), created), 1);
        assert_eq!(pick_foreground(1, &tree(&[]), created), 1);

        // opencode (node shim → native binary) runs git, rg and a language
        // server: the tab stays on the shim, which names the agent (#459).
        let opencode = tree(&[
            (1, 2, "conhost.exe"),
            (1, 10, "node.exe"),
            (10, 11, "opencode.exe"),
            (11, 20, "git.exe"),
            (11, 21, "rg.exe"),
            (21, 22, "conhost.exe"),
        ]);
        assert_eq!(pick_foreground(1, &opencode, created), 10);

        // nvim's language servers don't take over either.
        let nvim = tree(&[(1, 10, "nvim.exe"), (10, 11, "rust-analyzer.exe"), (11, 12, "rust-analyzer-proc-macro-srv.exe")]);
        assert_eq!(pick_foreground(1, &nvim, created), 10);

        // `cmd /c` wrappers and nested shells are followed to their one child.
        let shim = tree(&[(1, 10, "cmd.exe"), (10, 11, "conhost.exe"), (10, 12, "lazygit.exe"), (12, 13, "git.exe")]);
        assert_eq!(pick_foreground(1, &shim, created), 12);
        let nested = tree(&[(1, 10, "pwsh.exe"), (10, 11, "htop.exe")]);
        assert_eq!(pick_foreground(1, &nested, created), 11);
        // …but a shell running several things is what's in front.
        let busy = tree(&[(1, 10, "cmd.exe"), (10, 11, "make.exe"), (10, 12, "cc.exe")]);
        assert_eq!(pick_foreground(1, &busy, created), 10);

        // Among the shell's own children the newest wins.
        let two = tree(&[(1, 10, "old.exe"), (1, 11, "new.exe")]);
        assert_eq!(pick_foreground(1, &two, created), 11);
        assert_eq!(pick_foreground(1, &two, |pid| u64::from(100 - pid)), 10);

        // A cycle from PID reuse ends.
        let cycle = tree(&[(1, 10, "cmd.exe"), (10, 11, "cmd.exe"), (11, 10, "cmd.exe")]);
        let _ = pick_foreground(1, &cycle, created);
    }

    #[cfg(windows)]
    #[test]
    fn windows_reads_own_cmdline_without_vm_read() {
        let args = Process(std::process::id()).args().expect("current process command line");
        assert!(!args.is_empty());
    }

    #[test]
    fn watch_reports_changes_after_a_poke() {
        let current = Arc::new(Mutex::new(Some("zsh".to_string())));
        let (tx, rx) = flume::unbounded();
        let probe = {
            let c = current.clone();
            move || c.lock().unwrap().clone()
        };
        let watch = ForegroundWatch::spawn("fg-test".into(), probe, move |n| tx.send(n).unwrap()).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap().as_deref(), Some("zsh"));
        *current.lock().unwrap() = Some("vim".into());
        // Nothing happens without a poke.
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        watch.poke();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap().as_deref(), Some("vim"));
        // No change, no report.
        watch.poke();
        assert!(rx.recv_timeout(Duration::from_millis(700)).is_err());
        drop(watch);
    }
}
