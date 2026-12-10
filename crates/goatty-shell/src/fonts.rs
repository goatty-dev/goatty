//! Whether an installed font draws the prompt's Nerd Font glyphs, for
//! `prompt.icons_elsewhere = auto` (#302).
//!
//! Terminals that render through fontconfig (VTE, Konsole, Alacritty, foot,
//! VS Code on Linux, …) fall back to any installed font for a glyph the
//! configured one lacks, so with a Nerd Font installed they draw the icons
//! whatever font they're set to. macOS and Windows don't fall back for the
//! private use area: there only the terminal itself counts (the startup
//! files check that).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The Nerd Font (private use area) code points in `text`.
pub fn glyphs(text: &str) -> BTreeSet<char> {
    text.chars().filter(|&c| matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..)).collect()
}

/// The fontconfig pattern that matches fonts with every one of `glyphs`.
fn pattern(glyphs: &BTreeSet<char>) -> String {
    let hex: Vec<String> = glyphs.iter().map(|&c| format!("{:x}", u32::from(c))).collect();
    format!(":charset={}", hex.join(" "))
}

/// Lightweight stamp of fontconfig cache and font directories so a cached
/// `fc-list` result invalidates when fonts are installed or `fc-cache` runs.
fn font_dirs_stamp() -> String {
    let mut dirs = vec![PathBuf::from("/var/cache/fontconfig"), PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")];
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg).join("fontconfig"));
    } else if let Some(home) = crate::dirs::Dirs::home_dir() {
        dirs.push(home.join(".cache/fontconfig"));
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg).join("fonts"));
    } else if let Some(home) = crate::dirs::Dirs::home_dir() {
        dirs.push(home.join(".local/share/fonts"));
    }
    if let Some(home) = crate::dirs::Dirs::home_dir() {
        dirs.push(home.join(".fonts"));
    }
    let mut out = String::new();
    for dir in dirs {
        if let Ok(meta) = std::fs::metadata(&dir)
            && let Ok(mtime) = meta.modified()
            && let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
        {
            out.push_str(&format!("{}:{}.{};", dir.display(), dur.as_secs(), dur.subsec_nanos()));
        }
    }
    out
}

fn read_disk_cache(cache_dir: &Path, stamp: &str, pat: &str) -> Option<bool> {
    let text = std::fs::read_to_string(cache_dir.join("nerd-font.cache")).ok()?;
    let mut lines = text.lines();
    let saved_stamp = lines.next()?;
    let saved_pat = lines.next()?;
    let saved_val = lines.next()?;
    if saved_stamp == stamp && saved_pat == pat {
        match saved_val {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        }
    } else {
        None
    }
}

fn write_disk_cache(cache_dir: &Path, stamp: &str, pat: &str, found: bool) {
    if std::fs::create_dir_all(cache_dir).is_err() {
        return;
    }
    let path = cache_dir.join("nerd-font.cache");
    let tmp = cache_dir.join(format!(".nerd-font.cache.tmp-{}", std::process::id()));
    let body = format!("{stamp}\n{pat}\n{}\n", if found { "1" } else { "0" });
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Fast non-blocking lookup of the in-memory / on-disk fontconfig probe cache.
/// Returns `None` if `fc-list` has not been run for this glyph set yet (so
/// first-run shell launches don't block on `fc-list` while `shell-warm` probes
/// in the background).
pub fn installed_for_cached(cache_dir: Option<&Path>, text: &str) -> Option<bool> {
    let glyphs = glyphs(text);
    if glyphs.is_empty() {
        return Some(true);
    }
    if cfg!(any(windows, target_os = "macos")) {
        return Some(false);
    }
    let pattern = pattern(&glyphs);
    if let Some(dir) = cache_dir {
        let stamp = font_dirs_stamp();
        if let Some(found) = read_disk_cache(dir, &stamp, &pattern) {
            return Some(found);
        }
    }
    None
}

/// Whether one installed font has every Nerd Font glyph in `text` (no
/// glyphs: true). Runs `fc-list` (~0.1 s), remembered in memory for a minute
/// and on disk (in `cache_dir`, when given) across process restarts until a
/// font or fontconfig cache directory changes.
pub fn installed_for_in(cache_dir: Option<&Path>, text: &str) -> bool {
    let glyphs = glyphs(text);
    if glyphs.is_empty() {
        return true;
    }
    if cfg!(any(windows, target_os = "macos")) {
        return false;
    }
    static CACHE: Mutex<Option<(Instant, String, bool)>> = Mutex::new(None);
    static PROBE_LOCK: Mutex<()> = Mutex::new(());
    let pattern = pattern(&glyphs);
    {
        let cache = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, p, found)) = cache.as_ref()
            && *p == pattern
            && at.elapsed() < Duration::from_secs(60)
        {
            return *found;
        }
    }
    let _probe = PROBE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    {
        let cache = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, p, found)) = cache.as_ref()
            && *p == pattern
            && at.elapsed() < Duration::from_secs(60)
        {
            return *found;
        }
    }
    let stamp = cache_dir.map(|_| font_dirs_stamp());
    if let (Some(dir), Some(stamp)) = (cache_dir, stamp.as_deref())
        && let Some(found) = read_disk_cache(dir, stamp, &pattern)
    {
        let mut cache = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *cache = Some((Instant::now(), pattern, found));
        return found;
    }
    let found = std::process::Command::new("fc-list")
        .args([pattern.as_str(), "family"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success() && o.stdout.iter().any(|b| !b.is_ascii_whitespace()));
    if let (Some(dir), Some(stamp)) = (cache_dir, stamp.as_deref()) {
        write_disk_cache(dir, stamp, &pattern, found);
    }
    let mut cache = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *cache = Some((Instant::now(), pattern, found));
    found
}

/// Whether one installed font has every Nerd Font glyph in `text` (no
/// glyphs: true). Runs `fc-list` (~0.1 s), remembered for a minute, since
/// every generation build asks.
pub fn installed_for(text: &str) -> bool {
    installed_for_in(None, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pattern_lists_the_private_use_glyphs() {
        let g = glyphs("a \u{e0b0} \u{f015} ❯ \u{f0001} \u{e0b0}");
        assert_eq!(g.len(), 3);
        assert_eq!(pattern(&g), ":charset=e0b0 f015 f0001");
        assert!(installed_for("only ❯ text"), "nothing to draw");
    }
}
