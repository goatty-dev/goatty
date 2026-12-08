//! The editors `shell.editor` offers (#479): which of the well-known ones
//! are installed on this host, found on the PATH a new managed shell gets.

use goatty_config::HostSettings;
use serde::{Deserialize, Serialize};

use crate::dirs::Dirs;

/// A well-known editor: what `EDITOR`/`VISUAL` is set to when it's picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    /// The command line, with the flag GUI editors need to wait until the
    /// file is closed (else `git commit` and edit-command-line return at once).
    pub command: &'static str,
    pub name: &'static str,
    /// Opens a window of its own instead of running in the terminal.
    pub gui: bool,
    /// Only offered on Windows.
    pub windows_only: bool,
}

const fn k(command: &'static str, name: &'static str, gui: bool, windows_only: bool) -> Known {
    Known { command, name, gui, windows_only }
}

/// In the order the settings window lists them: easy ones first.
pub const KNOWN: &[Known] = &[
    k("nano", "nano", false, false),
    k("micro", "micro", false, false),
    k("hx", "Helix", false, false),
    k("nvim", "Neovim", false, false),
    k("vim", "Vim", false, false),
    k("vi", "vi", false, false),
    k("emacs -nw", "Emacs", false, false),
    k("code --wait", "Visual Studio Code", true, false),
    k("zed --wait", "Zed", true, false),
    k("subl -w", "Sublime Text", true, false),
    k("notepad", "Notepad", true, true),
    k("notepad++ -multiInst -notabbar -nosession", "Notepad++", true, true),
];

impl Known {
    /// The program the command line runs.
    pub fn program(&self) -> &'static str {
        self.command.split_whitespace().next().unwrap_or(self.command)
    }

    /// The known editor `command` picks, when it's one of them.
    pub fn of(command: &str) -> Option<&'static Known> {
        let words: Vec<&str> = command.split_whitespace().collect();
        KNOWN.iter().find(|k| k.command.split_whitespace().eq(words.iter().copied()))
    }

    /// The editors offered on a host (`windows`: the host runs Windows).
    pub fn offered(windows: bool) -> impl Iterator<Item = &'static Known> {
        KNOWN.iter().filter(move |k| windows || !k.windows_only)
    }
}

/// A known editor and whether this host has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Editor {
    /// [`Known::command`].
    pub command: String,
    /// Where the program is, when it's installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// The editors offered on this host and where each is installed.
pub fn detect(dirs: &Dirs, settings: &HostSettings) -> Vec<Editor> {
    let path = crate::snippets::managed_path(dirs, settings);
    detect_in(&path)
}

pub(crate) fn detect_in(path: &str) -> Vec<Editor> {
    Known::offered(cfg!(windows))
        .map(|k| Editor {
            command: k.command.to_owned(),
            path: crate::snippets::find_in(path, k.program()).map(|p| p.to_string_lossy().into_owned()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_editors_match_their_command_lines() {
        assert_eq!(Known::of("code --wait").map(|k| k.name), Some("Visual Studio Code"));
        assert_eq!(Known::of("  emacs   -nw ").map(|k| k.name), Some("Emacs"));
        assert_eq!(Known::of("code"), None, "without --wait it's a custom command line");
        assert_eq!(Known::of("nano").unwrap().program(), "nano");
        assert!(KNOWN.iter().filter(|k| k.gui && !k.windows_only).all(|k| k.command.contains(" -")), "GUI editors wait");
        assert!(Known::offered(false).all(|k| !k.windows_only));
        assert!(Known::offered(true).any(|k| k.command == "notepad"));
    }

    #[cfg(unix)]
    #[test]
    fn detects_installed_editors_on_the_path() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        for name in ["micro", "code"] {
            let p = tmp.path().join(name);
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Not executable: not an editor.
        std::fs::write(tmp.path().join("nano"), "").unwrap();
        let found = detect_in(&tmp.path().to_string_lossy());
        let installed: Vec<&str> = found.iter().filter(|e| e.path.is_some()).map(|e| e.command.as_str()).collect();
        assert_eq!(installed, ["micro", "code --wait"]);
        assert_eq!(found.len(), Known::offered(false).count(), "every offered editor is listed");
    }
}
