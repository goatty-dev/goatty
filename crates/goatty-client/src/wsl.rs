//! WSL distributions of this Windows computer as goattyd hosts (#452).
//!
//! A distribution is reached like an SSH host ([`SshTarget::wsl`]): every
//! command goatty runs there (the connect script, the install, a restart)
//! goes through `wsl.exe -d <distro> --cd ~ --exec sh -c <command>` instead of
//! `ssh host <command>`, so finding, installing and updating goattyd work
//! the same way, in the same place (`~/.local/share/goatty/bin`).
//!
//! **Keeping the distribution running.** WSL stops a distribution a few
//! seconds after the last `wsl.exe` attached to it exits, and with it every
//! process inside: a goattyd started by the connect script's `goattyd proxy`
//! would end with the window. Processes started from inside through interop
//! (`wsl.exe` run from Linux) don't help, as Windows ends them with the
//! `wsl.exe` session they came from. So before connecting, [`keep`] starts
//! `goattyd wsl-keep` in a `wsl.exe` of its own, detached from goatty in a
//! hidden console (it outlives the window, like the local goattyd does). It
//! starts the daemon when none runs, says so on stdout, and stays as long as
//! the daemon serves its socket, so the distribution stays up exactly while goattyd does. One
//! keeper per distribution: a second one finds the first and leaves.
//!
//! The distributions come from the registry key WSL keeps them under
//! (`HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss`), as Windows
//! Terminal reads them, without starting WSL.

use std::path::PathBuf;

use crate::transport::{SshTarget, Via};

/// What `goattyd wsl-keep` prints once a daemon serves the socket.
pub const KEEP_READY: &str = "goatty-wsl: up";

/// A WSL distribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Distro {
    /// Its name, as `wsl.exe -d` takes it.
    pub name: String,
    /// The one `wsl.exe` starts without `-d`.
    pub default: bool,
    /// WSL 1 or 2.
    pub version: u32,
}

/// `wsl.exe`: the one in `%SystemRoot%\System32` when it's there (an
/// inbox or Store WSL puts it there), else from `PATH`.
pub fn program() -> String {
    if let Some(root) = std::env::var_os("SystemRoot").filter(|r| !r.is_empty()) {
        let inbox = PathBuf::from(root).join(r"System32\wsl.exe");
        if inbox.is_file() {
            return inbox.to_string_lossy().into_owned();
        }
    }
    "wsl.exe".into()
}

/// Distributions goatty doesn't offer: Docker Desktop's own, which have no
/// shell for the user.
fn hidden(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("docker-desktop")
}

/// This computer's WSL distributions, the default one first, then by name.
/// Empty when WSL isn't installed (and on other systems).
pub fn distros() -> Vec<Distro> {
    let mut found = registered();
    found.retain(|d| !hidden(&d.name));
    found.sort_by(|a, b| b.default.cmp(&a.default).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    found
}

#[cfg(not(windows))]
fn registered() -> Vec<Distro> {
    Vec::new()
}

#[cfg(windows)]
fn registered() -> Vec<Distro> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW};

    const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: the subkey is NUL-terminated and `key` is a valid out pointer.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(LXSS).as_ptr(), 0, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return Vec::new();
    }
    let default = reg_string(key, "", "DefaultDistribution");
    let mut found = Vec::new();
    for i in 0.. {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: `name` is writable for `len` u16s; the other out pointers may be null.
        let rc = unsafe {
            RegEnumKeyExW(
                key,
                i,
                name.as_mut_ptr(),
                &mut len,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            break;
        }
        let id = String::from_utf16_lossy(&name[..len as usize]);
        let Some(distro) = reg_string(key, &id, "DistributionName").filter(|n| !n.is_empty()) else { continue };
        // State 1: installed (not being installed or removed).
        if reg_dword(key, &id, "State").is_some_and(|s| s != 1) {
            continue;
        }
        let version = reg_dword(key, &id, "Version").unwrap_or(2);
        found.push(Distro { name: distro, default: default.as_deref().is_some_and(|d| d.eq_ignore_ascii_case(&id)), version });
    }
    // SAFETY: `key` was opened above and is closed once.
    unsafe { RegCloseKey(key) };
    found
}

