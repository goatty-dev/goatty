//! What keeps goatty's shell out of other terminals although its line is in
//! place (#485), for the settings window and `goattyd shell everywhere`:
//!
//! - Unix: the login shell isn't zsh. Other terminals, tmux and SSH logins
//!   start the login shell (bash on most distributions), which never reads
//!   `.zshenv`.
//! - Windows: Windows Terminal's or VS Code's default profile isn't
//!   PowerShell (Command Prompt, Git Bash, WSL), or only Windows PowerShell
//!   5.1 (or an old PowerShell 6) is installed.
//!
//! Read only. goatty says how to change these and never does it itself: it
//! never changes the login shell or `/etc/shells`, never runs sudo, and never
//! edits another program's settings.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// One thing to fix by hand, for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hint {
    /// One sentence: what's wrong and what it means.
    pub message: String,
    /// Lines to copy, in order: commands for the user to run themselves, or
    /// a setting to put in a file.
    #[serde(default)]
    pub code: Vec<String>,
    /// A short note under them.
    #[serde(default)]
    pub note: Option<String>,
}

/// The login shell (`login`, from passwd or `$SHELL`) isn't zsh: how to make
/// `zsh` (the one goatty hooks) the login shell. `files`: where goatty's line
/// goes, for people. `etc_shells`: the text of `/etc/shells` (`None`: there
/// isn't one, or it can't be read). `nixos`: the user's name on NixOS, where
/// the login shell is set in the system configuration.
pub fn login_shell(login: Option<&str>, zsh: &str, files: &str, etc_shells: Option<&str>, nixos: Option<&str>) -> Option<Hint> {
    let login = login.filter(|l| !l.is_empty() && !crate::launch::is_zsh(l))?;
    let name = Path::new(login).file_name().map_or_else(|| login.to_owned(), |n| n.to_string_lossy().into_owned());
    let message = format!("Your login shell is {name}, so other terminals, tmux and SSH logins start {name}, which never reads {files}.");
    if let Some(user) = nixos {
        return Some(Hint {
            message,
            code: vec!["programs.zsh.enable = true;".to_owned(), format!("users.users.{}.shell = pkgs.zsh;", nix_name(user))],
            note: Some(
                "On NixOS the login shell is set in configuration.nix: add these lines, then run nixos-rebuild switch and log in again."
                    .to_owned(),
            ),
        });
    }
    let listed = etc_shells.map(|t| listed_as(zsh, t));
    let (code, note) = match listed {
        Some(Some(entry)) => (
            vec![format!("chsh -s {}", sh_word(&entry))],
            "Run it in a terminal yourself (goatty never changes your login shell). It applies from your next login.".to_owned(),
        ),
        Some(None) => (
            vec![format!("echo {} | sudo tee -a /etc/shells", sh_word(zsh)), format!("chsh -s {}", sh_word(zsh))],
            format!(
                "chsh only accepts shells listed in /etc/shells, and {zsh} isn't (common for a Nix or Homebrew zsh), so the first line adds it. Run them yourself (goatty never changes these). It applies from your next login."
            ),
        ),
        None => (
            vec![format!("chsh -s {}", sh_word(zsh))],
            "Run it in a terminal yourself (goatty never changes your login shell). It applies from your next login.".to_owned(),
        ),
    };
    Some(Hint { message, code, note: Some(note) })
}

/// How `/etc/shells` (`text`) lists `zsh`: the same path, or another path to
/// the same file (`/bin/zsh` for `/usr/bin/zsh` on a merged `/usr`). `chsh`
/// compares the text, so the entry is what it must be given.
fn listed_as(zsh: &str, text: &str) -> Option<String> {
    let entries: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    if entries.contains(&zsh) {
        return Some(zsh.to_owned());
    }
    let real = std::fs::canonicalize(zsh).ok()?;
    entries.into_iter().find(|e| std::fs::canonicalize(e).is_ok_and(|p| p == real)).map(str::to_owned)
}

