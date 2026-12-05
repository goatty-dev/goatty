//! macOS: libproc (`proc_name`, `proc_pidinfo`, `proc_listchildpids`,
//! `proc_pidfdinfo`) and `sysctl(KERN_PROCARGS2)` for argv and the
//! environment.

use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// The kernel's name for the process (`proc_name`: `p_name`, up to 32 bytes,
/// else `p_comm`).
pub(super) fn comm(pid: u32) -> Option<String> {
    let mut buf = [0u8; 64];
    // SAFETY: `buf` is valid for writes of the size passed.
    let n = unsafe { libc::proc_name(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..(n as usize).min(buf.len())]).into_owned())
}

pub(super) fn args(pid: u32) -> Option<Vec<String>> {
    procargs(pid).map(|(args, _)| args)
}

pub(super) fn env(pid: u32) -> Option<Vec<String>> {
    procargs(pid).map(|(_, env)| env)
}

pub(super) fn cwd(pid: u32) -> Option<PathBuf> {
    // SAFETY: `info` is plain data valid for writes of the size passed.
    let info = unsafe {
        let mut info: libc::proc_vnodepathinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as i32;
        if libc::proc_pidinfo(pid as i32, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut info).cast(), size) != size {
            return None;
        }
        info
    };
    vnode_path(&info.pvi_cdir)
}

/// `proc_listchildpids`. Older libproc returns bytes, newer a count: the
/// buffer starts zeroed and pid 0 is never a child, so both read the same.
pub(super) fn children() -> impl Fn(u32) -> Vec<u32> {
    |pid| {
        let mut pids = vec![0 as libc::pid_t; 1024];
        let bytes = (pids.len() * size_of::<libc::pid_t>()) as i32;
        // SAFETY: `pids` is valid for writes of `bytes` bytes.
        let n = unsafe { libc::proc_listchildpids(pid as libc::pid_t, pids.as_mut_ptr().cast(), bytes) };
        if n <= 0 {
            return Vec::new();
        }
        pids.truncate((n as usize).min(pids.len()));
        pids.into_iter().filter(|&p| p > 0).map(|p| p as u32).collect()
    }
}

/// `PROC_PIDFDVNODEPATHINFO` and `struct vnode_fdinfowithpath` from
/// `<sys/proc_info.h>`; libc has neither.
const PROC_PIDFDVNODEPATHINFO: libc::c_int = 2;

#[repr(C)]
struct ProcFileinfo {
    fi_openflags: u32,
    fi_status: u32,
    fi_offset: libc::off_t,
    fi_type: i32,
    fi_guardflags: u32,
}

#[repr(C)]
struct VnodeFdinfoWithPath {
    pfi: ProcFileinfo,
    pvip: libc::vnode_info_path,
}

/// The vnodes (files, directories) it has open: `PROC_PIDLISTFDS`, then
/// each vnode's path.
pub(super) fn open_files(pid: u32, max: usize) -> Vec<PathBuf> {
    let pid = pid as libc::c_int;
    // SAFETY: a null buffer asks for the size needed.
    let size = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if size <= 0 {
        return Vec::new();
    }
    // Room for a few opened since.
    let mut fds: Vec<libc::proc_fdinfo> = Vec::with_capacity(size as usize / size_of::<libc::proc_fdinfo>() + 16);
    let bytes = (fds.capacity() * size_of::<libc::proc_fdinfo>()) as i32;
    // SAFETY: `fds` has capacity for `bytes` bytes; the kernel fills `n` of them.
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), bytes) };
    if n <= 0 {
        return Vec::new();
    }
    // SAFETY: the kernel wrote `n` bytes of whole `proc_fdinfo` records.
    unsafe { fds.set_len((n as usize / size_of::<libc::proc_fdinfo>()).min(fds.capacity())) };
    fds.iter()
        .filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_VNODE as u32)
        .filter_map(|fd| {
            // SAFETY: `info` is plain data valid for writes of the size passed.
            let info = unsafe {
                let mut info: VnodeFdinfoWithPath = std::mem::zeroed();
                let size = size_of::<VnodeFdinfoWithPath>() as i32;
                if libc::proc_pidfdinfo(pid, fd.proc_fd, PROC_PIDFDVNODEPATHINFO, (&raw mut info).cast(), size) != size {
                    return None;
                }
                info
            };
            vnode_path(&info.pvip)
        })
        .filter(|p| p.is_absolute())
        .take(max)
        .collect()
}

fn vnode_path(vip: &libc::vnode_info_path) -> Option<PathBuf> {
    // SAFETY: `vip_path` is MAXPATHLEN plain bytes; the kernel NUL-terminates
    // it and the buffer started zeroed.
    let bytes: &[u8; 1024] = unsafe { &*(&raw const vip.vip_path).cast() };
    let path = CStr::from_bytes_until_nul(bytes).ok()?.to_bytes();
    (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(path)))
}

/// A process's arguments and environment (`KERN_PROCARGS2`: argc, the
/// executable's path, padding, then argv and envp, NUL-separated).
fn procargs(pid: u32) -> Option<(Vec<String>, Vec<String>)> {
    super::parse_procargs(&super::sysctl(&[libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int])?)
}
