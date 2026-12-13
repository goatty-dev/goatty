//! What a vertical tab's second line says (#168): where the tab is, so
//! every row has two lines, never only its title.
//!
//! - **Branch**: the git branch the managed shell reported at its last
//!   prompt (`OSC 7337;git=`), the commit when detached.
//! - **Path**: the working directory, from `~` when it's under this
//!   computer's home (a remote host's home isn't known). When the title is
//!   already the directory's name (an idle shell), a branch says enough
//!   (`goatty` over `main`), so the path is left out; outside a repository
//!   the line shows the whole path (`goatty` over `~/coding/rust/goatty`),
//!   never only the folder it's in. The home folder itself, `~` in the
//!   title, shows its full path. Paths are cut at their start when they
//!   don't fit: the end matters.
//! - **Host**: the remote host, unless a host group's header above says it.
//! - **Note**: when there's none of the above, something still true: the
//!   program (`zsh`), else that it's a terminal.
//!
//! A coding agent at work, and a tab that connects, say so on the line
//! instead (`sidebar`, `tab_bar`).

use std::path::Path;

use gpui::SharedString;

/// The second line, in parts that each shorten their own way.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Detail {
    pub branch: Option<SharedString>,
    pub path: Option<SharedString>,
    pub host: Option<SharedString>,
    /// Shown only when there's nothing else.
    pub note: Option<SharedString>,
}

impl Detail {
    /// Just a note ("Connecting…").
    pub fn note(note: impl Into<SharedString>) -> Self {
        Self { note: Some(note.into()), ..Self::default() }
    }

    /// The whole line as text (a tooltip).
    pub fn text(&self) -> String {
        let parts: Vec<&str> = [&self.branch, &self.path, &self.host].into_iter().flatten().map(SharedString::as_ref).collect();
        if parts.is_empty() { self.note.as_deref().unwrap_or_default().to_string() } else { parts.join(" · ") }
    }
}

/// What a tab's second line is made from.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Facts<'a> {
    /// The tab's title.
    pub title: &'a str,
    /// The title is the working directory's name (an idle shell's tab).
    pub title_is_dir: bool,
    pub cwd: Option<&'a Path>,
    /// This computer's home directory, for a tab on this computer.
    pub home: Option<&'a Path>,
    pub branch: Option<&'a str>,
    /// The remote host to name (`None`: this computer, or a group's
    /// header names it).
    pub host: Option<&'a str>,
    /// The foreground program.
    pub program: Option<&'a str>,
}

/// The second line for `f`: never empty.
pub(super) fn detail(f: Facts<'_>) -> Detail {
    let branch = f.branch.filter(|b| !b.is_empty());
    let path = f.cwd.and_then(|cwd| {
        if !f.title_is_dir {
            return Some(show_dir(cwd, f.home));
        }
        // The title names the folder and the branch the repository.
        if branch.is_some() {
            return None;
        }
        // (A remote home is `~` in the title too: same user name.)
        if Some(cwd) == f.home || f.title == "~" {
            return Some(slashes(cwd));
        }
        // `C:\` and `/` would only repeat the title.
        Some(show_dir(cwd, f.home)).filter(|p| *p != slashes(Path::new(f.title)))
    });
    let mut d = Detail {
        branch: branch.map(|b| b.to_string().into()),
        path: path.filter(|p| !p.is_empty()).map(Into::into),
        host: f.host.filter(|h| !h.is_empty()).map(|h| h.to_string().into()),
        note: None,
    };
    if d.branch.is_none() && d.path.is_none() && d.host.is_none() {
        let program = f.program.filter(|p| !p.is_empty() && *p != f.title);
        d.note = Some(program.map_or_else(|| "Terminal".into(), |p| p.to_string().into()));
    }
    d
}

/// A directory: from `~` under `home`, else whole (with `/`).
fn show_dir(dir: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| dir.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", slashes(rest)),
        None => slashes(dir),
    }
}

/// A path with `/` between its parts on every platform.
fn slashes(p: &Path) -> String {
    let s = p.to_string_lossy();
    if cfg!(windows) || s.as_bytes().get(1) == Some(&b':') { s.replace('\\', "/") } else { s.into_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(f: Facts<'_>) -> String {
        detail(f).text()
    }

    fn home() -> Option<&'static Path> {
        Some(Path::new("/home/me"))
    }

    #[test]
    fn an_idle_shell_shows_its_branch_else_its_whole_directory() {
        let cwd = Path::new("/home/me/coding/rust/goatty");
        let f = Facts { title: "goatty", title_is_dir: true, cwd: Some(cwd), home: home(), program: Some("zsh"), ..Facts::default() };
        assert_eq!(line(f), "~/coding/rust/goatty");
        assert_eq!(line(Facts { branch: Some("main"), ..f }), "main");
        // Right under home.
        assert_eq!(line(Facts { cwd: Some(Path::new("/home/me/goatty")), ..f }), "~/goatty");
        // Home itself: `~` is the title, the line says which.
        assert_eq!(line(Facts { title: "~", cwd: home(), ..f }), "/home/me");
        assert_eq!(line(Facts { title: "~", cwd: home(), home: None, ..f }), "/home/me");
        assert_eq!(line(Facts { title: "~", cwd: home(), branch: Some("main"), ..f }), "main");
        // Outside home.
        assert_eq!(line(Facts { title: "nginx", cwd: Some(Path::new("/etc/nginx")), ..f }), "/etc/nginx");
        // A remote host still names it.
        let remote = Facts { home: None, host: Some("box"), branch: Some("main"), ..f };
        assert_eq!(line(remote), "main · box");
    }

    #[test]
    fn other_titles_get_the_whole_directory() {
        let cwd = Path::new("/home/me/coding/goatty");
        let f = Facts { title: "nvim", cwd: Some(cwd), home: home(), program: Some("nvim"), branch: Some("feat/x"), ..Facts::default() };
        assert_eq!(line(f), "feat/x · ~/coding/goatty");
        assert_eq!(line(Facts { cwd: home(), branch: None, ..f }), "~");
        // A remote host: its home isn't this computer's.
        let remote = Facts { cwd: Some(Path::new("/home/me/srv")), home: None, host: Some("box"), branch: None, ..f };
        assert_eq!(line(remote), "/home/me/srv · box");
    }

    #[test]
    fn the_line_is_never_empty() {
        // The root directory as an idle shell's title: its program.
        let f = Facts { title: "/", title_is_dir: true, cwd: Some(Path::new("/")), program: Some("zsh"), ..Facts::default() };
        assert_eq!(detail(f), Detail::note("zsh"));
        // No directory known.
        assert_eq!(detail(Facts { title: "htop", program: Some("htop"), ..Facts::default() }), Detail::note("Terminal"));
        assert_eq!(detail(Facts { title: "x", ..Facts::default() }), Detail::note("Terminal"));
        assert_eq!(line(Facts { title: "x", host: Some("box"), ..Facts::default() }), "box");
        assert_eq!(detail(Facts { title: "x", branch: Some(""), host: Some(""), ..Facts::default() }), Detail::note("Terminal"));
    }

    #[test]
    fn windows_paths() {
        let home = Some(Path::new(r"C:\Users\me"));
        let f = Facts { title: "goatty", title_is_dir: true, cwd: Some(Path::new(r"C:\Users\me\code\goatty")), home, ..Facts::default() };
        if cfg!(windows) {
            assert_eq!(line(f), "~/code/goatty");
        }
        assert_eq!(line(Facts { title: "C:\\", cwd: Some(Path::new(r"C:\")), home: None, ..f }), "Terminal");
    }
}
