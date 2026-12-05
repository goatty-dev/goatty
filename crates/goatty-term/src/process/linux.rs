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

/// Children per thread (`/proc/<pid>/task/<tid>/children`).
pub(super) fn children() -> impl Fn(u32) -> Vec<u32> {
    |pid| {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
        tasks
            .flatten()
            .filter_map(|task| std::fs::read_to_string(task.path().join("children")).ok())
            .flat_map(|c| c.split_whitespace().filter_map(|c| c.parse().ok()).collect::<Vec<_>>())
            .collect()
    }
}

pub(super) fn open_files(pid: u32, max: usize) -> Vec<PathBuf> {
    let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { return Vec::new() };
    fds.flatten().take(max).filter_map(|fd| std::fs::read_link(fd.path()).ok()).filter(|p| p.is_absolute()).collect()
}
