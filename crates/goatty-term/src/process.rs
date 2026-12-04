//! Which program runs in the foreground of a PTY: the shell while it waits
//! at the prompt, `nvim` while that runs. Tabs show it (title fallback and
//! icon), `goattyd list` reports it.
//!
//! On Unix, the foreground process group comes from the PTY (`tcgetpgrp`), the
//! name from `/proc` on Linux, libproc and `KERN_PROCARGS2` on macOS, and
//! `kinfo_proc` plus `KERN_PROC_ARGS` (sysctl) on FreeBSD, DragonFly, NetBSD
//! and OpenBSD. On Windows, we walk the
//! session shell's Win32 process tree (`CreateToolhelp32Snapshot` +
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

/// The name to show for process `pid`, if it can be found.
pub fn process_name(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok();
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        display_name(comm.as_deref().unwrap_or("").trim_end_matches('\n'), &cmdline)
    }
    // macOS: the kernel's name (`proc_name`, up to 32 bytes), and the
    // arguments (`KERN_PROCARGS2`) for a coding agent under a runtime.
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; 64];
        // SAFETY: `buf` is valid for writes of the size passed.
        let n = unsafe { libc::proc_name(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
        let cmdline = procargs(pid).map(|(args, _)| args.join("\0")).unwrap_or_default();
        display_name(&String::from_utf8_lossy(&buf[..(n.max(0) as usize).min(buf.len())]), cmdline.as_bytes())
    }
    // The BSDs: the kernel's name from `kinfo_proc`, the arguments from
    // `KERN_PROC_ARGS`.
    #[cfg(any(target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    {
        let cmdline = bsd::args(pid).map(|args| args.join("\0")).unwrap_or_default();
        display_name(&bsd::comm(pid).unwrap_or_default(), cmdline.as_bytes())
    }
    #[cfg(windows)]
    {
        windows_impl::process_name(pid)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        windows,
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "netbsd",
        target_os = "openbsd"
    )))]
    {
        let _ = pid;
        None
    }
}

/// The working directory of process `pid` (`/proc/<pid>/cwd`; libproc on
/// macOS; `KERN_PROC_CWD` on the BSDs; `None` on Windows where goatty relies
/// on OSC 7).
pub fn cwd(pid: u32) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: `info` is plain data valid for writes of the size passed.
        let info = unsafe {
            let mut info: libc::proc_vnodepathinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as i32;
            if libc::proc_pidinfo(pid as i32, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut info).cast(), size) != size {
                return None;
            }
            info
        };
        // SAFETY: vip_path is a NUL-terminated C string of MAXPATHLEN bytes.
        let path = unsafe { std::ffi::CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
        use std::os::unix::ffi::OsStrExt;
        let path = std::path::Path::new(std::ffi::OsStr::from_bytes(path.to_bytes()));
        (!path.as_os_str().is_empty()).then(|| path.to_path_buf())
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
    #[cfg(any(target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    {
        bsd::cwd(pid)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "netbsd",
        target_os = "openbsd"
    )))]
    {
        let _ = pid;
        None
    }
}

/// What a process looks like from outside, for telling which program runs
/// and how to start it again (`goattyd`'s session resurrection, #344).
/// Each read is a few small `/proc` files on Linux, libproc or sysctl calls on
/// macOS and the BSDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process(pub u32);

impl Process {
    /// The name [`process_name`] shows for it.
    pub fn name(self) -> Option<String> {
        process_name(self.0)
    }

