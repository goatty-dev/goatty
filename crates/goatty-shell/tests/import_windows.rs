#![cfg(windows)]
//! Importing the user's PowerShell profile, run for real with a profile in a
//! sandboxed `USERPROFILE` (which is where `$PROFILE` points), harvested the
//! way goattyd does.
//!
//! Skipped (with a note) when PowerShell isn't installed.

use std::time::Duration;

use goatty_config::ImportFrom;
use goatty_shell::Dirs;
use goatty_shell::import::{self, Context};

/// A profile that adds a PATH folder, a variable and an alias, and also
/// prints an error the way a windowless PowerShell does for PSReadLine's
/// predictions (#440). The harvest still gets what it set up.
#[test]
fn harvests_a_powershell_profile() {
    let Some(pwsh) = goatty_shell::launch::find_powershell() else {
        eprintln!("PowerShell not installed; skipping");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let profile_dir = home.join("Documents").join("PowerShell");
    std::fs::create_dir_all(&profile_dir).unwrap();
    std::fs::create_dir_all(home.join("Documents").join("WindowsPowerShell")).unwrap();
    let tools = home.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    let profile = format!(
        "$env:PATH = '{}' + ';' + $env:PATH\n\
         $env:MYTOOL_FROM_PROFILE = 'yes'\n\
         Set-Alias -Name gti -Value git\n\
         Write-Error 'a profile that complains'\n\
         Set-PSReadLineOption -PredictionSource History\n",
        tools.display()
    );
    std::fs::write(profile_dir.join("Microsoft.PowerShell_profile.ps1"), &profile).unwrap();
    std::fs::write(home.join("Documents").join("WindowsPowerShell").join("Microsoft.PowerShell_profile.ps1"), &profile).unwrap();

    let appdata = tmp.path().join("appdata");
    let local = tmp.path().join("localappdata");
    std::fs::create_dir_all(&appdata).unwrap();
    std::fs::create_dir_all(&local).unwrap();
    let sandboxed = |k: &str| ["USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA", "PSModulePath"].iter().any(|s| k.eq_ignore_ascii_case(s));
    let mut env: Vec<(String, String)> = std::env::vars().filter(|(k, _)| !sandboxed(k)).collect();
    env.push(("USERPROFILE".into(), home.to_string_lossy().into_owned()));
    env.push(("APPDATA".into(), appdata.to_string_lossy().into_owned()));
    env.push(("LOCALAPPDATA".into(), local.to_string_lossy().into_owned()));
    env.push(("GOATTY_SOCKET".into(), r"\\.\pipe\goatty-test-nonexistent".into()));

    let dirs = Dirs::under(&tmp.path().join("xdg"));
    let ctx = Context::from_process_env(home.clone(), Some(pwsh), env, &dirs.zsh_dir());
    let src = import::source(ImportFrom::PowerShell, &ctx).unwrap();
    let h = import::harvest(&src, &ctx, &dirs.import_dir(), Duration::from_secs(60), None).unwrap_or_else(|f| panic!("{f:?}"));

    assert!(h.vars.iter().any(|v| v.name == "MYTOOL_FROM_PROFILE" && v.value == "yes"), "{:?}", h.vars);
    // Set by the harvest and by pwsh itself, not by the profile.
    for name in ["PSExecutionPolicyPreference", "PATHEXT"] {
        assert!(!h.vars.iter().any(|v| v.name.eq_ignore_ascii_case(name)), "{name} in {:?}", h.vars);
    }
    let tools = tools.to_string_lossy();
    assert!(h.added_path().iter().any(|p| p.eq_ignore_ascii_case(&tools)), "{:?}", h.path);
    assert!(h.aliases.iter().any(|a| a.name == "gti" && a.value == "git"), "{:?}", h.aliases);
    assert!(h.stderr.contains("a profile that complains"), "{}", h.stderr);
    assert!(!h.stderr.contains('\u{1b}'), "escape codes in {:?}", h.stderr);
}