/// `s` as one shell word: as it is when that's safe, else single-quoted.
fn sh_word(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/-+@%,:".contains(&b)) {
        s.to_owned()
    } else {
        crate::zsh::quote(s)
    }
}

/// A user name as a Nix attribute name (quoted when it isn't a plain one).
fn nix_name(user: &str) -> String {
    let plain = user.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && user.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '\''));
    if plain { user.to_owned() } else { format!("{user:?}") }
}

/// Windows: what keeps goatty's PowerShell out of other terminals for the
/// user whose home is `home`. `pwsh`: PowerShell 7's `pwsh.exe` when it's
/// installed (`None`: only Windows PowerShell 5.1).
pub fn windows(home: &Path, pwsh: Option<&str>) -> Vec<Hint> {
    let local = home.join("AppData").join("Local");
    let terminals = [
        local.join("Packages").join("Microsoft.WindowsTerminal_8wekyb3d8bbwe").join("LocalState").join("settings.json"),
        local.join("Packages").join("Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe").join("LocalState").join("settings.json"),
        // The unpackaged (portable, scoop) Windows Terminal.
        local.join("Microsoft").join("Windows Terminal").join("settings.json"),
    ];
    let mut hints: Vec<Hint> = Vec::new();
    // The first one that says something: installed side by side, they're usually set alike.
    hints.extend(terminals.iter().find_map(|f| std::fs::read_to_string(f).ok().and_then(|t| windows_terminal(&t))));
    let vscode = home.join("AppData").join("Roaming").join("Code").join("User").join("settings.json");
    hints.extend(std::fs::read_to_string(vscode).ok().and_then(|t| vscode_profile(&t)));
    hints.extend(powershell_version(pwsh));
    hints
}

/// Whether a profile (its command line, name or the source that made it)
/// starts PowerShell.
fn starts_powershell(commandline: Option<&str>, name: Option<&str>, source: Option<&str>) -> bool {
    let has = |s: Option<&str>| s.is_some_and(|s| ["pwsh", "powershell"].iter().any(|p| s.to_ascii_lowercase().contains(p)));
    has(commandline) || has(name) || source.is_some_and(|s| s.eq_ignore_ascii_case("Windows.Terminal.PowershellCore"))
}

/// Windows Terminal's default profile, from its `settings.json` (`text`),
/// when it isn't PowerShell. Without a default profile, or one goatty can't
/// find, it says nothing.
pub fn windows_terminal(text: &str) -> Option<Hint> {
    let v = jsonc(text)?;
    let default = v.get("defaultProfile")?.as_str()?;
    // `profiles` is `{ "defaults": …, "list": [ … ] }`, or the list itself in old files.
    let profiles = v.get("profiles").and_then(|p| p.get("list").or(Some(p))).and_then(|l| l.as_array())?;
    let profile = profiles.iter().find(|p| {
        p.get("guid").and_then(|g| g.as_str()).is_some_and(|g| g.eq_ignore_ascii_case(default))
            || p.get("name").and_then(|n| n.as_str()) == Some(default)
    })?;
    let s = |k: &str| profile.get(k).and_then(|x| x.as_str());
    if starts_powershell(s("commandline"), s("name"), s("source")) {
        return None;
    }
    let name = s("name").unwrap_or(default);
    Some(Hint {
        message: format!("Windows Terminal opens \"{name}\" by default, so its new tabs start without goatty's shell."),
        code: Vec::new(),
        note: Some("To change it, open Windows Terminal's Settings → Startup → Default profile and pick PowerShell.".to_owned()),
    })
}

