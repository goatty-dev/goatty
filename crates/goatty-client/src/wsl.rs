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

/// Wire preamble sent by the Windows `AF_HYPERV` client before the protocol
/// `Hello` handshake, followed by [`VSOCK_TOKEN_LEN`] random auth bytes.
pub const VSOCK_MAGIC: &[u8; 16] = b"GOATTY-VSOCK-V1\0";

/// Length in bytes of the per-daemon random auth token for `AF_VSOCK`.
pub const VSOCK_TOKEN_LEN: usize = 32;

/// Total byte length of the `AF_VSOCK` auth header (`VSOCK_MAGIC` + token).
pub const VSOCK_HEADER_LEN: usize = VSOCK_MAGIC.len() + VSOCK_TOKEN_LEN;

/// An ephemeral `AF_VSOCK` endpoint published by `goattyd` inside WSL2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VsockEndpoint {
    pub port: u32,
    pub token: [u8; VSOCK_TOKEN_LEN],
}

impl VsockEndpoint {
    /// Build the 48-byte auth header sent at the start of an `AF_HYPERV` stream.
    pub fn auth_header(&self) -> [u8; VSOCK_HEADER_LEN] {
        let mut buf = [0u8; VSOCK_HEADER_LEN];
        buf[..VSOCK_MAGIC.len()].copy_from_slice(VSOCK_MAGIC);
        buf[VSOCK_MAGIC.len()..].copy_from_slice(&self.token);
        buf
    }

    /// Format as `<port> <64-hex-token>` for the private `.vsock` file.
    pub fn to_file_line(&self) -> String {
        format!("{} {}", self.port, hex_encode(&self.token))
    }

    /// Parse `<port> <64-hex-token>` from the private `.vsock` file.
    pub fn parse_file_line(line: &str) -> Option<Self> {
        let mut parts = line.split_whitespace();
        let port: u32 = parts.next()?.parse().ok()?;
        let token = hex_decode_32(parts.next()?)?;
        (port != 0 && parts.next().is_none()).then_some(Self { port, token })
    }
}

/// Format the ready line printed by `goattyd wsl-keep`.
///
/// Backward-compatible with older clients: always starts with [`KEEP_READY`].
pub fn format_keep_ready(vsock: Option<&VsockEndpoint>) -> String {
    match vsock {
        Some(v) => format!("{KEEP_READY} vsock={} token={}", v.port, hex_encode(&v.token)),
        None => KEEP_READY.to_string(),
    }
}

/// Parse the ready line from `goattyd wsl-keep`.
///
/// Returns `None` if the line does not start with [`KEEP_READY`], `Some(None)`
/// if the daemon is up without an `AF_VSOCK` listener (WSL 1 or older
/// `goattyd`), or `Some(Some(ep))` with the parsed `AF_VSOCK` endpoint.
pub fn parse_keep_ready(line: &str) -> Option<Option<VsockEndpoint>> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix(KEEP_READY)?;
    if rest.is_empty() {
        return Some(None);
    }
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut port: Option<u32> = None;
    let mut token: Option<[u8; VSOCK_TOKEN_LEN]> = None;
    for part in rest.split_whitespace() {
        if let Some(v) = part.strip_prefix("vsock=") {
            port = v.parse::<u32>().ok().filter(|&p| p != 0);
        } else if let Some(v) = part.strip_prefix("token=") {
            token = hex_decode_32(v);
        }
    }
    Some(port.zip(token).map(|(port, token)| VsockEndpoint { port, token }))
}

