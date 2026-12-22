//! What a link in the terminal points at. `goatty_term` finds links in the
//! grid; paths only count once goattyd says they exist.

use goatty_term::{Link, LinkKind};

/// What opening a link does.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum LinkTarget {
    /// For the browser or the mail app.
    Web { url: String },
    /// Starts some other app: say so before opening it.
    OtherApp { url: String },
    /// A file or directory on the session's computer.
    Remote {
        path: String,
        line: Option<u32>,
        column: Option<u32>,
        is_dir: bool,
        size: u64,
        /// It can be downloaded over the connection.
        can_download: bool,
    },
    /// A `file://` link to some other computer.
    Elsewhere { host: String, path: String },
}

/// A link's place on screen, to mark it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkMark {
    pub row: u32,
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FoundLink {
    pub text: String,
    pub target: LinkTarget,
    pub marks: Vec<LinkMark>,
}

const EVERYDAY: &[&str] = &["http", "https", "mailto", "ftp"];

/// Something to look up on the host, or a target already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    Target(LinkTarget),
    /// Paths to try, best first.
    Path(Vec<String>),
    Nothing,
}

pub fn resolve(link: &Link, hostname: &str) -> Resolved {
    if link.kind == LinkKind::Path {
        return Resolved::Path(candidates(&link.target));
    }
    let uri = &link.target;
    let Some((scheme, rest)) = uri.split_once(':') else { return Resolved::Nothing };
    if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return Resolved::Nothing;
    }
    let scheme = scheme.to_ascii_lowercase();
    if EVERYDAY.contains(&scheme.as_str()) {
        return Resolved::Target(LinkTarget::Web { url: uri.clone() });
    }
    if scheme != "file" {
        return Resolved::Target(LinkTarget::OtherApp { url: uri.clone() });
    }
    let (host, path) = match rest.strip_prefix("//") {
        Some(after) => match after.find('/') {
            Some(i) => after.split_at(i),
            None => return Resolved::Nothing,
        },
        None => ("", rest),
    };
    let Some(path) = percent_decode(path.split(['?', '#']).next().unwrap_or(path)) else { return Resolved::Nothing };
    // file:///C:/… is a Windows path.
    let b = path.as_bytes();
    let path = if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' { path[1..].to_string() } else { path };
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") || same_host(host, hostname) {
        Resolved::Path(vec![path])
    } else {
        Resolved::Target(LinkTarget::Elsewhere { host: host.to_string(), path })
    }
}

/// `a/src/main.rs` in a diff is `src/main.rs`.
fn candidates(path: &str) -> Vec<String> {
    let mut out = vec![path.to_string()];
    out.extend(path.strip_prefix("a/").or_else(|| path.strip_prefix("b/")).filter(|p| !p.is_empty()).map(str::to_string));
    out
}

fn same_host(a: &str, b: &str) -> bool {
    let short = |h: &str| h.split('.').next().unwrap_or(h).to_ascii_lowercase();
    a.eq_ignore_ascii_case(b) || ((!a.contains('.') || !b.contains('.')) && short(a) == short(b))
}

fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = |b: u8| (b as char).to_digit(16);
            let (hi, lo) = (hex(bytes.next()?)?, hex(bytes.next()?)?);
            out.push((hi * 16 + lo) as u8);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok().filter(|s| !s.contains(char::is_control))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(kind: LinkKind, target: &str) -> Resolved {
        resolve(&Link { kind, target: target.into(), line: None, column: None, spans: vec![] }, "devbox.lan")
    }

    #[test]
    fn urls() {
        let url = |u: &str| link(LinkKind::Url, u);
        assert_eq!(url("https://goatty.dev"), Resolved::Target(LinkTarget::Web { url: "https://goatty.dev".into() }));
        assert_eq!(url("vscode://x"), Resolved::Target(LinkTarget::OtherApp { url: "vscode://x".into() }));
        assert_eq!(url("no link"), Resolved::Nothing);
    }

    #[test]
    fn files() {
        let path = |p: &str| Resolved::Path(vec![p.into()]);
        let uri = |u: &str| link(LinkKind::Hyperlink, u);
        assert_eq!(uri("file:///tmp/a%20b"), path("/tmp/a b"));
        assert_eq!(uri("file://devbox/tmp/x"), path("/tmp/x"));
        assert_eq!(uri("file:///C:/Users/me"), path("C:/Users/me"));
        assert_eq!(uri("file://nas/x"), Resolved::Target(LinkTarget::Elsewhere { host: "nas".into(), path: "/x".into() }));
        assert_eq!(uri("file:///tmp/%0a"), Resolved::Nothing);
        assert_eq!(link(LinkKind::Path, "a/src/x.rs"), Resolved::Path(vec!["a/src/x.rs".into(), "src/x.rs".into()]));
    }
}
