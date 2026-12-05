//! DragonFly: `sysctl(kern.proc.*)` like FreeBSD, for the name, argv and the
//! working directory. DragonFly has no sysctl for the environment, and the
//! process tree and open files aren't read.

use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use libc::{CTL_KERN, KERN_PROC, c_int};

/// `kp_comm` (up to 16 bytes).
pub(super) fn comm(pid: u32) -> Option<String> {
    let raw = super::sysctl(&[CTL_KERN, KERN_PROC, libc::KERN_PROC_PID, pid as c_int])?;
    if raw.len() < size_of::<libc::kinfo_proc>() {
        return None;
    }
    // SAFETY: `raw` holds a whole `kinfo_proc`, which is plain data.
    let kp = unsafe { std::ptr::read_unaligned(raw.as_ptr().cast::<libc::kinfo_proc>()) };
    let comm: Vec<u8> = kp.kp_comm.iter().map(|&c| c as u8).take_while(|&b| b != 0).collect();
    (!comm.is_empty()).then(|| String::from_utf8_lossy(&comm).into_owned())
}

pub(super) fn args(pid: u32) -> Option<Vec<String>> {
    super::sysctl(&[CTL_KERN, KERN_PROC, libc::KERN_PROC_ARGS, pid as c_int]).map(|raw| super::split_nul(&raw))
}

pub(super) fn env(_pid: u32) -> Option<Vec<String>> {
    None
}

/// `KERN_PROC_CWD` answers the path itself, NUL-terminated.
pub(super) fn cwd(pid: u32) -> Option<PathBuf> {
    let raw = super::sysctl(&[CTL_KERN, KERN_PROC, libc::KERN_PROC_CWD, pid as c_int])?;
    let path = CStr::from_bytes_until_nul(&raw).ok()?.to_bytes();
    (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(path)))
}

pub(super) fn children() -> impl Fn(u32) -> Vec<u32> {
    |_| Vec::new()
}

pub(super) fn open_files(_pid: u32, _max: usize) -> Vec<PathBuf> {
    Vec::new()
}