/// Constant-time comparison of two equal-length byte slices.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode_32(s: &str) -> Option<[u8; VSOCK_TOKEN_LEN]> {
    if s.len() != VSOCK_TOKEN_LEN * 2 {
        return None;
    }
    let mut out = [0u8; VSOCK_TOKEN_LEN];
    let (pairs, _) = s.as_bytes().as_chunks::<2>();
    for (slot, &[hi, lo]) in out.iter_mut().zip(pairs) {
        *slot = (hex_nibble(hi)? << 4) | hex_nibble(lo)?;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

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
///
/// Returns the daemon's `AF_VSOCK` endpoint when the keeper advertised one.
pub fn keep(target: &SshTarget, timeout: std::time::Duration) -> Option<VsockEndpoint> {
    let mut c = command(target, &keep_script(target.remote_daemon.as_deref()));
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let child = spawn_detached(c);
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            log::warn!("couldn't start goattyd's keeper in WSL {}: {e:#}", target.host);
            return None;
        }
    };
    let stdout = child.stdout.take()?;
    let (tx, rx) = flume::bounded(1);
    let _ = std::thread::Builder::new().name("wsl-keep".into()).spawn(move || {
        use std::io::BufRead;
        let mut line = String::new();
        let _ = std::io::BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let vsock = match rx.recv_timeout(timeout) {
        Ok(line) => match parse_keep_ready(&line) {
            Some(ep) => {
                log::info!("goattyd runs in WSL {} and keeps it running", target.host);
                ep
            }
            None => {
                log::info!("no goattyd to keep WSL {} running with (yet)", target.host);
                None
            }
        },
        Err(_) => {
            log::warn!("goattyd's keeper in WSL {} didn't answer within {}s", target.host, timeout.as_secs());
            None
        }
    };
    // Not waited for: it runs on after goatty exits.
    drop(child);
    vsock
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

/// GUID layout matching Windows `GUID` (`SOCKADDR_HV` vm/service IDs).
#[cfg_attr(not(windows), allow(dead_code))]
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

/// Parse a canonical GUID string (`xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`,
/// with optional surrounding braces `{…}`).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn parse_guid(s: &str) -> Option<Guid> {
    let s = s.trim().strip_prefix('{').and_then(|s| s.strip_suffix('}')).unwrap_or(s.trim());
    let mut parts = s.split('-');
    let p1 = parts.next()?;
    let p2 = parts.next()?;
    let p3 = parts.next()?;
    let p4 = parts.next()?;
    let p5 = parts.next()?;
    if parts.next().is_some() || p1.len() != 8 || p2.len() != 4 || p3.len() != 4 || p4.len() != 4 || p5.len() != 12 {
        return None;
    }
    let data1 = u32::from_str_radix(p1, 16).ok()?;
    let data2 = u16::from_str_radix(p2, 16).ok()?;
    let data3 = u16::from_str_radix(p3, 16).ok()?;
    let mut data4 = [0u8; 8];
    let p4_bytes = p4.as_bytes();
    for i in 0..2 {
        data4[i] = (hex_nibble(p4_bytes[i * 2])? << 4) | hex_nibble(p4_bytes[i * 2 + 1])?;
    }
    let p5_bytes = p5.as_bytes();
    for i in 0..6 {
        data4[2 + i] = (hex_nibble(p5_bytes[i * 2])? << 4) | hex_nibble(p5_bytes[i * 2 + 1])?;
    }
    Some(Guid { data1, data2, data3, data4 })
}

/// Microsoft's `HV_GUID_VSOCK_TEMPLATE`: `{<port>-facb-11e6-bd58-64006a7986d3}`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const fn vsock_service_id(port: u32) -> Guid {
    Guid { data1: port, data2: 0xfacb, data3: 0x11e6, data4: [0xbd, 0x58, 0x64, 0x00, 0x6a, 0x79, 0x86, 0xd3] }
}

/// Direct `AF_HYPERV` ↔ `AF_VSOCK` transport to a WSL2 utility VM (#574).
///
/// Works without administrator privileges by reading the running WSL2 utility
/// VM GUID from `HKLM\…\HostComputeService\VolatileStore\ComputeSystem` and
/// connecting via Winsock `AF_HYPERV` directly to `goattyd`'s ephemeral
/// `AF_VSOCK` listener, authenticated with the per-daemon 32-byte token.
#[cfg(windows)]
pub(crate) mod hyperv {
    use std::io::{self, BufReader, Read, Write};
    use std::sync::{Arc, OnceLock};

