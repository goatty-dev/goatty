//! Files and folders dropped on a pane (#462): their paths, quoted for the
//! pane's shell, as the text that goes in at the cursor. Pure, so it's
//! tested without a window.

use std::path::Path;

/// How the pane's shell reads a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quoting {
    /// zsh, bash, fish and other POSIX-like shells: `'…'`, `'` as `'\''`.
    Posix,
    /// PowerShell: `'…'`, `'` as `''`.
    PowerShell,
    /// cmd: `"…"` (a Windows path can't contain `"`).
    Cmd,
}

/// The text a drop of `paths` inserts: each path quoted for `quoting` (only
/// when it needs it), separated by spaces, with a space after the last so
/// the next word can be typed right away. `wsl` turns Windows paths into the
/// distribution's view of them (`C:\x` → `/mnt/c/x`), for a pane in a WSL
/// distribution of this computer. Empty when there's nothing to insert.
pub fn dropped_text<P: AsRef<Path>>(paths: &[P], quoting: Quoting, wsl: bool) -> String {
    let mut out = String::new();
    for p in paths {
        let raw = p.as_ref().to_string_lossy();
        if raw.is_empty() {
            continue;
        }
        let path = if wsl { wsl_path(&raw).unwrap_or_else(|| raw.into_owned()) } else { raw.into_owned() };
        out.push_str(&quote(&path, quoting));
        out.push(' ');
    }
    out
}

fn quote(path: &str, quoting: Quoting) -> String {
    match quoting {
        Quoting::Posix => goatty_plugin::zsh::word(path),
        Quoting::PowerShell if plain(path, b"_./\\:-") => path.to_owned(),
        Quoting::PowerShell => goatty_plugin::powershell::quote(path),
        Quoting::Cmd if plain(path, b"_./\\:-") => path.to_owned(),
        Quoting::Cmd => format!("\"{path}\""),
    }
}

/// Only ASCII letters, digits and `extra`: safe without quotes.
fn plain(s: &str, extra: &[u8]) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
}

/// A Windows path as a WSL distribution sees it: a drive path under
/// `/mnt/<drive>` (WSL's default automount root), a path inside a
/// distribution (`\\wsl$\<distro>\…` or `\\wsl.localhost\<distro>\…`) as
/// that distribution's own path. `None` for anything else (a network share,
/// or a path that's already POSIX).
fn wsl_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes.len() == 2 || matches!(bytes[2], b'\\' | b'/')) {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = path[2..].replace('\\', "/");
        let rest = rest.trim_end_matches('/');
        return Some(format!("/mnt/{drive}{rest}"));
    }
    let unc = path.strip_prefix(r"\\")?;
    let (server, rest) = unc.split_once('\\')?;
    if !server.eq_ignore_ascii_case("wsl$") && !server.eq_ignore_ascii_case("wsl.localhost") {
        return None;
    }
    let inner = rest.split_once('\\').map_or("", |(_, inner)| inner);
    Some(format!("/{}", inner.replace('\\', "/").trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_quotes_only_what_needs_it() {
        assert_eq!(dropped_text(&["/home/me/notes.txt"], Quoting::Posix, false), "/home/me/notes.txt ");
        assert_eq!(dropped_text(&["/home/me/My Files"], Quoting::Posix, false), "'/home/me/My Files' ");
        assert_eq!(dropped_text(&["/tmp/it's"], Quoting::Posix, false), r"'/tmp/it'\''s' ");
        assert_eq!(dropped_text(&["/tmp/$HOME;rm -rf ~"], Quoting::Posix, false), "'/tmp/$HOME;rm -rf ~' ");
        assert_eq!(dropped_text(&["/tmp/a*b"], Quoting::Posix, false), "'/tmp/a*b' ");
    }

    #[test]
    fn several_paths_are_separated_by_spaces() {
        assert_eq!(dropped_text(&["/a", "/b c", ""], Quoting::Posix, false), "/a '/b c' ");
        assert_eq!(dropped_text::<&str>(&[], Quoting::Posix, false), "");
    }

    #[test]
    fn powershell_and_cmd_quote_their_own_way() {
        assert_eq!(dropped_text(&[r"C:\Users\me\a.txt"], Quoting::PowerShell, false), r"C:\Users\me\a.txt ");
        assert_eq!(dropped_text(&[r"C:\Program Files\x"], Quoting::PowerShell, false), r"'C:\Program Files\x' ");
        assert_eq!(dropped_text(&[r"C:\it's $x"], Quoting::PowerShell, false), r"'C:\it''s $x' ");
        assert_eq!(dropped_text(&[r"C:\Users\me\a.txt"], Quoting::Cmd, false), r"C:\Users\me\a.txt ");
        assert_eq!(dropped_text(&[r"C:\Program Files\a&b"], Quoting::Cmd, false), "\"C:\\Program Files\\a&b\" ");
    }

    #[test]
    fn wsl_sees_windows_paths_under_mnt() {
        assert_eq!(dropped_text(&[r"C:\Users\me\My Doc.txt"], Quoting::Posix, true), "'/mnt/c/Users/me/My Doc.txt' ");
        assert_eq!(dropped_text(&[r"D:\"], Quoting::Posix, true), "/mnt/d ");
        assert_eq!(dropped_text(&[r"\\wsl$\Ubuntu\home\me\x"], Quoting::Posix, true), "/home/me/x ");
        assert_eq!(dropped_text(&[r"\\wsl.localhost\Debian\etc"], Quoting::Posix, true), "/etc ");
        assert_eq!(dropped_text(&[r"\\wsl.localhost\Debian"], Quoting::Posix, true), "/ ");
        // A network share has no WSL path: it goes in as it is.
        assert_eq!(dropped_text(&[r"\\server\share\f"], Quoting::Posix, true), r"'\\server\share\f' ");
        assert_eq!(dropped_text(&["/already/posix"], Quoting::Posix, true), "/already/posix ");
    }
}