    /// Its arguments, `argv[0]` first (Linux, macOS, the BSDs, Windows).
    pub fn args(self) -> Option<Vec<String>> {
        #[cfg(target_os = "linux")]
        {
            let raw = std::fs::read(format!("/proc/{}/cmdline", self.0)).ok()?;
            let raw = raw.strip_suffix(&[0]).unwrap_or(&raw);
            (!raw.is_empty()).then(|| raw.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
        }
        #[cfg(target_os = "macos")]
        {
            procargs(self.0).map(|(args, _)| args).filter(|a| !a.is_empty())
        }
        #[cfg(any(target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        {
            bsd::args(self.0).filter(|a| !a.is_empty())
        }
        #[cfg(windows)]
        {
            windows_impl::read_cmdline(self.0).map(|c| split_windows_cmdline(&c)).filter(|a| !a.is_empty())
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "macos",
            windows,
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "netbsd",
            target_os = "openbsd"
        )))]
        None
    }

    /// One of its environment variables as it started (Linux, macOS, FreeBSD,
    /// NetBSD, OpenBSD).
    pub fn env(self, name: &str) -> Option<String> {
        let find = |kv: &[u8]| {
            let rest = kv.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
            Some(String::from_utf8_lossy(rest).into_owned())
        };
        #[cfg(target_os = "linux")]
        {
            let raw = std::fs::read(format!("/proc/{}/environ", self.0)).ok()?;
            raw.split(|&b| b == 0).find_map(find)
        }
        #[cfg(target_os = "macos")]
        {
            procargs(self.0)?.1.iter().find_map(|kv| find(kv.as_bytes()))
        }
        #[cfg(any(target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        {
            bsd::env(self.0)?.iter().find_map(|kv| find(kv.as_bytes()))
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "netbsd",
            target_os = "openbsd"
        )))]
        {
            let _ = find;
            None
        }
    }

    /// The process and its descendants, parents first, at most `max` (Linux:
    /// `/proc/<pid>/task/<tid>/children`; macOS: `proc_listchildpids`).
    pub fn tree(self, max: usize) -> Vec<Process> {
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

    /// The files it has open, at most `max` (Linux: `/proc/<pid>/fd`; macOS:
    /// libproc's vnode descriptors).
    pub fn open_files(self, max: usize) -> Vec<std::path::PathBuf> {
        #[cfg(target_os = "linux")]
        {
            let Ok(fds) = std::fs::read_dir(format!("/proc/{}/fd", self.0)) else { return Vec::new() };
            fds.flatten().take(max).filter_map(|fd| std::fs::read_link(fd.path()).ok()).filter(|p| p.is_absolute()).collect()
        }
        #[cfg(target_os = "macos")]
        {
            macos_open_files(self.0, max)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = max;
            Vec::new()
        }
    }
}

/// The direct children of `pid` (none where the platform can't say cheaply).
fn children(pid: u32) -> Vec<u32> {
    #[cfg(target_os = "linux")]
    {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
        tasks
            .flatten()
            .filter_map(|task| std::fs::read_to_string(task.path().join("children")).ok())
            .flat_map(|c| c.split_whitespace().filter_map(|c| c.parse().ok()).collect::<Vec<u32>>())
            .collect()
    }
    #[cfg(target_os = "macos")]
    {
        let mut buf = vec![0 as libc::pid_t; 256];
        let bytes = (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: `buf` is valid for writes of `bytes` bytes.
        let n = unsafe { libc::proc_listchildpids(pid as libc::pid_t, buf.as_mut_ptr().cast(), bytes) };
        // Older libproc returned bytes, newer a count; the buffer starts
        // zeroed, so taking up to the count and dropping zeros covers both.
        buf.truncate(usize::try_from(n).unwrap_or(0).min(buf.len()));
        buf.into_iter().filter_map(|p| u32::try_from(p).ok()).filter(|&p| p > 0).collect()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        Vec::new()
    }
}

/// Paths of `pid`'s open vnode descriptors (files, not sockets or pipes), at
/// most `max` descriptors looked at.
#[cfg(target_os = "macos")]
fn macos_open_files(pid: u32, max: usize) -> Vec<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    /// `PROC_PIDFDVNODEPATHINFO` and its result, from `<sys/proc_info.h>`
    /// (not in the libc crate).
    const PROC_PIDFDVNODEPATHINFO: libc::c_int = 2;
    #[repr(C)]
    struct ProcFileInfo {
        fi_openflags: u32,
        fi_status: u32,
        fi_offset: libc::off_t,
        fi_type: i32,
        fi_guardflags: u32,
    }
    #[repr(C)]
    struct VnodeFdInfoWithPath {
        pfi: ProcFileInfo,
        pvip: libc::vnode_info_path,
    }

    let pid = pid as libc::c_int;
    let entry = std::mem::size_of::<libc::proc_fdinfo>();
    // SAFETY: a null buffer asks for the size needed.
    let need = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    let Ok(need) = usize::try_from(need) else { return Vec::new() };
    // A little room for descriptors opened in between.
    // SAFETY: `proc_fdinfo` is plain data; all zeros is a valid value.
    let mut fds: Vec<libc::proc_fdinfo> = vec![unsafe { std::mem::zeroed() }; need / entry + 16];
    // SAFETY: `fds` is valid for writes of the size passed.
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), (fds.len() * entry) as libc::c_int) };
    fds.truncate(usize::try_from(got).unwrap_or(0) / entry);
    let size = std::mem::size_of::<VnodeFdInfoWithPath>() as libc::c_int;
    fds.iter()
        .take(max)
        .filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_VNODE as u32)
        .filter_map(|fd| {
            // SAFETY: plain data; all zeros is a valid value, and `info` is
            // valid for writes of `size` bytes.
            let info = unsafe {
                let mut info: VnodeFdInfoWithPath = std::mem::zeroed();
                if libc::proc_pidfdinfo(pid, fd.proc_fd, PROC_PIDFDVNODEPATHINFO, (&raw mut info).cast(), size) != size {
                    return None;
                }
                info
            };
            let raw: Vec<u8> = info.pvip.vip_path.iter().flatten().map(|&c| c as u8).take_while(|&b| b != 0).collect();
            let path = std::path::Path::new(std::ffi::OsStr::from_bytes(&raw));
            path.is_absolute().then(|| path.to_path_buf())
        })
        .collect()
}

