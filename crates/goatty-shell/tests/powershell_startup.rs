#![cfg(windows)]
//! Real PowerShell end-to-end tests (#278): builds a managed PowerShell
//! generation in an isolated temp directory and runs it under `pwsh.exe`
//! (or `powershell.exe` fallback) on Windows.
//!
//! Never touches the real user profile or `%APPDATA%\goatty`.

use std::collections::BTreeMap;
use std::process::Command;
use std::time::Duration;

use goatty_config::{Effective, HostSettings, UserAlias};
use goatty_plugin::commands::{CommandInput, InputKind, OpenIn, PaletteCommand, command_line_powershell};
use goatty_shell::{Dirs, HostService, Launcher, doctor, path_report};

fn pwsh() -> Option<String> {
    let found = goatty_shell::launch::find_powershell();
    if found.is_none() {
        eprintln!("PowerShell not installed; skipping");
    }
    found
}

#[test]
fn managed_powershell_startup_reports_status_and_path() {
    let Some(ps) = pwsh() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(tmp.path());
    let extra_bin = tmp.path().join("extra-bin");
    std::fs::create_dir_all(&extra_bin).unwrap();

    let mut host = HostSettings::default();
    host.shell.program = Some(ps);
    host.shell.path.push(extra_bin.to_string_lossy().into_owned());
    host.aliases.insert("ls".into(), UserAlias::new("Write-Output 'custom-ls-ok'"));
    // `Alias:..` is the alias drive's root: startup must not try to remove it (#389).
    host.aliases.insert("..".into(), UserAlias::new("cd .."));
    let eff = Effective::plain(host);

    let launcher = Launcher::new(Some(dirs.clone()), None);
    let launch = launcher.launch(&eff);
    assert!(launch.managed, "expected managed PowerShell launch: {launch:?}");

    // Probe goatty-status via doctor::probe.
    let probe = doctor::probe(&launch, Duration::from_secs(20)).expect("doctor::probe should succeed");
    assert!(probe.stderr.trim().is_empty(), "startup stderr: {}", probe.stderr);
    assert!(matches!(probe.get("integration"), Some(doctor::State::Ok(_))), "features: {:?}", probe.features);
    assert!(matches!(probe.get("expansions"), Some(doctor::State::Ok(_))), "features: {:?}", probe.features);
    // Built-in features must be reported (ok or missing depending on runner tools).
    assert!(probe.get("fzf").is_some(), "features: {:?}", probe.features);
    assert!(probe.get("starship").is_some(), "features: {:?}", probe.features);
    assert!(probe.get("autosuggestions").is_some(), "features: {:?}", probe.features);
    assert!(probe.get("syntax-highlighting").is_some(), "features: {:?}", probe.features);

    // User alias `ls` must override PowerShell's built-in `Alias:ls -> Get-ChildItem`.
    let ran = doctor::run(&launch, "ls", Duration::from_secs(20)).expect("run user alias");
    assert!(ran.report.contains("custom-ls-ok"), "expected custom ls output, got: {:?}", ran.report);

    // `icat` is goattyd's image viewer, as in goatty's zsh.
    let icat =
        doctor::run(&launch, "(Get-Command icat -CommandType Function).Definition", Duration::from_secs(20)).expect("run icat lookup");
    assert!(icat.report.contains("goattyd icat"), "icat should call goattyd: {:?}", icat.report);

    // PSReadLine binds Ctrl+z to Undo and Ctrl+Shift+z (reported as Ctrl+Z) to Redo (#478).
    if matches!(probe.get("syntax-highlighting"), Some(doctor::State::Ok(_))) {
        let keys = doctor::run(
            &launch,
            "Get-PSReadLineKeyHandler -Bound | ForEach-Object { \"$($_.Key)=$($_.Function):$($_.Description)\" }",
            Duration::from_secs(20),
        )
        .expect("query PSReadLine key handlers");
        assert!(
            keys.report.lines().any(|l| l.starts_with("Ctrl+z=") && l.contains("Undo")),
            "expected Ctrl+z -> Undo in PSReadLine: {:?}",
            keys.report
        );
        assert!(
            keys.report.lines().any(|l| (l.starts_with("Ctrl+Z=") || l.starts_with("Ctrl+Shift+z=")) && l.contains("Redo")),
            "expected Ctrl+Shift+z -> Redo in PSReadLine: {:?}",
            keys.report
        );
    }

    // PATH report attributes `extra_bin` to Settings and `dirs.bin_dir()` to Tools.
    let svc = HostService::new(launcher, Some(dirs.host_file()));
    let json = goatty_config::store::to_json(&eff.file.value, &eff.file.unknown);
    svc.set(&json, true).unwrap();
    let report = svc.path_report();
    assert!(report.probed, "path_report should probe managed PowerShell: {:?}", report.problem);
    assert!(
        report.entries.iter().any(|e| {
            e.origin == path_report::Origin::Settings
                && e.dir.trim_end_matches(['\\', '/']).eq_ignore_ascii_case(extra_bin.to_string_lossy().trim_end_matches(['\\', '/']))
        }),
        "extra_bin should have Origin::Settings: {:?}",
        report.entries
    );
}

#[test]
fn powershell_quoted_command_line_survives_real_shell() {
    let Some(ps) = pwsh() else { return };
    let c = PaletteCommand {
        id: "echo-test".into(),
        title: "Echo test".into(),
        keywords: Vec::new(),
        run: vec!["Write-Output".into(), "{a}".into(), "pre-{b}".into()],
        keys: Vec::new(),
        pane: None,
        inputs: vec![
            CommandInput {
                id: "a".into(),
                label: "A".into(),
                placeholder: String::new(),
                help: String::new(),
                kind: InputKind::Text,
                default: None,
                optional: false,
                min: None,
                max: None,
                pattern: None,
                pattern_help: None,
                choices: Vec::new(),
                must_exist: false,
                source: None,
                strict: false,
            },
            CommandInput {
                id: "b".into(),
                label: "B".into(),
                placeholder: String::new(),
                help: String::new(),
                kind: InputKind::Text,
                default: None,
                optional: false,
                min: None,
                max: None,
                pattern: None,
                pattern_help: None,
                choices: Vec::new(),
                must_exist: false,
                source: None,
                strict: false,
            },
        ],
        when: None,
        open_in: OpenIn::Current,
        menu: None,
        os: Vec::new(),
        shells: Vec::new(),
    };
    let nasty_a = "it's $(exit 99); $env:USERNAME | 'quoted'";
    let nasty_b = "curly\u{2019}quote; & calc";
    let mut vals = BTreeMap::new();
    vals.insert("a".into(), nasty_a.into());
    vals.insert("b".into(), nasty_b.into());
    let line = command_line_powershell(&c, &vals);

    let out = Command::new(&ps)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &line])
        .output()
        .expect("run powershell");
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert_eq!(stdout, format!("{nasty_a}\npre-{nasty_b}\n"));
}

