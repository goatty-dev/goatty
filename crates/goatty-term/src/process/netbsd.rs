//! NetBSD: `sysctl(kern.proc2)` for the name and parent, `kern.proc_args`
//! for argv, the environment and (NetBSD 10+) the working directory, which
//! older releases only show through procfs when it is mounted (the default).
//! Open files aren't listed.

use std::ffi::CStr;
use std::path::PathBuf;

use libc::{CTL_KERN, c_int};

/// `p_comm` (up to 16 bytes).
pub(super) fn comm(pid: u32) -> Option<String> {
    let kp = procs(libc::KERN_PROC_PID, pid as c_int).into_iter().next()?;
    // SAFETY: `p_comm` is a fixed-size C char array; reinterpret it as bytes.
    let comm: &[u8; libc::KI_MAXCOMLEN as usize] = unsafe { &*(&raw const kp.p_comm).cast() };
    let comm = CStr::from_bytes_until_nul(comm).ok()?;
    Some(String::from_utf8_lossy(comm.to_bytes()).into_owned())
}

pub(super) fn args(pid: u32) -> Option<Vec<String>> {
    super::sysctl(&[CTL_KERN, libc::KERN_PROC_ARGS, pid as c_int, libc::KERN_PROC_ARGV]).map(|raw| super::split_nul(&raw))
}

pub(super) fn env(pid: u32) -> Option<Vec<String>> {
    super::sysctl(&[CTL_KERN, libc::KERN_PROC_ARGS, pid as c_int, libc::KERN_PROC_ENV]).map(|raw| super::split_nul(&raw))
}

pub(super) fn cwd(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    /// NetBSD 10's `KERN_PROC_CWD` under `kern.proc_args` (not in libc yet).
    const KERN_PROC_CWD: c_int = 6;
    super::sysctl(&[CTL_KERN, libc::KERN_PROC_ARGS, pid as c_int, KERN_PROC_CWD])
        .and_then(|raw| {
            let path = CStr::from_bytes_until_nul(&raw).ok()?.to_bytes();
            (!path.is_empty()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(path)))
        })
        .or_else(|| std::fs::read_link(format!("/proc/{pid}/cwd")).ok())
}

/// One snapshot of the process table, then the children of any pid in it.
pub(super) fn children() -> impl Fn(u32) -> Vec<u32> {
    let pairs: Vec<(u32, u32)> = procs(libc::KERN_PROC_ALL, 0).iter().map(|kp| (kp.p_pid as u32, kp.p_ppid as u32)).collect();
    move |pid| pairs.iter().filter(|&&(_, ppid)| ppid == pid).map(|&(p, _)| p).collect()
}

pub(super) fn open_files(_pid: u32, _max: usize) -> Vec<PathBuf> {
    Vec::new()
}

/// `KERN_PROC2` records. The caller names the record size, and the kernel
/// copies at most that much of each, so libc's `kinfo_proc2` always fits.
fn procs(op: c_int, arg: c_int) -> Vec<libc::kinfo_proc2> {
    let elem = size_of::<libc::kinfo_proc2>();
    let raw = super::sysctl(&[CTL_KERN, libc::KERN_PROC2, op, arg, elem as c_int, i32::MAX]).unwrap_or_default();
    raw.chunks_exact(elem)
        // SAFETY: each chunk is a whole `kinfo_proc2`, which is plain data.
        .map(|c| unsafe { std::ptr::read_unaligned(c.as_ptr().cast::<libc::kinfo_proc2>()) })
        .collect()
}