/// A process's arguments and environment on macOS (`KERN_PROCARGS2`: argc,
/// the executable's path, padding, then argv and envp, NUL-separated).
#[cfg(target_os = "macos")]
fn procargs(pid: u32) -> Option<(Vec<String>, Vec<String>)> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    let mut size: libc::size_t = 0;
    // SAFETY: a null buffer asks for the size needed; `mib` and `size` are valid.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &raw mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` is valid for writes of `size` bytes.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &raw mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    buf.truncate(size);
    parse_procargs(&buf)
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

/// Process details on the BSDs through `sysctl(3)`: the kernel's name from
/// `kinfo_proc` (`kinfo_proc2` on NetBSD), arguments and environment from
/// `KERN_PROC_ARGS`, and the working directory from `KERN_PROC_CWD`. Every
/// read fails quietly (`None`) for a process that is gone or not ours.
#[cfg(any(target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
mod bsd {
    use libc::c_int;
    use std::path::PathBuf;

    /// Read a sysctl value. Asks for the size first where the kernel answers
    /// that, and grows the buffer while it says it's too small.
    fn sysctl(mib: &[c_int]) -> Option<Vec<u8>> {
        let mut size: libc::size_t = 0;
        // SAFETY: a null buffer asks for the size needed; `mib` and `size` are valid.
        let probed =
            unsafe { libc::sysctl(mib.as_ptr(), mib.len() as libc::c_uint, std::ptr::null_mut(), &raw mut size, std::ptr::null_mut(), 0) }
                == 0;
        let mut cap = if probed && size > 0 { size + size / 8 + 64 } else { 4096 };
        loop {
            let mut buf = vec![0u8; cap];
            let mut len = cap;
            // SAFETY: `buf` is valid for writes of `len` bytes.
            let r = unsafe {
                libc::sysctl(mib.as_ptr(), mib.len() as libc::c_uint, buf.as_mut_ptr().cast(), &raw mut len, std::ptr::null_mut(), 0)
            };
            if r == 0 {
                buf.truncate(len);
                return Some(buf);
            }
            if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOMEM) || cap >= 1 << 22 {
                return None;
            }
            cap *= 4;
        }
    }

    /// Read a fixed-size struct, only if the kernel filled all of it (a
    /// shorter answer means a layout the libc crate doesn't describe).
    fn sysctl_struct<T>(mib: &[c_int]) -> Option<T> {
        let size = std::mem::size_of::<T>();
        // SAFETY: the kinfo structs read here are plain C data, for which all
        // zeros is a valid value; `out` is valid for writes of `len` bytes.
        unsafe {
            let mut out: T = std::mem::zeroed();
            let mut len = size;
            let r = libc::sysctl(mib.as_ptr(), mib.len() as libc::c_uint, (&raw mut out).cast(), &raw mut len, std::ptr::null_mut(), 0);
            (r == 0 && len == size).then_some(out)
        }
    }

    /// A fixed C string field (`[c_char; N]`) up to its first NUL.
    fn c_field(chars: &[libc::c_char]) -> String {
        let bytes: Vec<u8> = chars.iter().map(|&c| c as u8).take_while(|&b| b != 0).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// A NUL-terminated path at the start of `buf`.
    fn path(buf: &[u8]) -> Option<PathBuf> {
        use std::os::unix::ffi::OsStrExt;
        let raw = buf.split(|&b| b == 0).next().unwrap_or_default();
        (!raw.is_empty()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(raw)))
    }

    /// The kernel's name for the process (`comm`).
    pub(super) fn comm(pid: u32) -> Option<String> {
        let pid = pid as c_int;
        #[cfg(target_os = "freebsd")]
        let name = c_field(&sysctl_struct::<libc::kinfo_proc>(&[libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid])?.ki_comm);
        #[cfg(target_os = "dragonfly")]
        let name = c_field(&sysctl_struct::<libc::kinfo_proc>(&[libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid])?.kp_comm);
        #[cfg(target_os = "netbsd")]
        let name = {
            let size = std::mem::size_of::<libc::kinfo_proc2>() as c_int;
            c_field(&sysctl_struct::<libc::kinfo_proc2>(&[libc::CTL_KERN, libc::KERN_PROC2, libc::KERN_PROC_PID, pid, size, 1])?.p_comm)
        };
        #[cfg(target_os = "openbsd")]
        let name = {
            let size = std::mem::size_of::<libc::kinfo_proc>() as c_int;
            c_field(&sysctl_struct::<libc::kinfo_proc>(&[libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid, size, 1])?.p_comm)
        };
        (!name.is_empty()).then_some(name)
    }

    /// Its arguments, `argv[0]` first.
    pub(super) fn args(pid: u32) -> Option<Vec<String>> {
        let pid = pid as c_int;
        #[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
        {
            sysctl(&[libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ARGS, pid]).map(|b| super::split_nul(&b))
        }
        #[cfg(target_os = "netbsd")]
        {
            sysctl(&[libc::CTL_KERN, libc::KERN_PROC_ARGS, pid, libc::KERN_PROC_ARGV]).map(|b| super::split_nul(&b))
        }
        #[cfg(target_os = "openbsd")]
        {
            sysctl(&[libc::CTL_KERN, libc::KERN_PROC_ARGS, pid, libc::KERN_PROC_ARGV])
                .map(|b| super::parse_ptr_vector(&b, b.as_ptr() as usize, std::mem::size_of::<usize>()))
        }
    }

    /// Its environment as it started (`KEY=value`; DragonFly has no sysctl
    /// for it).
    pub(super) fn env(pid: u32) -> Option<Vec<String>> {
        let pid = pid as c_int;
        #[cfg(target_os = "freebsd")]
        {
            sysctl(&[libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ENV, pid]).map(|b| super::split_nul(&b))
        }
        #[cfg(target_os = "dragonfly")]
        {
            let _ = pid;
            None
        }
        #[cfg(target_os = "netbsd")]
        {
            sysctl(&[libc::CTL_KERN, libc::KERN_PROC_ARGS, pid, libc::KERN_PROC_ENV]).map(|b| super::split_nul(&b))
        }
        #[cfg(target_os = "openbsd")]
        {
            sysctl(&[libc::CTL_KERN, libc::KERN_PROC_ARGS, pid, libc::KERN_PROC_ENV])
                .map(|b| super::parse_ptr_vector(&b, b.as_ptr() as usize, std::mem::size_of::<usize>()))
        }
    }

    /// Its working directory.
    pub(super) fn cwd(pid: u32) -> Option<PathBuf> {
        let pid = pid as c_int;
        // A `struct kinfo_file` whose `kf_path` is the directory.
        #[cfg(target_os = "freebsd")]
        {
            sysctl(&[libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_CWD, pid])
                .and_then(|b| path(b.get(std::mem::offset_of!(libc::kinfo_file, kf_path)..)?))
        }
        #[cfg(target_os = "dragonfly")]
        {
            sysctl(&[libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_CWD, pid]).and_then(|b| path(&b))
        }
        // NetBSD 10's `KERN_PROC_CWD` (not in the libc crate yet); older
        // releases have only procfs, when it is mounted.
        #[cfg(target_os = "netbsd")]
        {
            const KERN_PROC_CWD: c_int = 6;
            sysctl(&[libc::CTL_KERN, libc::KERN_PROC_ARGS, pid, KERN_PROC_CWD])
                .and_then(|b| path(&b))
                .or_else(|| std::fs::read_link(format!("/proc/{pid}/cwd")).ok())
        }
        #[cfg(target_os = "openbsd")]
        {
            sysctl(&[libc::CTL_KERN, libc::KERN_PROC_CWD, pid]).and_then(|b| path(&b))
        }
    }
}