/// Find every installed PowerShell binary (`pwsh.exe` and Windows PowerShell 5.1 `powershell.exe`)
/// so compatibility tests verify both PS 7+ and the 5.1 fallback when present.
fn all_powershells() -> Vec<String> {
    let mut out = Vec::new();
    for name in ["pwsh.exe", "powershell.exe"] {
        if let Some(s) = goatty_shell::launch::which(name)
            && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&s))
        {
            out.push(s);
        }
    }
    out
}

#[test]
fn native_embedded_quotes_and_snippets_survive_pwsh_and_ps51() {
    let shells = all_powershells();
    if shells.is_empty() {
        eprintln!("PowerShell not installed; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    // Helper script invoked via `-File` (native Win32 CommandLineToArgvW argv parsing).
    let dump_args = tmp.path().join("dump_args.ps1");
    std::fs::write(&dump_args, "foreach ($a in $args) { Write-Output ('ARG:' + $a) }\n").unwrap();
    let dump_str = dump_args.to_string_lossy().into_owned();

    let c = PaletteCommand {
        id: "json-test".into(),
        title: "JSON test".into(),
        keywords: Vec::new(),
        run: vec![
            shells[0].clone(),
            "-NoLogo".into(),
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
            dump_str.clone(),
            "{json}".into(),
            "{spaced}".into(),
            "plain".into(),
        ],
        keys: Vec::new(),
        pane: None,
        inputs: vec![
            CommandInput {
                id: "json".into(),
                label: "JSON".into(),
                placeholder: String::new(),
                help: String::new(),
                kind: InputKind::Text,
                default: None,
                optional: false,
                min: None,
                max: None,
                pattern: None,
                pattern_help: None,
                choices: Vec::new(),
                must_exist: false,
                source: None,
                strict: false,
            },
            CommandInput {
                id: "spaced".into(),
                label: "Spaced".into(),
                placeholder: String::new(),
                help: String::new(),
                kind: InputKind::Text,
                default: None,
                optional: false,
                min: None,
                max: None,
                pattern: None,
                pattern_help: None,
                choices: Vec::new(),
                must_exist: false,
                source: None,
                strict: false,
            },
        ],
        when: None,
        open_in: OpenIn::Current,
        menu: None,
        os: Vec::new(),
        shells: Vec::new(),
    };
    let json_val = r#"{"name":"value"}"#;
    let spaced_val = r#"{"msg": "hi \"there\""}"#;
    let mut vals = BTreeMap::new();
    vals.insert("json".into(), json_val.into());
    vals.insert("spaced".into(), spaced_val.into());
    let line = command_line_powershell(&c, &vals);

    for ps in &shells {
        let out = Command::new(ps)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &line])
            .output()
            .unwrap_or_else(|e| panic!("run {ps}: {e}"));
        assert!(out.status.success(), "{ps} stderr: {}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert_eq!(stdout, format!("ARG:{json_val}\nARG:{spaced_val}\nARG:plain\n"), "host={ps}, line={line}");
    }

    // Embedded snippet placeholders must arrive as single complete arguments at a native executable.
    let argv_src = tmp.path().join("sn_argv.rs");
    std::fs::write(&argv_src, "fn main() { for a in std::env::args().skip(1) { println!(\"ARG:{a}\"); } }\n").unwrap();
    let argv_exe = tmp.path().join("sn-argv.exe");
    let compile = Command::new("rustc").arg(&argv_src).arg("-o").arg(&argv_exe).output().expect("run rustc");
    assert!(compile.status.success(), "rustc failed: {}", String::from_utf8_lossy(&compile.stderr));
    let exe_toml = argv_exe.to_string_lossy().replace('\\', "\\\\").replace('\'', "''");
    let sn: goatty_plugin::snippets::Snippet = toml::from_str(&format!(
        "id = \"emb\"\ntitle = \"Emb\"\nline = \"& '{exe_toml}' --out={{dir}}/file.txt --tag=pre-{{x}}-post {{dir}}\"\n[[input]]\nid = \"dir\"\nlabel = \"Dir\"\ntype = \"folder\"\n[[input]]\nid = \"x\"\nlabel = \"X\"\n",
    ))
    .unwrap();
    let mut sn_vals = BTreeMap::new();
    sn_vals.insert("dir".into(), "~/src".into());
    sn_vals.insert("x".into(), "a\u{2019}b".into());
    let sn_line = sn.render_powershell(&sn_vals);
    let sn_cmd =
        format!("$u = New-Object System.Text.UTF8Encoding($false); [Console]::OutputEncoding = $u; $OutputEncoding = $u; {sn_line}");
    for ps in &shells {
        let out = Command::new(ps)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &sn_cmd])
            .output()
            .unwrap_or_else(|e| panic!("run snippet on {ps}: {e}"));
        assert!(out.status.success(), "{ps} stderr: {}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines.len(), 3, "{ps}: expected 3 args, got: {lines:?}\nline={sn_line}");
        assert!(lines[0].starts_with("ARG:--out=") && lines[0].ends_with("/src/file.txt"), "{ps}: {lines:?}");
        assert_eq!(lines[1], "ARG:--tag=pre-a\u{2019}b-post", "{ps}");
        assert!(lines[2].starts_with("ARG:") && lines[2].ends_with("src"), "{ps}: {lines:?}");
    }
}