/// VS Code's default terminal profile on Windows, from its user
/// `settings.json` (`text`), when it isn't PowerShell. Not set: VS Code
/// starts PowerShell.
pub fn vscode_profile(text: &str) -> Option<Hint> {
    let v = jsonc(text)?;
    let name = v.get("terminal.integrated.defaultProfile.windows")?.as_str()?;
    // A profile of the user's own: what it starts.
    let own = v.get("terminal.integrated.profiles.windows").and_then(|p| p.get(name));
    let path = own.and_then(|p| p.get("path")).and_then(|p| match p {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Array(a) => a.first().and_then(|s| s.as_str()).map(str::to_owned),
        _ => None,
    });
    let source = own.and_then(|p| p.get("source")).and_then(|s| s.as_str());
    let powershell = match (path.as_deref(), source) {
        (None, None) => starts_powershell(None, Some(name), None),
        (path, source) => starts_powershell(path, None, None) || source.is_some_and(|s| s.eq_ignore_ascii_case("PowerShell")),
    };
    if powershell {
        return None;
    }
    Some(Hint {
        message: format!("VS Code opens \"{name}\" in its terminal by default, so it starts without goatty's shell."),
        code: vec![r#""terminal.integrated.defaultProfile.windows": "PowerShell""#.to_owned()],
        note: Some(
            "Put this in VS Code's settings.json instead of the line there now, or pick PowerShell with the command Terminal: Select Default Profile."
                .to_owned(),
        ),
    })
}

/// PowerShell 7 isn't installed (only Windows PowerShell 5.1), or the
/// `pwsh.exe` found is an old PowerShell 6 (`…\PowerShell\6\pwsh.exe`).
pub fn powershell_version(pwsh: Option<&str>) -> Option<Hint> {
    let install = || vec!["winget install --id Microsoft.PowerShell --source winget".to_owned()];
    let note = || Some("It installs next to Windows PowerShell 5.1, and goatty uses it from then on.".to_owned());
    let Some(pwsh) = pwsh else {
        return Some(Hint {
            message:
                "Only Windows PowerShell 5.1 is installed. goatty's shell is made and tested for PowerShell 7, which is faster and current."
                    .to_owned(),
            code: install(),
            note: note(),
        });
    };
    // The folder it's installed in is named after the major version ("6", "7-preview").
    let folder = pwsh.rsplit(['\\', '/']).nth(1)?;
    let major: u32 = folder.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
    (major < 7).then(|| Hint {
        message: format!("PowerShell {major} is out of support. goatty's shell is made and tested for PowerShell 7."),
        code: install(),
        note: note(),
    })
}

/// JSON with comments and trailing commas, as Windows Terminal and VS Code
/// write their settings.
fn jsonc(text: &str) -> Option<serde_json::Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // Comments out (a space instead, so tokens stay apart).
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            plain.push(c);
            match c {
                '\\' => plain.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                plain.push(c);
            }
            ('/', Some('/')) => {
                while chars.next_if(|&n| n != '\n').is_some() {}
                plain.push(' ');
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for n in chars.by_ref() {
                    if last == '*' && n == '/' {
                        break;
                    }
                    last = n;
                }
                plain.push(' ');
            }
            _ => plain.push(c),
        }
    }
    // Trailing commas out.
    let mut out = String::with_capacity(plain.len());
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in plain.char_indices() {
        if in_string {
            in_string = escaped || c != '"';
            escaped = !escaped && c == '\\';
        } else if c == '"' {
            in_string = true;
        } else if c == ',' && plain[i + 1..].trim_start().starts_with(['}', ']']) {
            continue;
        }
        out.push(c);
    }
    serde_json::from_str(&out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_shell_that_isnt_zsh_says_how_to_change_it() {
        let shells = "# /etc/shells\n/bin/sh\n/bin/bash\n/usr/bin/zsh\n";
        assert_eq!(login_shell(Some("/usr/bin/zsh"), "/usr/bin/zsh", "~/.zshenv", Some(shells), None), None);
        assert_eq!(login_shell(Some("/bin/zsh"), "/opt/zsh/bin/zsh", "~/.zshenv", Some(shells), None), None, "any zsh reads .zshenv");
        assert_eq!(login_shell(None, "/usr/bin/zsh", "~/.zshenv", Some(shells), None), None, "unknown: nothing to say");

        let h = login_shell(Some("/bin/bash"), "/usr/bin/zsh", "~/.zshenv", Some(shells), None).unwrap();
        assert!(h.message.starts_with("Your login shell is bash, so") && h.message.ends_with("never reads ~/.zshenv."), "{}", h.message);
        assert_eq!(h.code, ["chsh -s /usr/bin/zsh"]);

        // A Nix or Homebrew zsh that /etc/shells doesn't list: the line that adds it first.
        let h = login_shell(Some("/usr/bin/fish"), "/home/u/.nix-profile/bin/zsh", "~/.zshenv", Some(shells), None).unwrap();
        assert!(h.message.contains("is fish"), "{}", h.message);
        assert_eq!(h.code, ["echo /home/u/.nix-profile/bin/zsh | sudo tee -a /etc/shells", "chsh -s /home/u/.nix-profile/bin/zsh"]);
        assert!(h.note.unwrap().contains("/etc/shells"));

        // No /etc/shells: only chsh. Odd paths are quoted.
        let h = login_shell(Some("/bin/bash"), "/opt/my zsh/zsh", "~/.zshenv", None, None).unwrap();
        assert_eq!(h.code, ["chsh -s '/opt/my zsh/zsh'"]);

        // NixOS: the system configuration, not chsh.
        let h =
            login_shell(Some("/run/current-system/sw/bin/bash"), "/run/current-system/sw/bin/zsh", "~/.zshenv", Some(shells), Some("u"))
                .unwrap();
        assert_eq!(h.code, ["programs.zsh.enable = true;", "users.users.u.shell = pkgs.zsh;"]);
        assert_eq!(nix_name("first.last"), r#""first.last""#);
    }

    #[cfg(unix)]
    #[test]
    fn etc_shells_may_list_another_path_to_the_same_zsh() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("zsh");
        std::fs::write(&real, "").unwrap();
        let link = tmp.path().join("link-zsh");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let shells = format!("/bin/sh\n{}\n", real.display());
        let h = login_shell(Some("/bin/bash"), &link.to_string_lossy(), "~/.zshenv", Some(&shells), None).unwrap();
        assert_eq!(h.code, [format!("chsh -s {}", real.display())], "chsh gets the listed spelling, no sudo");
    }

    #[test]
    fn jsonc_takes_comments_and_trailing_commas() {
        let v = jsonc("\u{feff}{\n// a comment\n\"a\": \"http://x/*not*/\", /* block */ \"b\": [1, 2,],\n\"c\": \"q\\\"//\",\n}").unwrap();
        assert_eq!(v["a"], "http://x/*not*/");
        assert_eq!(v["b"], serde_json::json!([1, 2]));
        assert_eq!(v["c"], "q\"//");
        assert_eq!(jsonc("{\"a\": \"x,}\"}").unwrap()["a"], "x,}");
    }

    #[test]
    fn windows_terminals_default_profile() {
        let settings = |default: &str| {
            format!(
                r#"{{
    "$schema": "https://aka.ms/terminal-profiles-schema",
    "defaultProfile": "{default}",
    "profiles": {{
        "defaults": {{}},
        "list": [
            // The generated ones.
            {{ "guid": "{{61c54bbd-c2c6-5271-96e7-009a87ff44bf}}", "name": "Windows PowerShell", "commandline": "%SystemRoot%\\System32\\WindowsPowerShell\\v1.0\\powershell.exe", }},
            {{ "guid": "{{0caa0dad-35be-5f56-a8ff-afceeeaa6101}}", "name": "Command Prompt", "commandline": "%SystemRoot%\\System32\\cmd.exe" }},
            {{ "guid": "{{574e775e-4f2a-5b96-ac1e-a2962a402336}}", "name": "PowerShell", "source": "Windows.Terminal.PowershellCore" }},
            {{ "guid": "{{2c4de342-38b7-51cf-b940-2309a097f518}}", "name": "Ubuntu", "source": "Windows.Terminal.Wsl" }},
        ],
    }},
}}"#
            )
        };
        assert_eq!(windows_terminal(&settings("{61c54bbd-c2c6-5271-96e7-009a87ff44bf}")), None);
        assert_eq!(windows_terminal(&settings("{574E775E-4F2A-5B96-AC1E-A2962A402336}")), None, "PowerShell 7, any case");
        assert_eq!(windows_terminal(&settings("PowerShell")), None, "by name");
        let h = windows_terminal(&settings("{0caa0dad-35be-5f56-a8ff-afceeeaa6101}")).unwrap();
        assert!(h.message.contains("\"Command Prompt\""), "{}", h.message);
        assert!(windows_terminal(&settings("{2c4de342-38b7-51cf-b940-2309a097f518}")).unwrap().message.contains("Ubuntu"));
        assert_eq!(windows_terminal(&settings("{00000000-0000-0000-0000-000000000000}")), None, "a profile goatty can't find");
        assert_eq!(windows_terminal("{}"), None);
        assert_eq!(windows_terminal("not json"), None);
    }

    #[test]
    fn vscodes_default_profile() {
        assert_eq!(vscode_profile("{ \"editor.fontSize\": 14 }"), None, "not set: PowerShell");
        assert_eq!(vscode_profile("{ \"terminal.integrated.defaultProfile.windows\": \"PowerShell\" }"), None);
        let h = vscode_profile("{\n  // mine\n  \"terminal.integrated.defaultProfile.windows\": \"Command Prompt\",\n}").unwrap();
        assert!(h.message.contains("\"Command Prompt\""), "{}", h.message);
        assert_eq!(h.code, [r#""terminal.integrated.defaultProfile.windows": "PowerShell""#]);
        assert!(vscode_profile("{ \"terminal.integrated.defaultProfile.windows\": \"Git Bash\" }").is_some());
        // A profile of the user's own, by what it starts.
        let own = |path: &str| {
            format!(
                r#"{{ "terminal.integrated.defaultProfile.windows": "mine",
                     "terminal.integrated.profiles.windows": {{ "mine": {{ "path": {path} }} }} }}"#
            )
        };
        assert_eq!(vscode_profile(&own(r#""C:\\Program Files\\PowerShell\\7\\pwsh.exe""#)), None);
        assert_eq!(vscode_profile(&own(r#"["C:\\tools\\pwsh.exe", "C:\\other.exe"]"#)), None);
        assert!(vscode_profile(&own(r#""C:\\Windows\\System32\\cmd.exe""#)).is_some());
    }

    #[test]
    fn powershell_7_or_newer() {
        assert!(powershell_version(None).unwrap().message.contains("Only Windows PowerShell 5.1"));
        assert_eq!(powershell_version(Some(r"C:\Program Files\PowerShell\7\pwsh.exe")), None);
        assert_eq!(powershell_version(Some(r"C:\Program Files\PowerShell\7-preview\pwsh.exe")), None);
        assert_eq!(powershell_version(Some(r"C:\Users\u\scoop\apps\pwsh\current\pwsh.exe")), None, "unknown: nothing to say");
        let h = powershell_version(Some(r"C:\Program Files\PowerShell\6\pwsh.exe")).unwrap();
        assert!(h.message.starts_with("PowerShell 6 is out of support"), "{}", h.message);
        assert_eq!(h.code, ["winget install --id Microsoft.PowerShell --source winget"]);
    }

    #[test]
    fn windows_reads_the_files_under_home() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        assert!(windows(home, Some(r"C:\Program Files\PowerShell\7\pwsh.exe")).is_empty(), "nothing installed, nothing to say");
        let wt = home.join("AppData/Local/Microsoft/Windows Terminal");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(
            wt.join("settings.json"),
            r#"{ "defaultProfile": "cmd", "profiles": [ { "name": "cmd", "commandline": "cmd.exe" } ] }"#,
        )
        .unwrap();
        let code = home.join("AppData/Roaming/Code/User");
        std::fs::create_dir_all(&code).unwrap();
        std::fs::write(code.join("settings.json"), r#"{ "terminal.integrated.defaultProfile.windows": "Command Prompt" }"#).unwrap();
        let hints = windows(home, None);
        assert_eq!(hints.len(), 3, "{hints:?}");
        assert!(hints[0].message.starts_with("Windows Terminal") && hints[1].message.starts_with("VS Code"));
    }
}