/// NUL-separated strings (`KERN_PROC_ARGS` on FreeBSD, DragonFly and NetBSD),
/// without the empty one a trailing NUL leaves.
#[cfg(any(target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", test))]
fn split_nul(buf: &[u8]) -> Vec<String> {
    let buf = buf.strip_suffix(&[0]).unwrap_or(buf);
    if buf.is_empty() {
        return Vec::new();
    }
    buf.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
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

    fn is_console_helper(exe_name: &str) -> bool {
        exe_name.eq_ignore_ascii_case("conhost.exe") || exe_name.eq_ignore_ascii_case("openconsole.exe")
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

    /// Walk the Win32 process tree rooted at `shell_pid` and return the most
    /// likely active foreground descendant (or `shell_pid` itself when idle).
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

        // BFS from `shell_pid` to find the deepest non-helper descendant; break
        // ties by latest process creation time, then highest PID.
        let mut best: Option<(usize, u64, u32)> = None;
        let mut queue = std::collections::VecDeque::new();
        let mut visited = std::collections::HashSet::new();
        visited.insert(shell_pid);
        queue.push_back((shell_pid, 0usize));

        while let Some((cur, depth)) = queue.pop_front() {
            if let Some(kids) = children.get(&cur) {
                for (kid_pid, kid_name) in kids {
                    if !visited.insert(*kid_pid) {
                        continue;
                    }
                    if is_console_helper(kid_name) {
                        continue;
                    }
                    let next_depth = depth + 1;
                    let key = (next_depth, process_creation_time(*kid_pid), *kid_pid);
                    if best.is_none_or(|b| key > b) {
                        best = Some(key);
                    }
                    queue.push_back((*kid_pid, next_depth));
                }
            }
        }

        Some(best.map_or(shell_pid, |(_, _, pid)| pid))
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
    fn bsd_args() {
        assert_eq!(split_nul(b"claude\0--resume\0abc\0"), ["claude", "--resume", "abc"]);
        assert_eq!(split_nul(b"a\0\0b"), ["a", "", "b"]);
        assert!(split_nul(b"").is_empty());

        // OpenBSD: two pointers and a NULL, then the strings, at address 0x1000.
        let base = 0x1000usize;
        let mut buf = Vec::new();
        for p in [base + 24, base + 29, 0] {
            buf.extend_from_slice(&(p as u64).to_ne_bytes());
        }
        buf.extend_from_slice(b"nvim\0a.rs\0");
        assert_eq!(parse_ptr_vector(&buf, base, 8), ["nvim", "a.rs"]);
        // A pointer outside the buffer ends the list instead of being read.
        let mut bad = (base - 8).to_ne_bytes().to_vec();
        bad.extend_from_slice(&[0; 8]);
        assert!(parse_ptr_vector(&bad, base, 8).is_empty());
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
