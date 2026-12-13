//! Versions of programs as they print them (`fzf --version` → `0.44.1
//! (debian)`), for `[[package]] min_system_version`. Not semver: distros
//! print two or four parts and add suffixes, so only the dotted numbers
//! count.

use std::cmp::Ordering;

/// The first dotted version in `text` (at least two numbers: `0.44.1` in
/// `fzf 0.44.1 (debian)`, `8.3.1` in `fdfind 8.3.1`).
pub fn first(text: &str) -> Option<&str> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'v') {
            let start = i;
            let mut end = i;
            let mut dots = 0;
            while end < b.len() && b[end].is_ascii_digit() {
                end += 1;
                if end + 1 < b.len() && b[end] == b'.' && b[end + 1].is_ascii_digit() {
                    end += 1;
                    dots += 1;
                }
            }
            if dots > 0 {
                return Some(&text[start..end]);
            }
            i = end;
        } else {
            i += 1;
        }
    }
    None
}

/// The numbers of a dotted version (`"0.48.0"` → `[0, 48, 0]`).
pub fn parse(v: &str) -> Option<Vec<u64>> {
    v.split('.').map(|n| n.parse().ok()).collect()
}

/// `a` compared with `b`, missing parts counting as 0 (`0.48` = `0.48.0`).
pub fn compare(a: &[u64], b: &[u64]) -> Ordering {
    (0..a.len().max(b.len())).map(|i| a.get(i).unwrap_or(&0).cmp(b.get(i).unwrap_or(&0))).find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
}

/// Whether the version in `output` (a program's `--version`) is at least
/// `min`. `None`: `output` names no version.
pub fn at_least(output: &str, min: &str) -> Option<bool> {
    let found = parse(first(output)?)?;
    let min = parse(min)?;
    Some(compare(&found, &min).is_ge())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_version_in_what_programs_print() {
        assert_eq!(first("0.44.1 (debian)"), Some("0.44.1"));
        assert_eq!(first("0.74.5 (brew)"), Some("0.74.5"));
        assert_eq!(first("fdfind 8.3.1"), Some("8.3.1"));
        assert_eq!(first("bat 0.24.0 (fc954685)"), Some("0.24.0"));
        assert_eq!(first("starship 1.27.0\nbranch:\ncommit_hash: 1a2b3c4"), Some("1.27.0"));
        assert_eq!(first("eza - A modern, maintained replacement for ls\nv0.18.2 [+git]"), Some("0.18.2"));
        assert_eq!(first("zsh 5.9 (x86_64-pc-linux-gnu)"), Some("5.9"));
        assert_eq!(first("x86_64 build 12"), None, "a lone number isn't a version");
        assert_eq!(first(""), None);
    }

    #[test]
    fn compares_by_number() {
        assert_eq!(at_least("0.44.1 (debian)", "0.48.0"), Some(false));
        assert_eq!(at_least("0.48.0", "0.48.0"), Some(true));
        assert_eq!(at_least("0.48", "0.48.0"), Some(true));
        assert_eq!(at_least("0.100.0", "0.48.0"), Some(true), "not compared as text");
        assert_eq!(at_least("1.13.0.1", "1.13.0"), Some(true));
        assert_eq!(at_least("unknown", "1.0.0"), None);
    }
}
