//! Spawning helper programs (`ssh`, `tailscale`, `--via` commands, `goattyd`,
//! openers) cleanly across platforms.

use std::process::Command;

/// Environment variable set to [`SUPPRESSED_EGL_SENTINEL`] inside `goatty` on
/// Linux when a hardware Vulkan ICD is present, to skip `wgpu`'s unused
/// EGL/OpenGL probe at startup. Always stripped from child processes so
/// browsers, shells, and tools inherit the user's normal EGL environment.
pub const SUPPRESSED_EGL_ENV: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";

/// Sentinel value indicating that `goatty` itself suppressed EGL probing.
pub const SUPPRESSED_EGL_SENTINEL: &str = "/dev/null/goatty-skip-egl";

/// Whether `goatty` set any startup-only graphics env suppression in this process.
pub fn has_suppressed_env() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os(SUPPRESSED_EGL_ENV).is_some_and(|v| v == SUPPRESSED_EGL_SENTINEL)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Names of startup-only graphics env vars that `goatty` itself set and that
/// must be removed from spawned child processes (such as `--local` PTYs).
pub fn suppressed_env_names() -> Vec<&'static str> {
    #[cfg(target_os = "linux")]
    {
        let mut out = Vec::new();
        if std::env::var_os(SUPPRESSED_EGL_ENV).is_some_and(|v| v == SUPPRESSED_EGL_SENTINEL) {
            out.push(SUPPRESSED_EGL_ENV);
        }
        out
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

/// Remove goatty's startup-only EGL probe suppression from `cmd`'s environment
/// if goatty set it (leaving any user-configured value untouched).
pub fn clean_child_env(cmd: &mut Command) -> &mut Command {
    for var in suppressed_env_names() {
        cmd.env_remove(var);
    }
    cmd
}

/// Keep `cmd` from opening a console window of its own and scrub startup-only
/// environment markers before spawning child processes.
///
/// On Windows a console program started from a process without a console
/// (the GUI, started from Explorer) gets a new, visible console window. Then
/// this sets `CREATE_NO_WINDOW`. A process that has a console (the CLI in a
/// terminal) leaves `cmd` alone: the child shares that console, so ssh can
/// still ask for a passphrase there. Elsewhere it does nothing.
pub fn hide_console(cmd: &mut Command) -> &mut Command {
    clean_child_env(cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Console::GetConsoleWindow;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        // SAFETY: GetConsoleWindow has no preconditions; it returns null when
        // this process has no console.
        if unsafe { GetConsoleWindow() }.is_null() {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_child_env_only_strips_sentinel() {
        let mut cmd = Command::new("true");
        clean_child_env(&mut cmd);
        // Without sentinel set in process env, clean_child_env leaves envs untouched.
        assert!(cmd.get_envs().next().is_none());
    }
}
