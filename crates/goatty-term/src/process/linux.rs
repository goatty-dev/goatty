//! Linux: everything comes from `/proc/<pid>`.

use std::path::PathBuf;

pub(super) fn comm(pid: u32) -> Option<String> {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(comm.trim_end_matches('\n').to_string())
}

pub(super) fn args(pid: u32) -> Option<Vec<String>> {
    std::fs::read(format!("/proc/{pid}/cmdline")).ok().map(|raw| super::split_nul(&raw))
}

pub(super) fn env(pid: u32) -> Option<Vec<String>> {
    std::fs::read(format!("/proc/{pid}/environ")).ok().map(|raw| super::split_nul(&raw))
}

pub(super) fn cwd(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// Children per thread (`/proc/<pid>/task/<tid>/children`), a few small
/// reads. When a thread or child exits meanwhile, the kernel may end the
/// thread list early or skip a child. What exited is in that read but not in
/// the next, so only two equal reads in a row count. A process that never
/// holds still (or a kernel without `children`) gets the full scan.
pub(super) fn children() -> impl Fn(u32) -> Vec<u32> {
    |pid| {
        let mut last = None;
        for _ in 0..4 {
            let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
            let read: Option<Vec<_>> = tasks
                .map(|task| {
                    let task = task.ok()?;
                    Some((task.file_name(), std::fs::read_to_string(task.path().join("children")).ok()?))
                })
                .collect();
            if let Some(read) = &read
                && last.as_ref() == Some(read)
            {
                return read.iter().flat_map(|(_, c)| c.split_whitespace()).filter_map(|c| c.parse().ok()).collect();
            }
            last = read;
        }
        children_by_parent(pid)
    }
}

/// Every process whose parent is `pid`. Doesn't depend on the parent's
/// threads, but reads all of `/proc` (milliseconds).
pub(super) fn children_by_parent(pid: u32) -> Vec<u32> {
    let Ok(procs) = std::fs::read_dir("/proc") else { return Vec::new() };
    procs
        .flatten()
        .filter_map(|p| p.file_name().to_str()?.parse().ok())
        .filter(|p: &u32| std::fs::read(format!("/proc/{p}/stat")).ok().and_then(|stat| parent(&stat)) == Some(pid))
        .collect()
}

/// The parent in `/proc/<pid>/stat`: `pid (name) state ppid …`, where the
/// name may hold spaces, parentheses and any bytes.
pub(super) fn parent(stat: &[u8]) -> Option<u32> {
    let rest = &stat[stat.iter().rposition(|&b| b == b')')? + 1..];
    std::str::from_utf8(rest).ok()?.split_whitespace().nth(1)?.parse().ok()
}

pub(super) fn open_files(pid: u32, max: usize) -> Vec<PathBuf> {
    let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { return Vec::new() };
    fds.flatten().take(max).filter_map(|fd| std::fs::read_link(fd.path()).ok()).filter(|p| p.is_absolute()).collect()
}