#[cfg(windows)]
fn reg_string(key: windows_sys::Win32::System::Registry::HKEY, subkey: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    let (subkey, value) = (wide(subkey), wide(value));
    let mut buf = vec![0u16; 512];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: the names are NUL-terminated, `buf` is writable for `size` bytes.
    let rc = unsafe {
        RegGetValueW(key, subkey.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let len = (size as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]);
    Some(s.trim_end_matches('\0').to_string())
}

#[cfg(windows)]
fn reg_dword(key: windows_sys::Win32::System::Registry::HKEY, subkey: &str, value: &str) -> Option<u32> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_DWORD, RegGetValueW};
    let (subkey, value) = (wide(subkey), wide(value));
    let mut out = 0u32;
    let mut size = 4u32;
    // SAFETY: the names are NUL-terminated, `out` is writable for 4 bytes.
    let rc = unsafe {
        RegGetValueW(key, subkey.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut out).cast(), &mut size)
    };
    (rc == ERROR_SUCCESS).then_some(out)
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The shell snippet that runs `goattyd wsl-keep` in the distribution: the
/// goattyd the connect script would use ([`crate::remote::daemon_candidates`]).
/// Nothing found, or a goattyd too old to keep: it ends without a word, and
/// connecting goes on as for any host.
pub(crate) fn keep_script(remote_daemon: Option<&str>) -> String {
    format!(
        "for d in {}; do if command -v \"$d\" >/dev/null 2>&1; then exec \"$d\" wsl-keep; fi; done; exit 127",
        crate::remote::daemon_candidates(remote_daemon)
    )
}

/// `wsl.exe -d <distro> --cd ~ --exec sh -c <remote>` for [`SshTarget::command_with`].
pub(crate) fn command(target: &SshTarget, remote: &str) -> std::process::Command {
    debug_assert_eq!(target.via, Via::Wsl);
    let mut c = std::process::Command::new(&target.program);
    c.args(["-d", &target.host, "--cd", "~", "--exec", "sh", "-c", remote]);
    // wsl.exe's own messages (no such distribution, WSL not installed) in
    // UTF-8 rather than UTF-16, so they read in error reports.
    c.env("WSL_UTF8", "1");
    goatty_proto::process::hide_console(&mut c);
    c
}

/// Make sure goattyd runs in the distribution and keeps it running (see the
/// module docs). Blocks until the keeper says the daemon is up, at most
/// `timeout` (a distribution that was stopped takes a few seconds to
/// start). Failing is not fatal: the connect script starts a daemon itself,
/// which then lasts as long as goatty's link to it.
pub fn keep(target: &SshTarget, timeout: std::time::Duration) {
    let mut c = command(target, &keep_script(target.remote_daemon.as_deref()));
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let child = spawn_detached(c);
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            log::warn!("couldn't start goattyd's keeper in WSL {}: {e:#}", target.host);
            return;
        }
    };
    let Some(stdout) = child.stdout.take() else { return };
    let (tx, rx) = flume::bounded(1);
    let _ = std::thread::Builder::new().name("wsl-keep".into()).spawn(move || {
        use std::io::BufRead;
        let mut line = String::new();
        let _ = std::io::BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    match rx.recv_timeout(timeout) {
        Ok(line) if line.trim() == KEEP_READY => log::info!("goattyd runs in WSL {} and keeps it running", target.host),
        Ok(_) => log::info!("no goattyd to keep WSL {} running with (yet)", target.host),
        Err(_) => log::warn!("goattyd's keeper in WSL {} didn't answer within {}s", target.host, timeout.as_secs()),
    }
    // Not waited for: it runs on after goatty exits.
    drop(child);
}

/// Start `c` so that it outlives this process: in a hidden console of its
/// own, in a process group and (where the job allows it) outside the job
/// goatty runs in.
///
/// Not `DETACHED_PROCESS` as `spawn_daemon` uses for goattyd: `wsl.exe`
/// started without a console opens a visible one, which stayed on screen as
/// long as the keeper ran (#491). `CREATE_NO_WINDOW` gives it a console
/// nobody sees, and one of its own rather than goatty's, so closing the
/// terminal goatty was started from doesn't end it either. (Win32 ignores
/// `CREATE_NO_WINDOW` next to `DETACHED_PROCESS`, so it can't be both.)
fn spawn_detached(mut c: std::process::Command) -> std::io::Result<std::process::Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
        c.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        if let Ok(child) = c.spawn() {
            return Ok(child);
        }
        c.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    c.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_desktop_is_not_offered() {
        assert!(hidden("docker-desktop") && hidden("docker-desktop-data"));
        assert!(!hidden("Ubuntu") && !hidden("Debian"));
    }

    #[test]
    fn keep_script_runs_the_connect_scripts_goattyd() {
        let s = keep_script(None);
        assert!(s.contains(&crate::remote::binary_name()) && s.contains("exec \"$d\" wsl-keep"), "{s}");
        assert!(keep_script(Some("/opt/goatty d")).starts_with("for d in '/opt/goatty d'; do"));
    }

    #[test]
    fn commands_run_in_the_distribution_with_sh() {
        let t = SshTarget::wsl("Ubuntu 24.04");
        let c = command(&t, "echo hi");
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["-d", "Ubuntu 24.04", "--cd", "~", "--exec", "sh", "-c", "echo hi"]);
    }
}
