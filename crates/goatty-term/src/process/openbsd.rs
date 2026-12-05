//! OpenBSD: `sysctl(kern.proc)` for the name, `kern.proc_args` for argv and
//! the environment, `kern.proc_cwd` for the working directory. The process
//! tree and open files aren't read.

use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use libc::{CTL_KERN, c_int};

/// `p_comm` (up to 24 bytes).
pub(super) fn comm(pid: u32) -> Option<String> {
    let elem = size_of::<libc::kinfo_proc>();
    let raw = super::sysctl(&[CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid as c_int, elem as c_int, 1])?;
    if raw.len() < elem {
        return None;
    }
    // SAFETY: `raw` holds a whole `kinfo_proc`, which is plain data.
    let kp = unsafe { std::ptr::read_unaligned(raw.as_ptr().cast::<libc::kinfo_proc>()) };
    // SAFETY: `p_comm` is a fixed-size C char array; reinterpret it as bytes.
    let comm: &[u8; libc::KI_MAXCOMLEN as usize] = unsafe { &*(&raw const kp.p_comm).cast() };
    let comm = CStr::from_bytes_until_nul(comm).ok()?;
    Some(String::from_utf8_lossy(comm.to_bytes()).into_owned())
}

pub(super) fn args(pid: u32) -> Option<Vec<String>> {
    ptr_vector(&[CTL_KERN, libc::KERN_PROC_ARGS, pid as c_int, libc::KERN_PROC_ARGV])
}

pub(super) fn env(pid: u32) -> Option<Vec<String>> {
    ptr_vector(&[CTL_KERN, libc::KERN_PROC_ARGS, pid as c_int, libc::KERN_PROC_ENV])
}

pub(super) fn cwd(pid: u32) -> Option<PathBuf> {
    let raw = super::sysctl(&[CTL_KERN, libc::KERN_PROC_CWD, pid as c_int])?;
    let path = CStr::from_bytes_until_nul(&raw).ok()?.to_bytes();
    (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(path)))
}

pub(super) fn children() -> impl Fn(u32) -> Vec<u32> {
    |_| Vec::new()
}

pub(super) fn open_files(_pid: u32, _max: usize) -> Vec<PathBuf> {
    Vec::new()
}

/// `KERN_PROC_ARGS` fills the buffer with a NULL-terminated array of
/// pointers into that same buffer, then the strings. [`super::sysctl`]
/// returns the buffer the kernel wrote into (truncating never moves it), so
/// its address is the base the pointers are relative to.
fn ptr_vector(mib: &[c_int]) -> Option<Vec<String>> {
    let raw = super::sysctl(mib)?;
    Some(super::parse_ptr_vector(&raw, raw.as_ptr() as usize, size_of::<usize>()))
}