    use anyhow::{Result, bail};
    use parking_lot::Mutex;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::Networking::WinSock::{
        INVALID_SOCKET, SD_BOTH, SOCK_STREAM, SOCKET, SOCKET_ERROR, WSADATA, WSAGetLastError, WSAStartup, closesocket, connect, recv, send,
        shutdown, socket,
    };
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW};

    use super::{Guid, VsockEndpoint, parse_guid, reg_dword, vsock_service_id, wide};
    use crate::transport::{CloseHandle, Closer, StderrTail, Transport};

    const AF_HYPERV: i32 = 34;
    const HV_PROTOCOL_RAW: i32 = 1;

    #[repr(C)]
    struct SockaddrHv {
        family: u16,
        reserved: u16,
        vm_id: Guid,
        service_id: Guid,
    }

    /// Reference-counted `AF_HYPERV` socket shared by reader, writer, and closer.
    /// `shutdown` unblocks peer I/O without closing the handle; `closesocket`
    /// runs only when the final `Arc` drops so no handle-reuse race is possible.
    pub(crate) struct HvSocket {
        raw: SOCKET,
    }

    impl HvSocket {
        pub(crate) fn shutdown(&self) {
            // SAFETY: `self.raw` is a live Winsock socket owned by this `Arc`.
            unsafe {
                shutdown(self.raw, SD_BOTH);
            }
        }
    }

    impl Drop for HvSocket {
        fn drop(&mut self) {
            // SAFETY: no other handle to `self.raw` remains once this `Arc` drops.
            unsafe {
                closesocket(self.raw);
            }
        }
    }

    struct HvReader(Arc<HvSocket>);
    struct HvWriter(Arc<HvSocket>);

    impl Read for HvReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let len = buf.len().min(i32::MAX as usize) as i32;
            // SAFETY: `buf` is writable for `len` bytes and `self.0.raw` is valid.
            let n = unsafe { recv(self.0.raw, buf.as_mut_ptr(), len, 0) };
            if n < 0 {
                // SAFETY: `WSAGetLastError` has no preconditions after `WSAStartup`.
                Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }))
            } else {
                Ok(n as usize)
            }
        }
    }

    impl Write for HvWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let len = buf.len().min(i32::MAX as usize) as i32;
            // SAFETY: `buf` is readable for `len` bytes and `self.0.raw` is valid.
            let n = unsafe { send(self.0.raw, buf.as_ptr(), len, 0) };
            if n < 0 {
                // SAFETY: `WSAGetLastError` has no preconditions after `WSAStartup`.
                Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }))
            } else {
                Ok(n as usize)
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn ensure_winsock() -> Result<()> {
        static INIT: OnceLock<Result<(), i32>> = OnceLock::new();
        let res = INIT.get_or_init(|| {
            let mut data: WSADATA = unsafe {
                // SAFETY: `WSADATA` is a plain C struct; zero-init is valid before `WSAStartup`.
                std::mem::zeroed()
            };
            // SAFETY: `data` is a valid out pointer for `WSAStartup(2.2)`.
            let rc = unsafe { WSAStartup(0x0202, &mut data) };
            if rc == 0 { Ok(()) } else { Err(rc) }
        });
        match res {
            Ok(()) => Ok(()),
            Err(rc) => bail!("WSAStartup failed (error {rc})"),
        }
    }

    /// Running WSL2 utility VM GUIDs from HCS's volatile registry store
    /// (`ComputeSystemType == 2`). Readable without administrator rights.
    fn wsl2_vm_ids() -> Vec<Guid> {
        const HCS_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\HostComputeService\VolatileStore\ComputeSystem";
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: `HCS_KEY` is NUL-terminated and `key` is a valid out pointer.
        if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(HCS_KEY).as_ptr(), 0, KEY_READ, &mut key) } != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut ids = Vec::new();
        for i in 0.. {
            let mut name = [0u16; 128];
            let mut len = name.len() as u32;
            // SAFETY: `name` is writable for `len` u16s; optional out pointers are null.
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
            let sub = String::from_utf16_lossy(&name[..len as usize]);
            // ComputeSystemType == 2 marks a Hyper-V utility VM (WSL2).
            if reg_dword(key, &sub, "ComputeSystemType") == Some(2)
                && let Some(guid) = parse_guid(&sub)
            {
                ids.push(guid);
            }
        }
        // SAFETY: `key` was opened above and is closed once.
        unsafe { RegCloseKey(key) };
        ids
    }

    /// Connect directly to `ep` over `AF_HYPERV`, send the 48-byte auth header,
    /// and return a ready [`Transport`].
    pub(crate) fn connect_vsock(ep: &VsockEndpoint) -> Result<Transport> {
        ensure_winsock()?;
        let vms = wsl2_vm_ids();
        if vms.is_empty() {
            bail!("no running WSL2 utility VM found in HCS registry");
        }
        let service_id = vsock_service_id(ep.port);
        let mut last_err = None;
        for vm_id in vms {
            // SAFETY: Winsock was initialized by `ensure_winsock`.
            let raw = unsafe { socket(AF_HYPERV, SOCK_STREAM, HV_PROTOCOL_RAW) };
            if raw == INVALID_SOCKET {
                // SAFETY: `WSAGetLastError` has no preconditions after `WSAStartup`.
                last_err = Some(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
                continue;
            }
            let sock = Arc::new(HvSocket { raw });
            let addr = SockaddrHv { family: AF_HYPERV as u16, reserved: 0, vm_id, service_id };
            // SAFETY: `addr` is a `#[repr(C)]` `SOCKADDR_HV` whose exact byte size is passed.
            let rc = unsafe { connect(sock.raw, (&raw const addr).cast(), std::mem::size_of::<SockaddrHv>() as i32) };
            if rc == SOCKET_ERROR {
                // SAFETY: `WSAGetLastError` has no preconditions after `WSAStartup`.
                last_err = Some(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
                continue;
            }
            let mut writer = HvWriter(sock.clone());
            if let Err(e) = writer.write_all(&ep.auth_header()) {
                last_err = Some(e);
                continue;
            }
            return Ok(Transport {
                reader: BufReader::with_capacity(256 << 10, Box::new(HvReader(sock.clone()))),
                writer: Box::new(writer),
                closer: Closer(Arc::new(Mutex::new(Some(CloseHandle::HvSocket(sock))))),
                stderr: StderrTail::default(),
            });
        }
        match last_err {
            Some(e) => bail!("AF_HYPERV connect to vsock port {} failed: {e}", ep.port),
            None => bail!("AF_HYPERV connect to vsock port {} failed", ep.port),
        }
    }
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

    #[test]
    fn keep_ready_and_vsock_file_roundtrip() {
        assert_eq!(parse_keep_ready("goatty-wsl: up\n"), Some(None));
        assert_eq!(parse_keep_ready("something else"), None);
        assert_eq!(parse_keep_ready("goatty-wsl: upx"), None);

        let ep = VsockEndpoint { port: 41234, token: [0xab; VSOCK_TOKEN_LEN] };
        let line = format_keep_ready(Some(&ep));
        assert!(line.starts_with(KEEP_READY));
        assert_eq!(parse_keep_ready(&line), Some(Some(ep.clone())));
        assert_eq!(VsockEndpoint::parse_file_line(&ep.to_file_line()), Some(ep.clone()));
        assert_eq!(VsockEndpoint::parse_file_line("0 aabb"), None);

        // Invalid token length degrades gracefully to `Some(None)` (fallback to stdio).
        assert_eq!(parse_keep_ready("goatty-wsl: up vsock=41234 token=deadbeef"), Some(None));
        assert_eq!(parse_keep_ready("goatty-wsl: up vsock=0 token=deadbeef"), Some(None));
    }

    #[test]
    fn constant_time_eq_checks_bytes() {
        assert!(constant_time_eq(b"hello", b"hello"));
        assert!(!constant_time_eq(b"hello", b"hellx"));
        assert!(!constant_time_eq(b"hello", b"hell"));
    }

    #[test]
    fn parse_guid_handles_braced_and_plain() {
        let g = parse_guid("{12345678-9abc-def0-1122-334455667788}").unwrap();
        assert_eq!(g.data1, 0x12345678);
        assert_eq!(g.data2, 0x9abc);
        assert_eq!(g.data3, 0xdef0);
        assert_eq!(g.data4, [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
        assert_eq!(parse_guid("12345678-9ABC-DEF0-1122-334455667788"), Some(g));
        assert_eq!(parse_guid("not-a-guid"), None);
    }
}