#[test]
fn reload_preserves_user_profile_definitions_and_bom_decodes_non_ascii() {
    let shells = all_powershells();
    if shells.is_empty() {
        eprintln!("PowerShell not installed; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    // Include a non-ASCII directory segment so UTF-8 BOM decoding is exercised on PS 5.1.
    let root = tmp.path().join("caf\u{00e9}-root");
    let dirs = Dirs::under(&root);
    std::fs::create_dir_all(dirs.user_ps_profile().parent().unwrap()).unwrap();
    std::fs::write(
        dirs.user_ps_profile(),
        "function my_profile_fn { Write-Output 'fn-survived' }\n\
         Set-Alias -Name my_profile_al -Value Write-Output\n\
         $MyProfileVar = 'var-survived'\n",
    )
    .unwrap();

    let mut host = HostSettings::default();
    host.shell.program = Some(shells[0].clone());
    // Add case-colliding expansion rules to ensure generated expansions.ps1 parses cleanly.
    host.expansions.insert("exp-lower".into(), serde_json::json!({ "say": "all done", "to": "echo ok" }));
    host.expansions.insert("exp-upper".into(), serde_json::json!({ "say": "all DONE", "to": "echo OK" }));
    let eff = Effective::plain(host);

    let launcher = Launcher::new(Some(dirs.clone()), None);
    let launch = launcher.launch(&eff);
    assert!(launch.managed);

    let init = dirs.pwsh_dir().join("init.ps1");
    let prof_path = dirs.user_ps_profile();
    let prof_q = prof_path.to_string_lossy().replace('\'', "''");
    // Initial `. init.ps1` loads v1, then we modify `profile.ps1` to define a brand-new
    // function, alias, and variable (without `global:`) and call `goatty-reload`.
    // They must survive after `goatty-reload` returns.
    let script = format!(
        ". '{}'; \
         [System.IO.File]::WriteAllText('{}', \"function my_reloaded_fn {{ Write-Output 'fn-reloaded' }}`nSet-Alias -Name my_reloaded_al -Value Write-Output`n`$MyReloadedVar = 'var-reloaded'`n\"); \
         goatty-reload; \
         my_reloaded_fn; \
         my_reloaded_al 'al-reloaded'; \
         Write-Output $MyReloadedVar; \
         Write-Output $global:_goatty_dir",
        init.to_string_lossy().replace('\'', "''"),
        prof_q,
    );
    for ps in &shells {
        // Reset profile.ps1 to v1 before each shell run.
        std::fs::write(&prof_path, "function my_profile_fn { Write-Output 'fn-v1' }\n").unwrap();
        let out = Command::new(ps)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .output()
            .unwrap_or_else(|e| panic!("run {ps}: {e}"));
        assert!(out.status.success(), "{ps} stderr: {}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert!(stdout.contains("fn-reloaded"), "{ps}: {stdout}");
        assert!(stdout.contains("al-reloaded"), "{ps}: {stdout}");
        assert!(stdout.contains("var-reloaded"), "{ps}: {stdout}");
        assert!(stdout.contains("caf\u{00e9}-root"), "{ps} should decode non-ASCII path via UTF-8 BOM: {stdout}");
    }
}

#[test]
fn native_verb_noun_and_windows_mode_legacy_exes_preserve_json_args() {
    let shells = all_powershells();
    if shells.is_empty() {
        eprintln!("PowerShell not installed; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    // Compile a tiny native Win32 argv dumper and place copies named `get-widget.exe`
    // (a Verb-Noun executable name) and `find.exe` (a PowerShell 7.3+ Windows-mode
    // legacy-argument-passing exception) in an isolated temp bin dir.
    let src = tmp.path().join("argv.rs");
    std::fs::write(&src, "fn main() { for a in std::env::args().skip(1) { println!(\"ARG:{a}\"); } }\n").unwrap();
    let get_widget = tmp.path().join("get-widget.exe");
    let compile = Command::new("rustc").arg(&src).arg("-o").arg(&get_widget).output().expect("run rustc");
    assert!(compile.status.success(), "rustc failed: {}", String::from_utf8_lossy(&compile.stderr));
    let find_exe = tmp.path().join("find.exe");
    std::fs::copy(&get_widget, &find_exe).unwrap();

    let make_cmd = |prog: &str| PaletteCommand {
        id: "t".into(),
        title: "T".into(),
        keywords: Vec::new(),
        run: vec![prog.into(), "{json}".into(), "{spaced}".into()],
        keys: Vec::new(),
        pane: None,
        inputs: vec![
            CommandInput {
                id: "json".into(),
                label: "JSON".into(),
                placeholder: String::new(),
                help: String::new(),
                kind: InputKind::Text,
                default: None,
                optional: false,
                min: None,
                max: None,
                pattern: None,
                pattern_help: None,
                choices: Vec::new(),
                must_exist: false,
                source: None,
                strict: false,
            },
            CommandInput {
                id: "spaced".into(),
                label: "Spaced".into(),
                placeholder: String::new(),
                help: String::new(),
                kind: InputKind::Text,
                default: None,
                optional: false,
                min: None,
                max: None,
                pattern: None,
                pattern_help: None,
                choices: Vec::new(),
                must_exist: false,
                source: None,
                strict: false,
            },
        ],
        when: None,
        open_in: OpenIn::Current,
        menu: None,
        os: Vec::new(),
        shells: Vec::new(),
    };

    let json_val = r#"{"name":"value"}"#;
    let spaced_val = r#"{"msg": "hi \"there\""}"#;
    let mut vals = BTreeMap::new();
    vals.insert("json".into(), json_val.into());
    vals.insert("spaced".into(), spaced_val.into());

    let path_env = format!("{};{}", tmp.path().display(), std::env::var("PATH").unwrap_or_default());
    let find_exe_str = find_exe.to_string_lossy();
    for (prog, expected) in [
        ("get-widget", format!("ARG:{json_val}\nARG:{spaced_val}\n")),
        (find_exe_str.as_ref(), format!("ARG:{json_val}\nARG:{spaced_val}\n")),
        ("Write-Output", format!("{json_val}\n{spaced_val}\n")),
    ] {
        let line = command_line_powershell(&make_cmd(prog), &vals);
        for ps in &shells {
            let out = Command::new(ps)
                .env("PATH", &path_env)
                .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &line])
                .output()
                .unwrap_or_else(|e| panic!("run {ps}: {e}"));
            assert!(out.status.success(), "prog={prog} host={ps} stderr: {}", String::from_utf8_lossy(&out.stderr));
            let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
            assert_eq!(stdout, expected, "prog={prog} host={ps} line={line}");
        }
    }
}

#[test]
fn cached_init_rejects_bomless_cache_and_ast_validates_aliases() {
    let shells = all_powershells();
    if shells.is_empty() {
        eprintln!("PowerShell not installed; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(tmp.path());

    // 1. PowerShell AST alias validation skips unparseable commands in both
    //    `function global:` and `Set-Item` forms even when delimiters are balanced.
    let mut host = HostSettings::default();
    host.shell.program = Some(shells[0].clone());
    host.aliases.insert("good".into(), UserAlias::new("Write-Output 'ok'"));
    host.aliases.insert("bad-fn".into(), UserAlias::new("if (1) else"));
    host.aliases.insert("g:bad".into(), UserAlias::new("if (1) else"));
    host.aliases.insert("bad-nest".into(), UserAlias::new("Write-Output ([)]"));
    let (rendered, issues) = goatty_shell::aliases::render_powershell_checked(&host, Some(&shells[0]));
    assert!(rendered.contains("function global:good"), "{rendered}");
    for bad in ["bad-fn", "g:bad", "bad-nest"] {
        assert!(rendered.contains(&format!("# skipped: {bad} (")), "{bad} should be skipped:\n{rendered}");
        assert!(issues.iter().any(|i| i.starts_with(&format!("aliases.{bad}:"))), "{issues:?}");
    }

    // 2. `_goatty_cached_init` must reject a pre-existing BOM-less cache file
    //    (even one with a matching `v2` key) and rewrite it with a UTF-8 BOM.
    let eff = Effective::plain(host);
    let launcher = Launcher::new(Some(dirs.clone()), None);
    let launch = launcher.launch(&eff);
    assert!(launch.managed);

    let init = dirs.pwsh_dir().join("init.ps1");
    let helper_src = tmp.path().join("emit_ps.rs");
    std::fs::write(&helper_src, "fn main() { println!(\"$global:_goatty_cache_probe = 'caf\\u{00e9}'\"); }\n").unwrap();
    let helper_exe = tmp.path().join("emit-ps.exe");
    let compile = Command::new("rustc").arg(&helper_src).arg("-o").arg(&helper_exe).output().expect("run rustc");
    assert!(compile.status.success(), "rustc failed: {}", String::from_utf8_lossy(&compile.stderr));

    for ps in &shells {
        // First run generates the BOM cache file; strip its BOM and overwrite body to
        // prove a BOM-less cache entry is rejected and regenerated with a BOM.
        let script = format!(
            ". '{}'; \
             $f = _goatty_cached_init -Name 'probe' -Extra 'k' -Command '{}' -Arguments @(); \
             Write-Output ('FIRST:' + $f); \
             $txt = [System.IO.File]::ReadAllText($f).Replace('café', 'STALE'); \
             [System.IO.File]::WriteAllText($f, $txt, (New-Object System.Text.UTF8Encoding($false))); \
             $f2 = _goatty_cached_init -Name 'probe' -Extra 'k' -Command '{}' -Arguments @(); \
             . $f2; \
             Write-Output ('VAL:' + $global:_goatty_cache_probe)",
            init.to_string_lossy().replace('\'', "''"),
            helper_exe.to_string_lossy().replace('\'', "''"),
            helper_exe.to_string_lossy().replace('\'', "''"),
        );
        let out = Command::new(ps)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .output()
            .unwrap_or_else(|e| panic!("run {ps}: {e}"));
        assert!(out.status.success(), "{ps} stderr: {}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert!(stdout.contains("VAL:caf\u{00e9}"), "{ps} must reject BOM-less cache and decode UTF-8 BOM: {stdout}");
        let path_line = stdout.lines().find_map(|l| l.strip_prefix("FIRST:")).expect("FIRST line");
        let raw = std::fs::read(path_line.trim()).unwrap();
        assert!(raw.starts_with(&[0xEF, 0xBB, 0xBF]), "{ps} regenerated cache must start with UTF-8 BOM");
    }
}

/// A managed PowerShell in a real ConPTY, for the tests below.
struct ConptyShell {
    ps: String,
    pty: goatty_term::pty::Pty,
    term: std::sync::Arc<goatty_term::Terminal>,
    input: std::sync::Arc<std::sync::Mutex<goatty_term::pty::PtyInput>>,
    out: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    _tmp: tempfile::TempDir,
}

impl ConptyShell {
    fn spawn(ps: &str, extra_env: &[(&str, String)]) -> Self {
        let mut host = HostSettings::default();
        host.shell.program = Some(ps.to_owned());
        Self::spawn_with(ps, host, extra_env, None, true)
    }

    fn spawn_with(ps: &str, host: HostSettings, extra_env: &[(&str, String)], user_profile: Option<&str>, save_nothing: bool) -> Self {
        use std::io::Read;
        use std::sync::{Arc, Mutex};

        use goatty_term::pty::{Pty, ShellCommand};
        use goatty_term::{Palette, TermSize, Terminal};

        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        if let Some(profile) = user_profile {
            std::fs::create_dir_all(dirs.user_ps_profile().parent().unwrap()).unwrap();
            std::fs::write(dirs.user_ps_profile(), profile).unwrap();
        }
        let mut launch = Launcher::new(Some(dirs), None).launch(&Effective::plain(host));
        assert!(launch.managed, "{ps}: {launch:?}");
        if save_nothing {
            // Nothing is accepted below, but keep the developer's PSReadLine history out of reach anyway.
            launch.args.last_mut().unwrap().push_str("; Set-PSReadLineOption -HistorySaveStyle SaveNothing");
        }
        for (k, v) in extra_env {
            launch.env.push(((*k).to_owned(), v.clone()));
        }
        let size = TermSize { cols: 160, rows: 30, cell_width: 8, cell_height: 16 };
        let (pty, mut reader) = Pty::spawn(&ShellCommand::new(launch.program, launch.args, launch.env), size).unwrap();
        let (term, chans) = Terminal::new(size, true, Arc::new(Palette::default()));
        let term = Arc::new(term);
        let input = Arc::new(Mutex::new(pty.input().unwrap()));
        let out = Arc::new(Mutex::new(Vec::<u8>::new()));
        let (t, o) = (term.clone(), out.clone());
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 65536];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                o.lock().unwrap().extend_from_slice(&buf[..n]);
                t.feed(&buf[..n]);
            }
        });
        // ConPTY asks the terminal things (cursor position) before it starts the shell.
        let replies = input.clone();
        std::thread::spawn(move || {
            while let Ok(b) = chans.replies.recv() {
                let _ = replies.lock().unwrap().write(&b);
            }
        });
        let shell = Self { ps: ps.to_owned(), pty, term, input, out, _tmp: tmp };
        shell.wait_for("the widgets at the prompt", Duration::from_secs(60), |s| s.term.line_editing());
        // Let the prompt finish drawing before typing.
        std::thread::sleep(Duration::from_millis(500));
        shell
    }

    fn send(&self, bytes: &[u8]) {
        self.input.lock().unwrap().write(bytes).unwrap();
    }

    fn output(&self) -> String {
        String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned()
    }

    fn reported(&self, line: &str) -> bool {
        self.output().contains(&format!("\x1b]7337;line={line}\x07"))
    }

    fn wait_for(&self, what: &str, timeout: Duration, mut done: impl FnMut(&Self) -> bool) {
        let deadline = std::time::Instant::now() + timeout;
        while !done(self) {
            assert!(std::time::Instant::now() < deadline, "{}: timed out waiting for {what}\noutput: {:?}", self.ps, self.output());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Seconds until the shell ends, or `None` within `timeout`.
    fn exits_within(&mut self, timeout: Duration) -> Option<f32> {
        let started = std::time::Instant::now();
        while self.pty.try_wait().is_none() {
            if started.elapsed() > timeout {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Some(started.elapsed().as_secs_f32())
    }
}

impl Drop for ConptyShell {
    fn drop(&mut self) {
        self.pty.kill();
    }
}

/// The command-line widgets (#186) in a real ConPTY, with every installed
/// PowerShell: the shell reports them (`OSC 7337;zle=1`), and
/// `LineEdit::powershell_keys` reach their PSReadLine handlers (#455:
/// PSReadLine refused zsh's 3+ key chord and ConPTY dropped the CSI, so
/// goatty fell back to Ctrl+E Ctrl+U, which PowerShell typed into the line).
/// Ctrl+D deletes a character on a non-empty line and exits on an empty line
/// (#447), even while syntax highlighting is indexing a large `PSModulePath`.
#[test]
fn command_line_widgets_work_through_conpty() {
    use goatty_term::input::LineEdit;

    // Populate a directory of wildcard-export `.psm1` modules so `Get-Command`
    // takes several seconds (as on machines with Az/AWS modules). Exiting on
    // Ctrl+D must not wait for that background scan (#447).
    let mods_tmp = tempfile::tempdir().unwrap();
    for i in 0..200 {
        let dir = mods_tmp.path().join(format!("GoattySlowMod{i}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut body = String::new();
        for k in 0..50 {
            body.push_str(&format!("function Get-GoattySlow{i}_{k} {{ param($x) $x }}\n"));
        }
        std::fs::write(dir.join(format!("GoattySlowMod{i}.psm1")), body).unwrap();
    }
    let ps_module_path = match std::env::var("PSModulePath") {
        Ok(existing) if !existing.is_empty() => format!("{};{existing}", mods_tmp.path().display()),
        _ => mods_tmp.path().display().to_string(),
    };

    for ps in all_powershells() {
        let mut sh = ConptyShell::spawn(&ps, &[("PSModulePath", ps_module_path.clone())]);
        sh.send(b"echo typed");
        std::thread::sleep(Duration::from_millis(300));
        sh.send(LineEdit::Report.powershell_keys());
        sh.wait_for("the reported line", Duration::from_secs(10), |s| s.reported("echo typed"));
        // Ctrl+D in the middle of a line deletes the character under the cursor
        // instead of exiting (#447).
        sh.out.lock().unwrap().clear();
        sh.send(b"\x1b[D\x1b[D\x04");
        sh.send(LineEdit::Report.powershell_keys());
        sh.wait_for("Ctrl+D to delete under cursor", Duration::from_secs(10), |s| s.reported("echo typd"));
        // Ctrl+Z undoes that deletion through ConPTY, and Ctrl+Shift+Z redoes it
        // when ConPTY enables win32-input-mode (#478).
        sh.out.lock().unwrap().clear();
        let ctrl_z = goatty_term::input::encode_key(
            &goatty_term::input::Key::Text("z"),
            goatty_term::input::Mods { ctrl: true, ..Default::default() },
            sh.term.mode(),
        )
        .unwrap();
        sh.send(&ctrl_z);
        sh.send(LineEdit::Report.powershell_keys());
        sh.wait_for("Ctrl+Z to undo the deletion", Duration::from_secs(10), |s| s.reported("echo typed"));
        let expected_after_undo_redo = if sh.term.mode().contains(goatty_term::TermMode::WIN32_INPUT_MODE) {
            sh.out.lock().unwrap().clear();
            let ctrl_shift_z = goatty_term::input::encode_key(
                &goatty_term::input::Key::Text("z"),
                goatty_term::input::Mods { ctrl: true, shift: true, ..Default::default() },
                sh.term.mode(),
            )
            .unwrap();
            sh.send(&ctrl_shift_z);
            sh.send(LineEdit::Report.powershell_keys());
            sh.wait_for("Ctrl+Shift+Z to redo the deletion", Duration::from_secs(10), |s| s.reported("echo typd"));
            "echo typd"
        } else {
            "echo typed"
        };
        // Clearing the terminal keeps the line (#486).
        sh.out.lock().unwrap().clear();
        sh.send(LineEdit::ClearScreen.powershell_keys());
        sh.send(LineEdit::Report.powershell_keys());
        sh.wait_for("the line after clearing the screen", Duration::from_secs(10), |s| s.reported(expected_after_undo_redo));
        sh.out.lock().unwrap().clear();
        sh.send(LineEdit::Clear.powershell_keys());
        sh.send(LineEdit::Report.powershell_keys());
        sh.wait_for("the cleared line", Duration::from_secs(10), |s| s.reported(""));
        // Clearing everything empties the line too.
        sh.send(b"echo gone");
        std::thread::sleep(Duration::from_millis(300));
        sh.out.lock().unwrap().clear();
        sh.send(LineEdit::ClearAll.powershell_keys());
        sh.send(LineEdit::Report.powershell_keys());
        sh.wait_for("the line after clearing everything", Duration::from_secs(10), |s| s.reported(""));
        // Ctrl+D on the empty line ends the shell promptly, as in zsh (#447).
        sh.out.lock().unwrap().clear();
        sh.send(b"\x04");
        let exited = sh.exits_within(Duration::from_secs(10));
        assert!(exited.is_some(), "{ps}: still running after Ctrl+D; printed {:?}", sh.output());
    }
}

#[test]
fn reload_preserves_prompt_plugin() {
    let shells = all_powershells();
    if shells.is_empty() {
        eprintln!("PowerShell not installed; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(tmp.path());
    let bin_dir = tmp.path().join("mock-bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let mock_src = tmp.path().join("mock_starship.rs");
    // It says its version: an older Starship (or one that doesn't say) turns the prompt plugin off (#602).
    std::fs::write(
        &mock_src,
        "fn main() { if std::env::args().nth(1).as_deref() == Some(\"--version\") { println!(\"starship 1.24.0\"); return; } \
         println!(\"function global:prompt {{ 'STARSHIP_MOCK> ' }}\"); }\n",
    )
    .unwrap();
    let mock_exe = bin_dir.join("starship.exe");
    let compile = Command::new("rustc").arg(&mock_src).arg("-o").arg(&mock_exe).output().expect("run rustc");
    assert!(compile.status.success(), "rustc failed: {}", String::from_utf8_lossy(&compile.stderr));

    let mut host = HostSettings::default();
    host.shell.program = Some(shells[0].clone());
    let eff = Effective::plain(host);
    let launcher = Launcher::new(Some(dirs.clone()), None);
    let launch = launcher.launch(&eff);
    assert!(launch.managed);

    let init = dirs.pwsh_dir().join("init.ps1");
    let script = format!(
        ". '{}'; \
         $before = prompt; \
         goatty-reload; \
         $after = prompt; \
         Write-Output ('PROMPT_ID:' + $global:_goatty_prompt); \
         Write-Output ('BEFORE:' + $before); \
         Write-Output ('AFTER:' + $after)",
        init.to_string_lossy().replace('\'', "''"),
    );
    let orig_path = std::env::var_os("PATH").unwrap_or_default();
    let path_env = std::env::join_paths(std::iter::once(bin_dir).chain(std::env::split_paths(&orig_path))).unwrap();

    for ps in &shells {
        let out = Command::new(ps)
            .env("PATH", &path_env)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .output()
            .unwrap_or_else(|e| panic!("run {ps}: {e}"));
        assert!(out.status.success(), "{ps} stderr: {}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        let before = stdout.lines().find_map(|l| l.strip_prefix("BEFORE:")).unwrap_or("");
        let after = stdout.lines().find_map(|l| l.strip_prefix("AFTER:")).unwrap_or("");
        assert!(stdout.contains("PROMPT_ID:starship"), "{ps} lost $global:_goatty_prompt on reload: {stdout}");
        assert!(before.contains("STARSHIP_MOCK> "), "{ps} initial prompt failed: {stdout}");
        assert!(after.contains("STARSHIP_MOCK> "), "{ps} prompt was overwritten on reload: {stdout}");
    }
}

#[test]
fn share_history_imports_new_entries_without_writing_back() {
    use std::io::Write;

    let shells = all_powershells();
    if shells.is_empty() {
        eprintln!("PowerShell not installed; skipping");
        return;
    }

    for ps in &shells {
        let hist_tmp = tempfile::tempdir().unwrap();
        let hist_file = hist_tmp.path().join("ConsoleHost_history.txt");
        std::fs::write(&hist_file, "initial-cmd\r\n").unwrap();
        let hist_q = hist_file.to_string_lossy().replace('\'', "''");
        let profile = format!("Set-PSReadLineOption -HistorySavePath '{hist_q}' -HistorySaveStyle SaveIncrementally\n");

        let mut host = HostSettings::default();
        host.shell.program = Some(ps.clone());
        host.history.share_between_sessions = true;
        // Disable duplicate suppression so skipping our own command is verified directly.
        host.history.ignore_duplicates = false;

        let sh = ConptyShell::spawn_with(ps, host, &[], Some(&profile), false);

        // Simulate another running shell appending single-line and backtick-continued multi-line entries.
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&hist_file).unwrap();
            f.write_all(b"from-other-tab\r\necho line1`\r\necho line2\r\n").unwrap();
        }
        let len_before = std::fs::metadata(&hist_file).unwrap().len();

        // Trigger a prompt with a space-prefixed command (not saved to history) so `_goatty_hist_sync` runs.
        sh.out.lock().unwrap().clear();
        sh.send(b" Write-Output ('PI' + 'NG1')\r");
        sh.wait_for("prompt after peer append", Duration::from_secs(20), |s| s.output().contains("PING1") && s.term.line_editing());

        let len_after = std::fs::metadata(&hist_file).unwrap().len();
        assert_eq!(len_before, len_after, "{ps} wrote imported lines back to history file");

        // Verify imported single-line + multi-line entries are in PSReadLine memory and SaveStyle is restored.
        sh.out.lock().unwrap().clear();
        sh.send(
            b" $i = @([Microsoft.PowerShell.PSConsoleReadLine]::GetHistoryItems() | ForEach-Object { $_.CommandLine }); \
               Write-Output ('RE' + 'S1:' + (Get-PSReadLineOption).HistorySaveStyle + ':' + ($i -contains 'from-other-tab') + ':' + ($i -contains \"echo line1`necho line2\"))\r",
        );
        sh.wait_for("imported history check", Duration::from_secs(20), |s| {
            s.output().contains("RES1:SaveIncrementally:True:True") && s.term.line_editing()
        });

        // Run a command in this session and verify `_goatty_hist_sync` skips our own written line.
        sh.out.lock().unwrap().clear();
        sh.send(b"$null = 'own-cmd-483'\r");
        sh.wait_for("own command saved", Duration::from_secs(20), |s| {
            std::fs::read_to_string(&hist_file).unwrap_or_default().contains("own-cmd-483") && s.term.line_editing()
        });
        sh.out.lock().unwrap().clear();
        sh.send(
            b" $n = (@([Microsoft.PowerShell.PSConsoleReadLine]::GetHistoryItems() | Where-Object { $_.CommandLine -eq '$null = ''own-cmd-483''' })).Count; \
               Write-Output ('OW' + 'N:' + $n)\r",
        );
        sh.wait_for("own command not duplicated", Duration::from_secs(20), |s| s.output().contains("OWN:1"));
    }
}

#[test]
fn command_correction_off_by_default_and_matches_when_enabled() {
    let shells = all_powershells();
    if shells.is_empty() {
        eprintln!("PowerShell not installed; skipping");
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let extra_bin = tmp.path().join("extra-bin");
    std::fs::create_dir_all(&extra_bin).unwrap();
    let mock_src = tmp.path().join("qxtoolprobe.rs");
    std::fs::write(&mock_src, "fn main() { println!(\"TOOL_OK\"); }\n").unwrap();
    let mock_exe = extra_bin.join("qxtoolprobe.exe");
    let compile = Command::new("rustc").arg(&mock_src).arg("-o").arg(&mock_exe).output().expect("run rustc");
    assert!(compile.status.success(), "rustc failed: {}", String::from_utf8_lossy(&compile.stderr));

    for ps in &shells {
        // 1. Off by default: CommandNotFoundAction stays unset.
        let tmp_off = tempfile::tempdir().unwrap();
        let dirs_off = Dirs::under(tmp_off.path());
        let mut host_off = HostSettings::default();
        host_off.shell.program = Some(ps.clone());
        let launch_off = Launcher::new(Some(dirs_off.clone()), None).launch(&Effective::plain(host_off));
        assert!(launch_off.managed);
        let init_off = dirs_off.pwsh_dir().join("init.ps1");
        let off_script = format!(
            ". '{}'; Write-Output ('OFF:' + $global:_goatty_correct + ':' + ($null -eq $ExecutionContext.InvokeCommand.CommandNotFoundAction))",
            init_off.to_string_lossy().replace('\'', "''"),
        );
        let out = Command::new(ps)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &off_script])
            .output()
            .unwrap_or_else(|e| panic!("run {ps}: {e}"));
        assert!(out.status.success(), "{ps} stderr: {}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert!(stdout.contains("OFF:False:True"), "{ps} expected correction off by default: {stdout}");

        // 2. Enabled: CommandNotFoundAction is set, matcher finds typos, skips `_` and paths,
        //    refreshes on PATH change, and `goatty-reload` preserves/restores a prior handler.
        let tmp_on = tempfile::tempdir().unwrap();
        let dirs_on = Dirs::under(tmp_on.path());
        let mut host_on = HostSettings::default();
        host_on.shell.program = Some(ps.clone());
        host_on.shell.correct_commands = true;
        let launcher_on = Launcher::new(Some(dirs_on.clone()), None);
        let launch_on = launcher_on.launch(&Effective::plain(host_on));
        assert!(launch_on.managed);
        let init_on = dirs_on.pwsh_dir().join("init.ps1");
        let settings_on = dirs_on.pwsh_dir().join("settings.ps1");
        let extra_q = extra_bin.to_string_lossy().replace('\'', "''");
        let init_q = init_on.to_string_lossy().replace('\'', "''");
        let settings_q = settings_on.to_string_lossy().replace('\'', "''");
        let on_script = format!(
            "$prior = {{ param($n, $e) $global:_prior_seen = $n }}; \
             $ExecutionContext.InvokeCommand.CommandNotFoundAction = $prior; \
             $priorDel = $ExecutionContext.InvokeCommand.CommandNotFoundAction; \
             . '{init_q}'; \
             function global:goattyprobe {{ 'ok' }}; \
             function global:_goatty_hidden {{ 'ok' }}; \
             $onSet = ($null -ne $ExecutionContext.InvokeCommand.CommandNotFoundAction) -and (-not [object]::ReferenceEquals($ExecutionContext.InvokeCommand.CommandNotFoundAction, $priorDel)); \
             $m1 = _goatty_correct_find 'goattyprboe'; \
             $m2 = _goatty_correct_find 'goattyprbe'; \
             $mSkipUnder = _goatty_correct_find '_goatty_hidde'; \
             $mSkipPath = _goatty_correct_find '.\\goattyprboe'; \
             $mNone = _goatty_correct_find 'zzzzzzzzzz'; \
             $beforePath = _goatty_correct_find 'qxtoolprbe'; \
             $env:PATH = \"$env:PATH;{extra_q}\"; \
             $afterPath = _goatty_correct_find 'qxtoolprbe'; \
             goatty-reload; \
             $prevKept = [object]::ReferenceEquals($global:_goatty_prev_cnf, $priorDel); \
             $txt = [System.IO.File]::ReadAllText('{settings_q}').Replace(\", 'correct'\", ''); \
             [System.IO.File]::WriteAllText('{settings_q}', $txt, (New-Object System.Text.UTF8Encoding($true))); \
             goatty-reload; \
             $restored = [object]::ReferenceEquals($ExecutionContext.InvokeCommand.CommandNotFoundAction, $priorDel); \
             Write-Output (\"RES:$onSet|$m1|$m2|$mSkipUnder|$mSkipPath|$mNone|$beforePath|$afterPath|$prevKept|$restored\")"
        );
        let out = Command::new(ps)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &on_script])
            .output()
            .unwrap_or_else(|e| panic!("run {ps}: {e}"));
        assert!(out.status.success(), "{ps} stderr: {}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert!(
            stdout.contains("RES:True|goattyprobe|goattyprobe|||||qxtoolprobe|True|True"),
            "{ps} unexpected correction matcher/reload output: {stdout}"
        );
    }
}

#[test]
fn suffix_alias_runs_a_typed_file_name() {
    let shells = all_powershells();
    if shells.is_empty() {
        eprintln!("PowerShell not installed; skipping");
        return;
    }

    let profile = "function global:suffixprobe { param($f, $x) Write-Output ('SUF' + 'FIX:' + (Split-Path -Leaf $f) + ':' + $x) }\n";
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("notes.gtxt"), "x").unwrap();
    let work_q = work.path().to_string_lossy().replace('\'', "''");

    for ps in &shells {
        let mut host = HostSettings::default();
        host.shell.program = Some(ps.clone());
        host.suffix_aliases.insert("gtxt".into(), UserAlias::new("suffixprobe"));
        let sh = ConptyShell::spawn_with(ps, host, &[], Some(profile), true);
        sh.send(format!("Set-Location -LiteralPath '{work_q}'\r").as_bytes());
        sh.wait_for("cd", Duration::from_secs(20), |s| s.term.line_editing());

        // A bare file name that exists runs the alias with its full path and the other arguments.
        sh.out.lock().unwrap().clear();
        sh.send(b"notes.gtxt more\r");
        sh.wait_for("suffix alias output", Duration::from_secs(20), |s| s.output().contains("SUFFIX:notes.gtxt:more"));

        // A file that isn't there stays PowerShell's ordinary error.
        sh.out.lock().unwrap().clear();
        sh.send(b"missing.gtxt\r");
        sh.wait_for("not recognized", Duration::from_secs(20), |s| {
            let o = s.output();
            o.contains("not recognized") || o.contains("CommandNotFoundException")
        });
        assert!(!sh.output().contains("SUFFIX:"), "{ps} ran the suffix alias for a missing file");
    }
}

#[test]
fn command_correction_prompts_and_runs_on_yes() {
    let shells = all_powershells();
    if shells.is_empty() {
        eprintln!("PowerShell not installed; skipping");
        return;
    }

    let profile = "function global:goattyprobe { param($a) Write-Output ('PR' + 'OBED:' + $a) }\n";

    for ps in &shells {
        let mut host = HostSettings::default();
        host.shell.program = Some(ps.clone());
        host.shell.correct_commands = true;

        let sh = ConptyShell::spawn_with(ps, host, &[], Some(profile), true);

        // Mistyped command + `y` runs the corrected command with its original arguments.
        sh.out.lock().unwrap().clear();
        sh.send(b"goattyprboe ok-arg\r");
        sh.wait_for("correction prompt (accept)", Duration::from_secs(20), |s| {
            let o = s.output();
            o.contains("goattyprobe") && o.contains("instead? [Y/n]")
        });
        sh.send(b"y");
        sh.wait_for("corrected command output", Duration::from_secs(20), |s| s.output().contains("PROBED:ok-arg") && s.term.line_editing());

        // Mistyped command + `n` declines without running or re-prompting.
        sh.out.lock().unwrap().clear();
        sh.send(b"goattyprboe nope-arg\r");
        sh.wait_for("correction prompt (decline)", Duration::from_secs(20), |s| {
            let o = s.output();
            o.contains("goattyprobe") && o.contains("instead? [Y/n]")
        });
        sh.send(b"n");
        sh.wait_for("return to prompt after decline", Duration::from_secs(20), |s| {
            s.output().contains("instead? [Y/n] n") && s.term.line_editing()
        });
        let declined = sh.output();
        assert!(!declined.contains("PROBED:nope-arg"), "{ps} ran command despite 'n': {declined}");
        assert_eq!(declined.matches("instead? [Y/n]").count(), 1, "{ps} prompted more than once: {declined}");
    }
}

/// `shell.editor` (#479): init.ps1 sets `$env:EDITOR`/`$env:VISUAL` only when it's set.
#[test]
fn editor_setting_sets_editor_and_visual() {
    let shells = all_powershells();
    if shells.is_empty() {
        eprintln!("PowerShell not installed; skipping");
        return;
    }
    for ps in &shells {
        for (editor, want) in [(None, "EDITOR:from-env|from-env"), (Some("code --wait"), "EDITOR:code --wait|code --wait")] {
            let tmp = tempfile::tempdir().unwrap();
            let dirs = Dirs::under(tmp.path());
            let mut host = HostSettings::default();
            host.shell.program = Some(ps.clone());
            host.shell.editor = editor.map(str::to_owned);
            let launch = Launcher::new(Some(dirs.clone()), None).launch(&Effective::plain(host));
            assert!(launch.managed);
            let init = dirs.pwsh_dir().join("init.ps1");
            let script =
                format!(". '{}'; Write-Output ('EDITOR:' + $env:EDITOR + '|' + $env:VISUAL)", init.to_string_lossy().replace('\'', "''"),);
            let out = Command::new(ps)
                .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
                .env("EDITOR", "from-env")
                .env("VISUAL", "from-env")
                .output()
                .unwrap_or_else(|e| panic!("run {ps}: {e}"));
            assert!(out.status.success(), "{ps} stderr: {}", String::from_utf8_lossy(&out.stderr));
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(stdout.contains(want), "{ps} {editor:?}: {stdout}");
        }
    }
}

/// #655: plugins' Windows scripts are `.ps1` files, which PowerShell runs by
/// name: goatty's lookup finds them too (before a `.cmd` of the same name), so
/// plugins that need one (`requires.commands`) aren't turned off.
#[test]
fn goattys_lookup_finds_ps1_scripts_by_name() {
    let Some(ps) = pwsh() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(tmp.path());
    let sys = tmp.path().join("sysbin");
    std::fs::create_dir_all(&sys).unwrap();
    std::fs::write(sys.join("goatty-test-gw.ps1"), "Write-Output gw\r\n").unwrap();
    std::fs::write(sys.join("goatty-test-gw.cmd"), "@echo cmd\r\n").unwrap();

    let mut host = HostSettings::default();
    host.shell.program = Some(ps);
    let mut launch = Launcher::new(Some(dirs.clone()), None).launch(&Effective::plain(host));
    assert!(launch.managed, "{launch:?}");
    launch.env.push(("PATH".into(), format!("{};{}", sys.display(), std::env::var("PATH").unwrap_or_default())));
    let probe = "Write-Output \"gw=[$(_goatty_which 'goatty-test-gw')] src=[$(_goatty_cmd_src 'goatty-test-gw')]\"";
    let ran = doctor::run(&launch, probe, Duration::from_secs(30)).expect("run probe");
    let found = sys.join("goatty-test-gw.ps1").display().to_string();
    assert!(ran.report.contains(&format!("gw=[{found}] src=[{found}]")), "{:?}", ran.report);
}

/// #602: a system fzf older than goatty's plugin needs (0.48) gives way to
/// goatty's own copy, whose folder goes first on PATH; without one, the fzf
/// plugin stays off. The version is asked once, then read from the cache.
#[test]
fn a_too_old_system_fzf_gives_way_to_goattys_copy() {
    let Some(ps) = pwsh() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(tmp.path());
    let sys = tmp.path().join("sysbin");
    std::fs::create_dir_all(&sys).unwrap();
    let calls = tmp.path().join("fzf-calls");
    std::fs::write(sys.join("fzf.cmd"), format!("@echo %*>>\"{}\"\r\n@echo 0.44.1 (scoop)\r\n", calls.display())).unwrap();

    let mut host = HostSettings::default();
    host.shell.program = Some(ps);
    let eff = Effective::plain(host);
    let mut launch = Launcher::new(Some(dirs.clone()), None).launch(&eff);
    assert!(launch.managed, "{launch:?}");
    launch.env.push(("PATH".into(), format!("{};{}", sys.display(), std::env::var("PATH").unwrap_or_default())));
    let probe = "Write-Output \"fzf=[$(_goatty_which 'fzf')] old=[$($_goatty_too_old['fzf'])] state=[$($_goatty_state['fzf'])]\"";

    let ran = doctor::run(&launch, probe, Duration::from_secs(30)).expect("run probe");
    assert!(ran.report.contains("old=[0.44.1] state=[missing]"), "{:?}", ran.report);
    let ran = doctor::run(&launch, probe, Duration::from_secs(30)).expect("run probe");
    assert!(ran.report.contains("old=[0.44.1]"), "{:?}", ran.report);
    assert_eq!(std::fs::read_to_string(&calls).unwrap().trim(), "--version", "asked once, then read from the versions file");

    // goatty's copy: tools\fzf\<version>\fzf.exe, hard-linked as bin\fzf.exe with its owner file.
    let own = dirs.tools_dir().join("fzf").join("0.74.5");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("fzf.exe"), b"managed").unwrap();
    std::fs::create_dir_all(dirs.bin_dir()).unwrap();
    std::fs::hard_link(own.join("fzf.exe"), dirs.bin_dir().join("fzf.exe")).unwrap();
    std::fs::write(dirs.bin_dir().join(".fzf.exe.goatty"), "fzf\n0.74.5\n").unwrap();
    let ran = doctor::run(&launch, probe, Duration::from_secs(30)).expect("run probe");
    // PATHEXT's case: `fzf.EXE`.
    let want = format!("fzf=[{}] old=[] state=[ok", own.join("fzf.exe").display()).to_lowercase();
    assert!(ran.report.to_lowercase().contains(&want), "{:?}", ran.report);
}
