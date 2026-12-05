//! FreeBSD: `sysctl(kern.proc.*)`, what `procstat` and libutil's
//! `kinfo_getproc`/`kinfo_getfile` read.

use std::ffi::{CStr, OsStr};
use std::mem::offset_of;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use libc::{CTL_KERN, KERN_PROC, c_int};

/// `ki_comm` (up to 19 bytes).
pub(super) fn comm(pid: u32) -> Option<String> {
    let raw = super::sysctl(&[CTL_KERN, KERN_PROC, libc::KERN_PROC_PID, pid as c_int])?;
    let kp = procs(&raw).next()?;
    // SAFETY: `ki_comm` is a fixed-size C char array; reinterpret it as bytes.
    let comm: &[u8; libc::COMMLEN + 1] = unsafe { &*(&raw const kp.ki_comm).cast() };
    let comm = CStr::from_bytes_until_nul(comm).ok()?;
    Some(String::from_utf8_lossy(comm.to_bytes()).into_owned())
}

pub(super) fn args(pid: u32) -> Option<Vec<String>> {
    super::sysctl(&[CTL_KERN, KERN_PROC, libc::KERN_PROC_ARGS, pid as c_int]).map(|raw| super::split_nul(&raw))
}

pub(super) fn env(pid: u32) -> Option<Vec<String>> {
    super::sysctl(&[CTL_KERN, KERN_PROC, libc::KERN_PROC_ENV, pid as c_int]).map(|raw| super::split_nul(&raw))
}

pub(super) fn cwd(pid: u32) -> Option<PathBuf> {
    let raw = super::sysctl(&[CTL_KERN, KERN_PROC, libc::KERN_PROC_CWD, pid as c_int])?;
    files(&raw).next().map(|(_, path)| path)
}

/// One snapshot of the process table (`KERN_PROC_PROC`: a record per
/// process, not per thread), then the children of any pid in it.
pub(super) fn children() -> impl Fn(u32) -> Vec<u32> {
    let raw = super::sysctl(&[CTL_KERN, KERN_PROC, libc::KERN_PROC_PROC]).unwrap_or_default();
    let pairs: Vec<(u32, u32)> = procs(&raw).map(|kp| (kp.ki_pid as u32, kp.ki_ppid as u32)).collect();
    move |pid| pairs.iter().filter(|&&(_, ppid)| ppid == pid).map(|&(p, _)| p).collect()
}

pub(super) fn open_files(pid: u32, max: usize) -> Vec<PathBuf> {
    let Some(raw) = super::sysctl(&[CTL_KERN, KERN_PROC, libc::KERN_PROC_FILEDESC, pid as c_int]) else { return Vec::new() };
    files(&raw).filter(|&(fd, _)| fd >= 0).map(|(_, path)| path).take(max).collect()
}

/// `kinfo_proc` records, each `ki_structsize` long. Only the fields up to
/// `ki_comm` are read, and their layout is the same on every FreeBSD libc
/// knows.
fn procs(raw: &[u8]) -> impl Iterator<Item = libc::kinfo_proc> + '_ {
    let mut rest = raw;
    std::iter::from_fn(move || {
        let size = usize::try_from(i32::from_ne_bytes(rest.get(..4)?.try_into().ok()?)).ok()?;
        if size < size_of::<libc::kinfo_proc>() || size > rest.len() {
            return None;
        }
        // SAFETY: `rest` holds at least a whole `kinfo_proc`, which is plain data.
        let kp = unsafe { std::ptr::read_unaligned(rest.as_ptr().cast::<libc::kinfo_proc>()) };
        rest = &rest[size..];
        Some(kp)
    })
}

/// `kinfo_file` records (`kf_structsize` long, cut short after the path)
/// for vnodes: the fd (negative for the cwd, root…) and its path.
fn files(raw: &[u8]) -> impl Iterator<Item = (c_int, PathBuf)> + '_ {
    let int_at = |rec: &[u8], off: usize| Some(c_int::from_ne_bytes(rec.get(off..off + 4)?.try_into().ok()?));
    let mut rest = raw;
    std::iter::from_fn(move || {
        loop {
            let size = usize::try_from(int_at(rest, offset_of!(libc::kinfo_file, kf_structsize))?).ok()?;
            if size == 0 || size > rest.len() {
                return None;
            }
            let (rec, next) = rest.split_at(size);
            rest = next;
            if int_at(rec, offset_of!(libc::kinfo_file, kf_type)) != Some(libc::KF_TYPE_VNODE) {
                continue;
            }
            let Some(fd) = int_at(rec, offset_of!(libc::kinfo_file, kf_fd)) else { continue };
            let Some(path) = rec.get(offset_of!(libc::kinfo_file, kf_path)..).and_then(|p| CStr::from_bytes_until_nul(p).ok()) else {
                continue;
            };
            let path = PathBuf::from(OsStr::from_bytes(path.to_bytes()));
            if path.is_absolute() {
                return Some((fd, path));
            }
        }
    })
}
