//! `goatty plugin …`, `goatty list` and the other commands goatty shares with
//! goattyd (`goatty_shell::cli`): clap checked them here, the goattyd next to
//! this goatty runs them.

use std::ffi::OsString;
use std::process::Command;

use anyhow::{Context, Result};
use clap::Subcommand;
use goatty_shell::cli::HostCommand;

/// Run `args` (goatty's own, without the program name) with goattyd. Returns
/// only when it couldn't be started.
pub fn run(args: &[OsString]) -> Result<()> {
    // They act on this computer, so an option for goatty's window or for
    // another host before the command is a mistake, not something to drop.
    let first = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    if !HostCommand::has_subcommand(&first) {
        anyhow::bail!(
            "`{first}` doesn't apply here: this command acts on this computer and takes only its own options (for another host, run it there with `goattyd`)"
        );
    }
    let name = if cfg!(windows) { "goattyd.exe" } else { "goattyd" };
    let exe = goatty_client::sibling(name).with_context(|| format!("{name} isn't next to goatty; it runs `goatty {first}`"))?;
    let mut cmd = Command::new(&exe);
    cmd.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(cmd.exec()).with_context(|| format!("run {}", exe.display()))
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status().with_context(|| format!("run {}", exe.display()))?;
        std::process::exit(status.code().unwrap_or(1));
    }
}
