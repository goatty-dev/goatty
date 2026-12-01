//! Editing PATH entries on the host (#385): Windows User/System registry
//! `Path` values (with batched UAC elevation when System PATH changes) and
//! literal PATH entries in writable user startup files (`.zshenv`,
//! `.zprofile`, `.zshrc`, `.bashrc`, `~/.config/goatty/zshrc`, PowerShell
//! `$PROFILE`).
//!
//! Nothing writes without an explicit user action: the GUI stages edits and
//! sends one [`crate::setup::Request::EditPath`] batch when the user clicks
//! Apply. Every target is backed up under `Dirs::path_backups()` before any
//! write, and if the user cancels the Windows UAC prompt for System PATH,
//! nothing is modified.

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::dirs::Dirs;
use crate::path_report::{expand, norm_win_path};
use crate::setup::tilde;

/// Backups kept under `Dirs::path_backups()`.
const BACKUPS_KEPT: usize = 10;

/// How an entry in [`crate::path_report::Report::entries`] can be edited or
/// removed on the host.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EditSource {
    /// `shell.path` in goatty's `host.json` (`entry` is the exact string in
    /// `shell.path`).
    Settings { entry: String },
    /// Windows `HKEY_CURRENT_USER\Environment\Path` (writable without admin).
    WindowsUser {
        /// Exact raw entry stored in the registry (may contain `%VAR%`).
        raw: String,
        /// 0-based index in the user registry `Path` list.
        index: usize,
    },
    /// Windows `HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\Session Manager\Environment\Path`
    /// (requires administrator permission unless already elevated).
    WindowsSystem {
        /// Exact raw entry stored in the registry (may contain `%VAR%`).
        raw: String,
        /// 0-based index in the system registry `Path` list.
        index: usize,
    },
    /// A literal PATH entry found in a writable user startup file (`~/.zshenv`,
    /// `~/.zprofile`, `~/.zshrc`, `~/.bashrc`, `~/.config/goatty/zshrc`, `$PROFILE`).
    File {
        /// Absolute path of the file on the host.
        path: String,
        /// Display path (`~/…`).
        shown: String,
        /// 1-based line number where the entry was found.
        line: usize,
        /// Raw token as written in the file (e.g. `$HOME/.cargo/bin` or `/opt/foo/bin`).
        raw: String,
        /// Exact original line text (without line ending) when discovered, used
        /// to detect stale edits if the file changed before Apply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_text: Option<String>,
        /// Entry came through `shell.import`: refresh the import after applying.
        #[serde(default)]
        refresh_import: bool,
    },
}

impl EditSource {
    /// The raw value as stored in its source (what the editor starts with).
    pub fn raw_value(&self) -> &str {
        match self {
            EditSource::Settings { entry } => entry,
            EditSource::WindowsUser { raw, .. } | EditSource::WindowsSystem { raw, .. } => raw,
            EditSource::File { raw, .. } => raw,
        }
    }

    /// Whether editing this source will prompt for administrator rights.
    pub fn requires_admin(&self, elevated: bool) -> bool {
        matches!(self, EditSource::WindowsSystem { .. }) && !elevated
    }

    /// Human-readable description of where this entry lives.
    pub fn location_label(&self) -> String {
        match self {
            EditSource::Settings { .. } => "goatty's settings".into(),
            EditSource::WindowsUser { .. } => "Windows user PATH".into(),
            EditSource::WindowsSystem { .. } => "Windows system PATH".into(),
            EditSource::File { shown, line, .. } => format!("{shown}, line {line}"),
        }
    }

    /// Target group name for summaries ("Windows system PATH", "~/.zshenv").
    pub fn target_label(&self) -> String {
        match self {
            EditSource::Settings { .. } => "goatty's settings".into(),
            EditSource::WindowsUser { .. } => "Windows user PATH".into(),
            EditSource::WindowsSystem { .. } => "Windows system PATH".into(),
            EditSource::File { shown, .. } => shown.clone(),
        }
    }
}

/// One change to an editable PATH entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PathOp {
    Remove,
    Replace { new_raw: String },
}

/// A single staged PATH edit to apply on the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathEdit {
    pub source: EditSource,
    pub op: PathOp,
}

/// Result of applying a batch of [`PathEdit`]s on the host.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EditResult {
    /// Number of edits that changed a target.
    pub applied: usize,
    /// Human-readable names of targets that were updated.
    pub targets: Vec<String>,
    /// Display paths of backups created before writing.
    #[serde(default)]
    pub backups: Vec<String>,
    /// The user cancelled the administrator (UAC) prompt: nothing was written.
    #[serde(default)]
    pub cancelled: bool,
    /// An imported startup file changed and the shell import was refreshed.
    #[serde(default)]
    pub refreshed_import: bool,
    /// The exact edits from the batch that were committed (so the UI clears
    /// only completed edits and preserves any unfinished ones on partial failure).
    #[serde(default)]
    pub completed: Vec<PathEdit>,
    /// Errors for any targets that failed after earlier targets had already
    /// committed.
    #[serde(default)]
    pub errors: Vec<String>,
}

/// Windows Registry PATH state included in [`crate::path_report::Report`] on
/// Windows hosts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WindowsPathState {
    /// The host daemon already runs with administrator privileges (System PATH
    /// writes directly without a UAC prompt).
    pub elevated: bool,
    /// Raw entries currently in `HKCU\Environment\Path`.
    pub user_entries: Vec<String>,
    /// Raw entries currently in `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment\Path`.
    pub system_entries: Vec<String>,
}

/// Why `new_raw` can't replace `source`, if it can't.
pub fn validate_edit_value(source: &EditSource, new_raw: &str, windows_host: bool) -> Option<&'static str> {
    let v = new_raw.trim();
    if v.is_empty() {
        return Some("Enter a folder");
    }
    if v.contains(['\0', '\n', '\r']) {
        return Some("Must be a single line");
    }
    match source {
        EditSource::Settings { .. } => goatty_config::path_entry_problem_for(windows_host, v),
        EditSource::WindowsUser { .. } | EditSource::WindowsSystem { .. } => validate_windows_registry_entry(v),
        EditSource::File { path, .. } => {
            if is_ps1_path(path) {
                validate_ps_file_entry(v)
            } else {
                validate_unix_file_entry(v)
            }
        }
    }
}

fn is_ps1_path(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("ps1"))
}

fn is_windows_abs(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')) || s.starts_with(r"\\")
}

fn contains_win_env_var(s: &str) -> bool {
    let mut rest = s;
    while let Some((_, after)) = rest.split_once('%') {
        if let Some((name, tail)) = after.split_once('%') {
            if !name.is_empty() && !name.contains(['\\', '/']) {
                return true;
            }
            rest = tail;
        } else {
            break;
        }
    }
    false
}

fn starts_with_win_env_var(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('%') else { return false };
    let Some((name, _)) = rest.split_once('%') else { return false };
    !name.is_empty() && !name.contains(['\\', '/'])
}

fn validate_windows_registry_entry(v: &str) -> Option<&'static str> {
    if v.contains(';') {
        return Some("PATH entries can't contain ;");
    }
    if v.contains('"') {
        return Some("PATH entries can't contain \"");
    }
    if v == "~" || v.starts_with("~/") || v.starts_with(r"~\") {
        return Some(r"Windows PATH uses C:\… or %USERPROFILE%\… (not ~)");
    }
    if is_windows_abs(v) || starts_with_win_env_var(v) { None } else { Some(r"Use a full path: C:\…, \\…, or %VAR%\…") }
}

fn validate_ps_file_entry(v: &str) -> Option<&'static str> {
    if v.contains(';') {
        return Some("PATH entries can't contain ;");
    }
    if v.contains(['"', '\'', '`']) || v.contains("$(") {
        return Some("Can't contain quotes or subexpressions");
    }
    let lower = v.to_ascii_lowercase();
    if is_windows_abs(v)
        || v == "~"
        || v.starts_with("~/")
        || v.starts_with(r"~\")
        || lower == "$home"
        || lower.starts_with("$home\\")
        || lower.starts_with("$home/")
        || lower.starts_with("$env:")
    {
        None
    } else {
        Some(r"Use a full path: C:\…, ~\…, or $HOME\…")
    }
}

fn validate_unix_file_entry(v: &str) -> Option<&'static str> {
    if v.contains(':') {
        return Some("PATH entries can't contain :");
    }
    if v.contains(['"', '\'', '`', ';', '&', '|', '<', '>', '#', '\t']) || v.contains("$(") {
        return Some("Can't contain quotes or shell metacharacters");
    }
    let valid_var = v.strip_prefix('$').is_some_and(|rest| {
        rest.starts_with('{') && rest.contains('}') || rest.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    });
    if v.starts_with('/') || v == "~" || v.starts_with("~/") || valid_var {
        None
    } else {
        Some("Use a full path: /…, ~/…, or $HOME/…")
    }
}

// ---- Windows PATH list editing (pure, cross-platform tested) ----------------

/// One operation targeting a Windows registry `Path` list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsRegistryOp {
    pub index: usize,
    pub raw: String,
    pub op: PathOp,
}

/// Split a raw Windows registry `Path` string into non-empty entries.
pub fn split_windows_path(raw: &str) -> Vec<String> {
    raw.split(';').map(str::trim).filter(|s| !s.is_empty()).map(ToOwned::to_owned).collect()
}

/// Join Windows registry `Path` entries with `;`.
pub fn join_windows_path(entries: &[String]) -> String {
    entries.join(";")
}

/// Apply `ops` against the current live `entries` list of a Windows registry
/// `Path` value without overwriting unrelated concurrent additions.
///
/// When `strict_remove` is true, a `Remove` whose target is no longer present
/// in `entries` fails as a conflict instead of silently skipping.
///
/// Returns `(updated_entries, applied_count, untouched_entries)`.
pub fn apply_windows_list_ops(entries: &[String], ops: &[WindowsRegistryOp]) -> Result<(Vec<String>, usize)> {
    let (updated, applied, _) = apply_windows_list_ops_inner(entries, ops, false)?;
    Ok((updated, applied))
}

fn apply_windows_list_ops_inner(
    entries: &[String],
    ops: &[WindowsRegistryOp],
    strict_remove: bool,
) -> Result<(Vec<String>, usize, Vec<String>)> {
    let mut actions: Vec<Option<PathOp>> = vec![None; entries.len()];
    let mut applied = 0usize;

    for item in ops {
        if let PathOp::Replace { new_raw } = &item.op
            && let Some(problem) = validate_windows_registry_entry(new_raw.trim())
        {
            bail!("invalid Windows PATH entry {:?}: {problem}", new_raw.trim());
        }
        let slot = if entries.get(item.index).is_some_and(|e| e == &item.raw) && actions[item.index].is_none() {
            Some(item.index)
        } else if let Some(i) = entries.iter().enumerate().find(|(i, e)| **e == item.raw && actions[*i].is_none()).map(|(i, _)| i) {
            Some(i)
        } else {
            let wanted = norm_win_path(&item.raw);
            entries.iter().enumerate().find(|(i, e)| norm_win_path(e) == wanted && actions[*i].is_none()).map(|(i, _)| i)
        };
        match (slot, &item.op) {
            (Some(i), op) => {
                actions[i] = Some(op.clone());
                applied += 1;
            }
            (None, PathOp::Remove) if !strict_remove => {
                // Already removed externally: nothing to do.
            }
            (None, _) => {
                bail!("PATH entry {:?} is no longer in Windows PATH (refresh and try again)", item.raw);
            }
        }
    }

    let mut out = Vec::with_capacity(entries.len());
    let mut untouched = Vec::with_capacity(entries.len());
    for (entry, act) in entries.iter().zip(actions) {
        match act {
            None => {
                out.push(entry.clone());
                untouched.push(entry.clone());
            }
            Some(PathOp::Remove) => {}
            Some(PathOp::Replace { new_raw }) => out.push(new_raw.trim().to_owned()),
        }
    }
    Ok((out, applied, untouched))
}

/// Decide whether the written Windows Registry `Path` value should be
/// `REG_EXPAND_SZ` (`true`) or `REG_SZ` (`false`), preserving literal `REG_SZ`
/// values so untouched entries containing `%` are never silently promoted.
pub fn choose_registry_expand_sz(original_is_expand: bool, untouched: &[String], ops: &[WindowsRegistryOp]) -> Result<bool> {
    if original_is_expand {
        return Ok(true);
    }
    let introduces_env_var = ops.iter().any(|o| matches!(&o.op, PathOp::Replace { new_raw } if contains_win_env_var(new_raw.trim())));
    if !introduces_env_var {
        return Ok(false);
    }
    if untouched.iter().any(|e| e.contains('%')) {
        bail!(
            "Can't use %VAR% expansion because this Windows PATH is stored as literal REG_SZ and another untouched entry contains '%'. Use an absolute path instead."
        );
    }
    Ok(true)
}

/// Build the refreshed inherited Windows `PATH` for new sessions after registry
/// edits: `new_registry_expanded` first, followed by any process-only entries
/// from `current_inherited` that didn't come from `old_registry_expanded`.
pub fn merge_refreshed_windows_path(current_inherited: &str, old_registry_expanded: &[String], new_registry_expanded: &[String]) -> String {
    let mut old_set = std::collections::HashSet::new();
    for e in old_registry_expanded {
        let k = norm_win_path(e);
        if !k.is_empty() {
            old_set.insert(k);
        }
    }
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for e in new_registry_expanded {
        let trimmed = e.trim();
        let k = norm_win_path(trimmed);
        if !trimmed.is_empty() && seen.insert(k) {
            out.push(trimmed.to_owned());
        }
    }
    for e in current_inherited.split(';') {
        let trimmed = e.trim();
        let k = norm_win_path(trimmed);
        if !trimmed.is_empty() && !old_set.contains(&k) && seen.insert(k) {
            out.push(trimmed.to_owned());
        }
    }
    out.join(";")
}

// ---- Dotfile PATH parsing and editing (pure, cross-platform tested) ---------

/// A matched literal PATH entry inside a shell startup file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMatch {
    /// 1-based line number.
    pub line: usize,
    /// Raw token as written in the file (e.g. `$HOME/.cargo/bin`).
    pub raw: String,
    /// Exact original line text (without line ending).
    pub line_text: String,
}

/// One edit targeting a line in a shell startup file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLineEdit {
    pub line: usize,
    pub raw: String,
    pub line_text: Option<String>,
    pub op: PathOp,
}

/// Scan `text` and return for each 0-based line whether it is active script
/// code (not inside a POSIX here-document or PowerShell here-string).
fn scan_script_lines(text: &str, powershell: bool) -> Vec<bool> {
    let mut active = Vec::new();
    if powershell {
        let mut in_here: Option<char> = None;
        for line in text.lines() {
            let clean = line.trim_end_matches('\r');
            if let Some(q) = in_here {
                active.push(false);
                let end = if q == '"' { "\"@" } else { "'@" };
                if clean.starts_with(end) {
                    in_here = None;
                }
                continue;
            }
            active.push(true);
            let trimmed = clean.trim();
            if !trimmed.starts_with('#') {
                if trimmed.ends_with("@\"") {
                    in_here = Some('"');
                } else if trimmed.ends_with("@'") {
                    in_here = Some('\'');
                }
            }
        }
    } else {
        let mut in_heredoc: Option<(String, bool)> = None;
        for line in text.lines() {
            let clean = line.trim_end_matches('\r');
            if let Some((ref delim, strip_tabs)) = in_heredoc {
                active.push(false);
                let candidate = if strip_tabs { clean.trim_start_matches('\t') } else { clean };
                if candidate == delim {
                    in_heredoc = None;
                }
                continue;
            }
            active.push(true);
            if let Some(hd) = find_posix_heredoc_opener(clean) {
                in_heredoc = Some(hd);
            }
        }
    }
    active
}

/// Detect a POSIX here-document opener (`<<EOF`, `<<'EOF'`, `<<-EOF`, etc.) on
/// `line` outside quotes and comments. Returns `(delimiter, strip_tabs)`.
fn find_posix_heredoc_opener(line: &str) -> Option<(String, bool)> {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => break,
            b'\\' => i += 2,
            b'\'' => {
                in_single = true;
                i += 1;
            }
            b'"' => {
                in_double = true;
                i += 1;
            }
            b'<' if i + 1 < bytes.len() && bytes[i + 1] == b'<' => {
                // `<<<` is a single-line here-string, not a here-document.
                if i + 2 < bytes.len() && bytes[i + 2] == b'<' {
                    i += 3;
                    continue;
                }
                let mut j = i + 2;
                let strip_tabs = if j < bytes.len() && bytes[j] == b'-' {
                    j += 1;
                    true
                } else {
                    false
                };
                while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                    j += 1;
                }
                if j >= bytes.len() {
                    return None;
                }
                let delim = if bytes[j] == b'\'' || bytes[j] == b'"' {
                    let q = bytes[j];
                    j += 1;
                    let start = j;
                    while j < bytes.len() && bytes[j] != q {
                        j += 1;
                    }
                    if j >= bytes.len() {
                        return None;
                    }
                    line[start..j].to_owned()
                } else {
                    let mut d = String::new();
                    while j < bytes.len() && !matches!(bytes[j], b' ' | b'\t' | b';' | b'&' | b'|' | b')' | b'>' | b'<') {
                        if bytes[j] == b'\\' && j + 1 < bytes.len() {
                            j += 1;
                        }
                        d.push(bytes[j] as char);
                        j += 1;
                    }
                    d
                };
                if !delim.is_empty() {
                    return Some((delim, strip_tabs));
                }
                i = j;
            }
            _ => i += 1,
        }
    }
    None
}

/// Find a literal PATH entry matching `target_dir` in `file` (when the file
/// exists, is UTF-8 text, and is writable).
pub fn find_in_file(file: &Path, target_dir: &str, home: Option<&Path>, powershell: bool) -> Option<FileMatch> {
    if !is_writable_file(file) {
        return None;
    }
    let text = std::fs::read_to_string(file).ok()?;
    find_in_text(&text, target_dir, home, powershell)
}

/// Pure version of [`find_in_file`] operating on file contents.
pub fn find_in_text(text: &str, target_dir: &str, home: Option<&Path>, powershell: bool) -> Option<FileMatch> {
    let want = normalize_compare(target_dir, powershell);
    let active = scan_script_lines(text, powershell);
    for (idx, line) in text.lines().enumerate() {
        if !active.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let body = line.trim_end_matches('\r');
        let parsed = if powershell { parse_ps_path_line(body) } else { parse_unix_path_line(body) };
        let Some(p) = parsed else { continue };
        for seg in p.entries() {
            let Some(exp) = expand_file_segment(&seg, home, powershell) else { continue };
            if normalize_compare(&exp, powershell) == want {
                return Some(FileMatch { line: idx + 1, raw: seg, line_text: body.to_owned() });
            }
        }
    }
    None
}

/// Whether `file` exists (following symlinks) and is writable by this user.
fn is_writable_file(file: &Path) -> bool {
    let real = match std::fs::canonicalize(file) {
        Ok(p) => p,
        Err(_) => return false,
    };
    let Ok(meta) = std::fs::metadata(&real) else { return false };
    if !meta.is_file() || meta.permissions().readonly() {
        return false;
    }
    // Check that we can open for writing (catches root-owned files and
    // read-only mounts like `/nix/store`).
    std::fs::OpenOptions::new().write(true).open(&real).is_ok()
}

fn normalize_compare(dir: &str, windows: bool) -> String {
    if windows {
        norm_win_path(dir)
    } else {
        let trimmed = dir.trim_end_matches('/');
        if trimmed.is_empty() && dir.starts_with('/') { "/".into() } else { trimmed.to_owned() }
    }
}

/// Expand `~`, `$HOME`, `${HOME}`, `$env:USERPROFILE` in a literal segment.
/// Returns `None` if the segment still contains an unknown variable reference.
fn expand_file_segment(seg: &str, home: Option<&Path>, powershell: bool) -> Option<String> {
    if seg.is_empty() {
        return None;
    }
    let home_str = home.map(|h| h.to_string_lossy().into_owned());
    if powershell {
        let lower = seg.to_ascii_lowercase();
        if lower == "$env:path" {
            return None;
        }
        let expanded = if let Some(ref h) = home_str {
            if seg == "~" {
                h.clone()
            } else if let Some(rest) = seg.strip_prefix("~/").or_else(|| seg.strip_prefix(r"~\")) {
                format!("{h}\\{rest}")
            } else if lower == "$home" {
                h.clone()
            } else if lower.starts_with("$home\\") || lower.starts_with("$home/") {
                format!("{h}{}", &seg[5..])
            } else if lower == "$env:userprofile" {
                h.clone()
            } else if lower.starts_with("$env:userprofile\\") || lower.starts_with("$env:userprofile/") {
                format!("{h}{}", &seg[16..])
            } else {
                seg.to_owned()
            }
        } else {
            seg.to_owned()
        };
        if expanded.contains('$') {
            return None;
        }
        Some(expanded)
    } else {
        if is_unix_path_ref(seg) {
            return None;
        }
        let expanded = if seg == "~" || seg.starts_with("~/") {
            expand(seg, home)
        } else if let Some(ref h) = home_str {
            if seg == "$HOME" || seg == "${HOME}" {
                h.clone()
            } else if let Some(rest) = seg.strip_prefix("$HOME/") {
                format!("{h}/{rest}")
            } else if let Some(rest) = seg.strip_prefix("${HOME}/") {
                format!("{h}/{rest}")
            } else {
                seg.to_owned()
            }
        } else {
            seg.to_owned()
        };
        if expanded.contains('$') {
            return None;
        }
        Some(expanded)
    }
}

fn is_unix_path_ref(seg: &str) -> bool {
    matches!(seg, "$PATH" | "${PATH}" | "$path" | "${path}" | "${path[@]}" | "$^path")
}

/// Convert `~` / `~/rest` to `$HOME` / `$HOME/rest` for double-quoted POSIX/zsh strings.
fn unix_tilde_to_home_var(v: &str) -> String {
    if v == "~" {
        "$HOME".into()
    } else if let Some(rest) = v.strip_prefix("~/") {
        format!("$HOME/{rest}")
    } else {
        v.to_owned()
    }
}

/// Convert `~` / `~\rest` / `~/rest` to `$HOME` / `$HOME\rest` for double-quoted PowerShell strings.
fn ps_tilde_to_home_var(v: &str) -> String {
    if v == "~" {
        "$HOME".into()
    } else if let Some(rest) = v.strip_prefix(r"~\").or_else(|| v.strip_prefix("~/")) {
        format!("$HOME\\{}", rest.replace('/', "\\"))
    } else {
        v.to_owned()
    }
}

fn is_home_tilde(v: &str, powershell: bool) -> bool {
    v == "~" || v.starts_with("~/") || (powershell && v.starts_with(r"~\"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quote {
    None,
    Double,
    Single,
}

#[derive(Debug, Clone)]
enum ParsedLine {
    /// `[indent][export |typeset -x ]PATH=[quote]seg1:seg2[quote][trailing]`
    UnixScalar { prefix: String, quote: Quote, segments: Vec<String>, trailing: String },
    /// `[indent]path=( tok1 tok2 )[trailing]` or `path+=( ... )`
    UnixArray { prefix: String, append: bool, tokens: Vec<(String, Quote)>, trailing: String },
    /// `[indent]$env:PATH = "..."` or `$env:PATH += "..."`
    PsPath { prefix: String, append: bool, quote: Quote, leading_semi: bool, segments: Vec<String>, trailing: String },
}

impl ParsedLine {
    fn entries(&self) -> Vec<String> {
        match self {
            ParsedLine::UnixScalar { segments, .. } => segments.iter().filter(|s| !s.is_empty() && !is_unix_path_ref(s)).cloned().collect(),
            ParsedLine::UnixArray { tokens, .. } => {
                tokens.iter().map(|(t, _)| t).filter(|s| !s.is_empty() && !is_unix_path_ref(s)).cloned().collect()
            }
            ParsedLine::PsPath { segments, .. } => {
                segments.iter().filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("$env:path")).cloned().collect()
            }
        }
    }

    /// Apply `(raw_token, op)` edits to this parsed line.
    /// Returns `Ok((None, count))` when the line became an empty/no-op PATH
    /// statement and should be deleted; `Ok((Some(new_line), count))` otherwise.
    fn apply(&mut self, edits: &[(String, PathOp)], powershell: bool) -> Result<(Option<String>, usize)> {
        let mut applied = 0usize;
        match self {
            ParsedLine::UnixScalar { prefix, quote, segments, trailing } => {
                let mut actions: Vec<Option<PathOp>> = vec![None; segments.len()];
                for (raw, op) in edits {
                    let Some(i) = segments.iter().enumerate().find(|(i, s)| **s == *raw && actions[*i].is_none()).map(|(i, _)| i) else {
                        bail!("entry {raw:?} is no longer on that line");
                    };
                    actions[i] = Some(op.clone());
                    applied += 1;
                }
                let untouched_has_double_quote_hazard =
                    segments.iter().zip(&actions).any(|(seg, act)| act.is_none() && seg.contains(['$', '`', '\\', '"']));
                let mut out_quote = *quote;
                // Determine whether any replacement requires upgrading Quote::None or Quote::Single to Quote::Double.
                for act in actions.iter().flatten() {
                    if let PathOp::Replace { new_raw } = act {
                        let v = new_raw.trim();
                        if out_quote == Quote::None && v.chars().any(char::is_whitespace) {
                            out_quote = Quote::Double;
                        } else if out_quote == Quote::Single && (v.contains('$') || is_home_tilde(v, false)) {
                            if untouched_has_double_quote_hazard {
                                bail!(
                                    "can't use variable or ~ expansion in a single-quoted PATH line that has other literal '$' entries; use an absolute path instead"
                                );
                            }
                            out_quote = Quote::Double;
                        }
                    }
                }
                let mut next = Vec::with_capacity(segments.len());
                for (seg, act) in segments.iter().zip(actions) {
                    match act {
                        None => {
                            // If we upgraded Quote::None -> Quote::Double (e.g. a sibling now has
                            // spaces), also translate untouched `~` segments so they still expand.
                            if *quote == Quote::None && out_quote == Quote::Double && is_home_tilde(seg, false) {
                                next.push(unix_tilde_to_home_var(seg));
                            } else {
                                next.push(seg.clone());
                            }
                        }
                        Some(PathOp::Remove) => {}
                        Some(PathOp::Replace { new_raw }) => {
                            let v = new_raw.trim();
                            let rendered = if out_quote == Quote::Double && is_home_tilde(v, false) {
                                unix_tilde_to_home_var(v)
                            } else {
                                v.to_owned()
                            };
                            next.push(rendered);
                        }
                    }
                }
                let has_real = next.iter().any(|s| !s.is_empty() && !is_unix_path_ref(s));
                if !has_real {
                    let preserves_existing = segments.iter().any(|s| is_unix_path_ref(s));
                    if !preserves_existing {
                        bail!(
                            "can't remove the only folder from a PATH replacement without $PATH (deleting the line would restore inherited PATH instead; edit it instead)"
                        );
                    }
                    return Ok((None, applied));
                }
                let joined = next.join(":");
                let rhs = match out_quote {
                    Quote::None => joined,
                    Quote::Double => format!("\"{joined}\""),
                    Quote::Single => format!("'{joined}'"),
                };
                Ok((Some(format!("{prefix}{rhs}{trailing}")), applied))
            }
            ParsedLine::UnixArray { prefix, append, tokens, trailing } => {
                let mut actions: Vec<Option<PathOp>> = vec![None; tokens.len()];
                for (raw, op) in edits {
                    let Some(i) = tokens.iter().enumerate().find(|(i, (t, _))| *t == *raw && actions[*i].is_none()).map(|(i, _)| i) else {
                        bail!("entry {raw:?} is no longer on that line");
                    };
                    actions[i] = Some(op.clone());
                    applied += 1;
                }
                let mut next = Vec::with_capacity(tokens.len());
                for ((tok, q), act) in tokens.iter().zip(actions) {
                    match act {
                        None => next.push((tok.clone(), *q)),
                        Some(PathOp::Remove) => {}
                        Some(PathOp::Replace { new_raw }) => {
                            let v = new_raw.trim();
                            let needs_glob_quote = v.chars().any(|c| c.is_whitespace() || matches!(c, '*' | '?' | '[' | ']'));
                            let nq = if needs_glob_quote || (*q == Quote::Single && (v.contains('$') || is_home_tilde(v, false))) {
                                Quote::Double
                            } else {
                                *q
                            };
                            let rendered =
                                if nq == Quote::Double && is_home_tilde(v, false) { unix_tilde_to_home_var(v) } else { v.to_owned() };
                            next.push((rendered, nq));
                        }
                    }
                }
                let has_real = next.iter().any(|(s, _)| !s.is_empty() && !is_unix_path_ref(s));
                if !has_real || (*append && next.is_empty()) {
                    let preserves_existing = *append || tokens.iter().any(|(t, _)| is_unix_path_ref(t));
                    if !preserves_existing {
                        bail!(
                            "can't remove the only folder from a path=(…) replacement without $path (deleting the line would restore inherited PATH instead; edit it instead)"
                        );
                    }
                    return Ok((None, applied));
                }
                let rendered: Vec<String> = next
                    .into_iter()
                    .map(|(t, q)| match q {
                        Quote::None => t,
                        Quote::Double => format!("\"{t}\""),
                        Quote::Single => format!("'{t}'"),
                    })
                    .collect();
                Ok((Some(format!("{prefix}({}){trailing}", rendered.join(" "))), applied))
            }
            ParsedLine::PsPath { prefix, append, quote, leading_semi, segments, trailing } => {
                let _ = powershell;
                let mut actions: Vec<Option<PathOp>> = vec![None; segments.len()];
                for (raw, op) in edits {
                    let Some(i) = segments.iter().enumerate().find(|(i, s)| **s == *raw && actions[*i].is_none()).map(|(i, _)| i) else {
                        bail!("entry {raw:?} is no longer on that line");
                    };
                    actions[i] = Some(op.clone());
                    applied += 1;
                }
                let untouched_has_double_quote_hazard =
                    segments.iter().zip(&actions).any(|(seg, act)| act.is_none() && seg.contains(['$', '`', '"']));
                let mut out_quote = *quote;
                for act in actions.iter().flatten() {
                    if let PathOp::Replace { new_raw } = act {
                        let v = new_raw.trim();
                        if out_quote == Quote::Single && (v.contains('$') || is_home_tilde(v, true)) {
                            if untouched_has_double_quote_hazard {
                                bail!(
                                    "can't use variable or ~ expansion in a single-quoted PowerShell PATH line that has other literal '$' entries; use an absolute path instead"
                                );
                            }
                            out_quote = Quote::Double;
                        }
                    }
                }
                let mut next = Vec::with_capacity(segments.len());
                for (seg, act) in segments.iter().zip(actions) {
                    match act {
                        None => next.push(seg.clone()),
                        Some(PathOp::Remove) => {}
                        Some(PathOp::Replace { new_raw }) => {
                            let v = new_raw.trim();
                            let rendered = if is_home_tilde(v, true) { ps_tilde_to_home_var(v) } else { v.to_owned() };
                            next.push(rendered);
                        }
                    }
                }
                let has_real = next.iter().any(|s| !s.is_empty() && !s.eq_ignore_ascii_case("$env:path"));
                if !has_real || (*append && next.is_empty()) {
                    let preserves_existing = *append || segments.iter().any(|s| s.eq_ignore_ascii_case("$env:path"));
                    if !preserves_existing {
                        bail!(
                            "can't remove the only folder from a $env:PATH replacement without $env:PATH (deleting the line would restore inherited PATH instead; edit it instead)"
                        );
                    }
                    return Ok((None, applied));
                }
                let mut joined = next.join(";");
                if *leading_semi && !joined.starts_with(';') {
                    joined.insert(0, ';');
                }
                let rhs = match out_quote {
                    Quote::Double | Quote::None => format!("\"{joined}\""),
                    Quote::Single => format!("'{joined}'"),
                };
                Ok((Some(format!("{prefix}{rhs}{trailing}")), applied))
            }
        }
    }
}

/// Parse a simple, unambiguous POSIX/zsh PATH line.
fn parse_unix_path_line(line: &str) -> Option<ParsedLine> {
    let trimmed_start = line.trim_start();
    if trimmed_start.is_empty() || trimmed_start.starts_with('#') {
        return None;
    }
    let indent_len = line.len() - trimmed_start.len();
    let indent = &line[..indent_len];

    // Reject command substitutions anywhere on the line.
    if trimmed_start.contains("$(") || trimmed_start.contains('`') {
        return None;
    }

    // Form B: `path=(...)` or `path+=(...)`
    if let Some((prefix_kw, append, rest)) = strip_zsh_path_array(trimmed_start) {
        return parse_unix_array_rhs(&format!("{indent}{prefix_kw}"), append, rest);
    }

    // Form A: `[export |typeset -x |typeset -gx |typeset -xg ]PATH=...`
    let (kw, after_kw) = if let Some(r) = strip_word(trimmed_start, "export") {
        (&trimmed_start[..trimmed_start.len() - r.len()], r)
    } else if let Some(r) = strip_typeset_export(trimmed_start) {
        (&trimmed_start[..trimmed_start.len() - r.len()], r)
    } else {
        ("", trimmed_start)
    };
    let rest = after_kw.strip_prefix("PATH=")?;
    let prefix = format!("{indent}{kw}PATH=");
    parse_unix_scalar_rhs(&prefix, rest)
}

fn strip_word<'a>(s: &'a str, word: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(word)?;
    let first = rest.chars().next()?;
    if first.is_ascii_whitespace() { Some(rest.trim_start()) } else { None }
}

fn strip_typeset_export(s: &str) -> Option<&str> {
    let rest = strip_word(s, "typeset")?;
    for flag in ["-x", "-gx", "-xg"] {
        if let Some(after) = strip_word(rest, flag) {
            return Some(after);
        }
    }
    None
}

fn strip_zsh_path_array(s: &str) -> Option<(&str, bool, &str)> {
    if let Some(rest) = s.strip_prefix("path+=(") {
        Some(("path+=", true, rest))
    } else if let Some(rest) = s.strip_prefix("path=(") {
        Some(("path=", false, rest))
    } else {
        None
    }
}

fn parse_unix_scalar_rhs(prefix: &str, rest: &str) -> Option<ParsedLine> {
    let (quote, inner, trailing) = if let Some(after) = rest.strip_prefix('"') {
        let end = after.find('"')?;
        let inner = &after[..end];
        if inner.contains('\\') {
            return None;
        }
        let trailing = &after[end + 1..];
        (Quote::Double, inner, trailing)
    } else if let Some(after) = rest.strip_prefix('\'') {
        let end = after.find('\'')?;
        let inner = &after[..end];
        let trailing = &after[end + 1..];
        (Quote::Single, inner, trailing)
    } else {
        let end = rest.find(|c: char| c.is_ascii_whitespace() || c == '#').unwrap_or(rest.len());
        let inner = &rest[..end];
        if inner.is_empty() || inner.contains(['"', '\'', ';', '&', '|', '(', ')']) {
            return None;
        }
        (Quote::None, inner, &rest[end..])
    };
    if !is_safe_trailing(trailing) {
        return None;
    }
    let segments: Vec<String> = inner.split(':').map(ToOwned::to_owned).collect();
    if segments.iter().all(|s| s.is_empty() || is_unix_path_ref(s)) {
        return None;
    }
    Some(ParsedLine::UnixScalar { prefix: prefix.to_owned(), quote, segments, trailing: trailing.to_owned() })
}

fn parse_unix_array_rhs(prefix: &str, append: bool, rest: &str) -> Option<ParsedLine> {
    let mut tokens: Vec<(String, Quote)> = Vec::new();
    let bytes = rest.as_bytes();
    let mut i = 0;
    let close_idx = loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b')' {
            break i;
        }
        if bytes[i] == b'"' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' {
                    return None;
                }
                i += 1;
            }
            if i >= bytes.len() {
                return None;
            }
            tokens.push((rest[start..i].to_owned(), Quote::Double));
            i += 1;
        } else if bytes[i] == b'\'' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != b'\'' {
                i += 1;
            }
            if i >= bytes.len() {
                return None;
            }
            tokens.push((rest[start..i].to_owned(), Quote::Single));
            i += 1;
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b')' {
                if matches!(bytes[i], b'"' | b'\'' | b';' | b'&' | b'|' | b'*' | b'?' | b'[' | b'(') {
                    return None;
                }
                i += 1;
            }
            tokens.push((rest[start..i].to_owned(), Quote::None));
        }
    };
    let trailing = &rest[close_idx + 1..];
    if !is_safe_trailing(trailing) {
        return None;
    }
    if tokens.iter().all(|(t, _)| t.is_empty() || is_unix_path_ref(t)) {
        return None;
    }
    Some(ParsedLine::UnixArray { prefix: prefix.to_owned(), append, tokens, trailing: trailing.to_owned() })
}

/// Trailing content after a parsed assignment must be blank or a `# comment`.
fn is_safe_trailing(trailing: &str) -> bool {
    let t = trailing.trim();
    t.is_empty() || t.starts_with('#')
}

/// Parse a simple, unambiguous PowerShell `$env:PATH = "..."` or `$env:PATH += "..."` line.
fn parse_ps_path_line(line: &str) -> Option<ParsedLine> {
    let trimmed_start = line.trim_start();
    if trimmed_start.is_empty() || trimmed_start.starts_with('#') {
        return None;
    }
    if trimmed_start.contains("$(") || trimmed_start.contains('`') {
        return None;
    }
    let indent_len = line.len() - trimmed_start.len();
    let indent = &line[..indent_len];
    let var_name = trimmed_start.get(..9)?;
    if !var_name.eq_ignore_ascii_case("$env:path") {
        return None;
    }
    let after_var = &trimmed_start[9..];
    let after_ws = after_var.trim_start();
    let (append, op_str, after_op) = if let Some(r) = after_ws.strip_prefix("+=") {
        (true, "+=", r)
    } else {
        let r = after_ws.strip_prefix('=')?;
        (false, "=", r)
    };
    let after_op_ws = after_op.trim_start();
    let prefix = format!(
        "{indent}{var_name}{}{op_str}{}",
        &after_var[..after_var.len() - after_ws.len()],
        &after_op[..after_op.len() - after_op_ws.len()]
    );
    let (quote, inner, trailing) = if let Some(after) = after_op_ws.strip_prefix('"') {
        let end = after.find('"')?;
        (Quote::Double, &after[..end], &after[end + 1..])
    } else {
        let after = after_op_ws.strip_prefix('\'')?;
        let end = after.find('\'')?;
        (Quote::Single, &after[..end], &after[end + 1..])
    };
    if !is_safe_trailing(trailing) {
        return None;
    }
    let leading_semi = append && inner.starts_with(';');
    let segments: Vec<String> = inner.split(';').filter(|s| !s.is_empty()).map(ToOwned::to_owned).collect();
    if segments.iter().all(|s| s.eq_ignore_ascii_case("$env:path")) {
        return None;
    }
    Some(ParsedLine::PsPath { prefix, append, quote, leading_semi, segments, trailing: trailing.to_owned() })
}

/// Apply `edits` to file `text`, requiring each edit's original assignment
/// line to still match in active script context (outside here-documents) so
/// stale edits never touch a different branch.
///
/// Returns `(new_text, applied_count)`.
pub fn apply_file_text_edits(text: &str, edits: &[FileLineEdit], powershell: bool) -> Result<(String, usize)> {
    let raw_lines: Vec<&str> = text.split_inclusive('\n').collect();
    let active = scan_script_lines(text, powershell);
    let mut by_line: std::collections::BTreeMap<usize, Vec<(String, PathOp)>> = std::collections::BTreeMap::new();

    for edit in edits {
        let preferred = edit.line.saturating_sub(1);
        let line_matches = |idx: usize| -> bool {
            if !active.get(idx).copied().unwrap_or(false) {
                return false;
            }
            let Some(raw_line) = raw_lines.get(idx) else { return false };
            let stripped = raw_line.trim_end_matches(['\r', '\n']);
            if let Some(expected) = &edit.line_text
                && stripped != expected
            {
                return false;
            }
            let parsed = if powershell { parse_ps_path_line(stripped) } else { parse_unix_path_line(stripped) };
            parsed.is_some_and(|p| p.entries().iter().any(|e| e == &edit.raw))
        };
        if !line_matches(preferred) {
            bail!("PATH entry {:?} is no longer on line {} (the file changed; click Check again and retry)", edit.raw, edit.line);
        }
        by_line.entry(preferred).or_default().push((edit.raw.clone(), edit.op.clone()));
    }

    let mut out = String::with_capacity(text.len());
    let mut total_applied = 0usize;
    for (idx, raw_line) in raw_lines.iter().enumerate() {
        let Some(line_edits) = by_line.get(&idx) else {
            out.push_str(raw_line);
            continue;
        };
        let eol = if raw_line.ends_with("\r\n") {
            "\r\n"
        } else if raw_line.ends_with('\n') {
            "\n"
        } else {
            ""
        };
        let body = &raw_line[..raw_line.len() - eol.len()];
        let mut parsed = (if powershell { parse_ps_path_line(body) } else { parse_unix_path_line(body) })
            .with_context(|| format!("line {} is no longer a simple PATH assignment", idx + 1))?;
        let (updated, count) = parsed.apply(line_edits, powershell)?;
        total_applied += count;
        if let Some(new_body) = updated {
            out.push_str(&new_body);
            out.push_str(eol);
        }
    }
    Ok((out, total_applied))
}

// ---- Backups and atomic file writes -----------------------------------------

fn unique_seq() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn write_backup(dirs: &Dirs, label: &str, contents: &[u8]) -> Result<PathBuf> {
    let dir = dirs.path_backups();
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    #[cfg(unix)]
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let safe: String = label.chars().map(|c| if matches!(c, '/' | '\\' | ':' | ' ') { '_' } else { c }).collect();
    let path = dir.join(format!("{:010}.{:09}-{:010}-{:06}.{safe}", now.as_secs(), now.subsec_nanos(), std::process::id(), unique_seq()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut f = opts.open(&path).with_context(|| format!("create {}", path.display()))?;
    std::io::Write::write_all(&mut f, contents)?;
    prune_backups(&dir);
    Ok(path)
}

fn prune_backups(dir: &Path) {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    all.sort();
    while all.len() > BACKUPS_KEPT {
        let _ = std::fs::remove_file(all.remove(0));
    }
}

/// Replace `file` with `text` atomically, following symlinks so dotfiles repos
/// keep their link, and preserving file permissions on Unix.
fn write_file_atomic(file: &Path, text: &str) -> Result<()> {
    let real = if file.is_symlink() {
        std::fs::canonicalize(file).with_context(|| format!("{} is a link to a file that isn't there", file.display()))?
    } else {
        file.to_path_buf()
    };
    #[cfg(unix)]
    let mode = std::fs::metadata(&real).map_or(0o644, |m| m.permissions().mode() & 0o7777);
    let dir = real.parent().context("the file has no folder")?;
    let name = real.file_name().and_then(|n| n.to_str()).unwrap_or("path");
    let tmp = dir.join(format!(".{name}.goatty-{}-{}", std::process::id(), unique_seq()));
    let written = (|| -> Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        opts.mode(mode);
        let mut f = opts.open(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        std::io::Write::write_all(&mut f, text.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, &real) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("replace {}", real.display()));
    }
    Ok(())
}

// ---- Applying a batch of PathEdits ------------------------------------------

/// What [`apply_edits`] produces, including an optional refreshed Windows
/// `PATH` so `HostService` can update new shells without restarting `goattyd`.
pub struct AppliedEdits {
    pub result: EditResult,
    pub refreshed_windows_path: Option<String>,
}

/// Apply `edits` on this host:
/// 1. Validates every edit and preflights all startup files up front before
///    writing anything (or prompting UAC).
/// 2. On Windows, runs System PATH edits first (triggering at most ONE UAC
///    prompt if not already elevated), so cancelling UAC leaves everything
///    untouched.
/// 3. Applies Windows User PATH edits (rebased against the live registry after
///    any elevation wait) and writable dotfile edits, creating backups in
///    `Dirs::path_backups()` before modifying each target.
/// 4. If a later target fails after earlier targets already committed, returns
///    `Ok` with the committed metadata, `refreshed_windows_path`, and the
///    remaining failure in `EditResult::errors` so committed changes are never
///    lost.
pub fn apply_edits(dirs: &Dirs, edits: &[PathEdit], daemon_exe: Option<&Path>, current_inherited_path: &str) -> Result<AppliedEdits> {
    if edits.is_empty() {
        return Ok(AppliedEdits { result: EditResult::default(), refreshed_windows_path: None });
    }

    struct FileEditBatch {
        shown: String,
        refresh_import: bool,
        ops: Vec<FileLineEdit>,
        originals: Vec<PathEdit>,
    }

    let mut win_sys_ops: Vec<(WindowsRegistryOp, PathEdit)> = Vec::new();
    let mut win_user_ops: Vec<(WindowsRegistryOp, PathEdit)> = Vec::new();
    let mut file_ops: std::collections::BTreeMap<String, FileEditBatch> = std::collections::BTreeMap::new();

    for edit in edits {
        if let PathOp::Replace { new_raw } = &edit.op
            && let Some(problem) = validate_edit_value(&edit.source, new_raw, cfg!(windows))
        {
            bail!("{}: {problem}", edit.source.location_label());
        }
        match &edit.source {
            EditSource::Settings { .. } => {
                bail!("goatty's settings (shell.path) are edited through host settings, not path edits");
            }
            EditSource::WindowsSystem { raw, index } => {
                win_sys_ops.push((WindowsRegistryOp { index: *index, raw: raw.clone(), op: edit.op.clone() }, edit.clone()));
            }
            EditSource::WindowsUser { raw, index } => {
                win_user_ops.push((WindowsRegistryOp { index: *index, raw: raw.clone(), op: edit.op.clone() }, edit.clone()));
            }
            EditSource::File { path, shown, line, raw, line_text, refresh_import } => {
                let entry = file_ops.entry(path.clone()).or_insert_with(|| FileEditBatch {
                    shown: shown.clone(),
                    refresh_import: false,
                    ops: Vec::new(),
                    originals: Vec::new(),
                });
                entry.refresh_import |= *refresh_import;
                entry.ops.push(FileLineEdit { line: *line, raw: raw.clone(), line_text: line_text.clone(), op: edit.op.clone() });
                entry.originals.push(edit.clone());
            }
        }
    }

    if (!win_sys_ops.is_empty() || !win_user_ops.is_empty()) && !cfg!(windows) {
        bail!("Windows Registry PATH can only be edited on a Windows host");
    }

    // Preflight all dotfile targets before mutating anything (or showing UAC).
    for (path_str, batch) in &file_ops {
        let path = Path::new(path_str);
        if !is_writable_file(path) {
            bail!("{} isn't writable", batch.shown);
        }
        let original = std::fs::read_to_string(path).with_context(|| format!("read {}", batch.shown))?;
        let powershell = is_ps1_path(path_str);
        apply_file_text_edits(&original, &batch.ops, powershell).with_context(|| format!("edit {}", batch.shown))?;
    }

    let mut result = EditResult::default();
    let refreshed_windows_path;

    #[cfg(windows)]
    {
        if !win_sys_ops.is_empty() || !win_user_ops.is_empty() {
            let win_res = win::apply_registry_edits(dirs, &win_sys_ops, &win_user_ops, daemon_exe, current_inherited_path)?;
            if win_res.cancelled {
                return Ok(AppliedEdits { result: EditResult { cancelled: true, ..EditResult::default() }, refreshed_windows_path: None });
            }
            result.applied += win_res.applied;
            result.targets.extend(win_res.targets);
            result.backups.extend(win_res.backups);
            result.completed.extend(win_res.completed);
            result.errors.extend(win_res.errors);
            refreshed_windows_path = win_res.refreshed_path;
        } else {
            refreshed_windows_path = None;
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (daemon_exe, current_inherited_path);
        refreshed_windows_path = None;
    }

    // Apply dotfile edits, preserving any already-committed targets if a later
    // file fails between preflight and write.
    for (path_str, batch) in file_ops {
        let file_res = (|| -> Result<Option<(usize, PathBuf)>> {
            let path = Path::new(&path_str);
            if !is_writable_file(path) {
                bail!("{} isn't writable", batch.shown);
            }
            let original = std::fs::read_to_string(path).with_context(|| format!("read {}", batch.shown))?;
            let powershell = is_ps1_path(&path_str);
            let (updated, count) =
                apply_file_text_edits(&original, &batch.ops, powershell).with_context(|| format!("edit {}", batch.shown))?;
            if count > 0 && updated != original {
                let bak = write_backup(dirs, &batch.shown, original.as_bytes())?;
                write_file_atomic(path, &updated)?;
                Ok(Some((count, bak)))
            } else {
                Ok(None)
            }
        })();
        match file_res {
            Ok(Some((count, bak))) => {
                result.applied += count;
                result.targets.push(batch.shown);
                result.backups.push(tilde(&bak));
                result.completed.extend(batch.originals);
                if batch.refresh_import {
                    result.refreshed_import = true;
                }
            }
            Ok(None) => {
                result.completed.extend(batch.originals);
            }
            Err(e) => {
                if result.applied == 0 && result.completed.is_empty() && result.errors.is_empty() {
                    return Err(e);
                }
                result.errors.push(format!("{e:#}"));
            }
        }
    }

    Ok(AppliedEdits { result, refreshed_windows_path })
}

// ---- Windows Registry + UAC helper ------------------------------------------

/// Plan written by non-elevated `goattyd`/`goatty` and read by the elevated
/// `apply-system-path` helper process on Windows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElevatedPlan {
    pub ops: Vec<WindowsRegistryOp>,
}

/// Outcome written by the elevated `apply-system-path` helper process.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElevatedResult {
    pub ok: bool,
    pub applied: usize,
    #[serde(default)]
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Verify that `bytes` matches the expected SHA-256 hex digest passed on the
/// UAC-bound command line before deserializing an [`ElevatedPlan`].
pub fn verify_plan_sha256(bytes: &[u8], expected_sha256: &str) -> Result<()> {
    let actual = crate::install::sha256_hex(bytes);
    if !actual.eq_ignore_ascii_case(expected_sha256.trim()) {
        bail!("elevated PATH plan checksum mismatch (refusing to apply modified plan)");
    }
    Ok(())
}

/// Entry point for the hidden `apply-system-path --plan … --result … --sha256 …`
/// CLI subcommand on Windows (invoked via `ShellExecuteExW("runas")`).
pub fn run_elevated_plan(plan_path: &Path, result_path: &Path, expected_sha256: &str) -> Result<()> {
    #[cfg(windows)]
    {
        use std::io::Write as _;
        // Atomically create the result file with `create_new(true)` BEFORE
        // touching HKLM so we never follow or truncate a pre-existing file or
        // symlink at `result_path`, and we retain an open handle for the write.
        let mut result_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(result_path)
            .with_context(|| format!("create fresh elevated result file {}", result_path.display()))?;
        let outcome = win::execute_elevated_plan(plan_path, expected_sha256);
        let res = match &outcome {
            Ok(applied) => ElevatedResult { ok: true, applied: *applied, sha256: expected_sha256.trim().to_owned(), error: None },
            Err(e) => ElevatedResult { ok: false, applied: 0, sha256: expected_sha256.trim().to_owned(), error: Some(format!("{e:#}")) },
        };
        let json = serde_json::to_vec(&res).context("serialize elevated PATH result")?;
        result_file.write_all(&json).with_context(|| format!("write elevated result {}", result_path.display()))?;
        result_file.sync_all().with_context(|| format!("sync elevated result {}", result_path.display()))?;
        outcome.map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = (plan_path, result_path, expected_sha256);
        bail!("apply-system-path is only supported on Windows")
    }
}

/// Snapshot of Windows Registry PATHs (expanded + raw) for `path_report`.
#[cfg(windows)]
pub(crate) struct WindowsSnapshot {
    pub elevated: bool,
    /// `(raw, expanded)` pairs for `HKLM\...\Environment\Path`.
    pub system: Vec<(String, String)>,
    /// `(raw, expanded)` pairs for `HKCU\Environment\Path`.
    pub user: Vec<(String, String)>,
}

#[cfg(windows)]
pub(crate) fn read_windows_snapshot() -> WindowsSnapshot {
    win::read_snapshot()
}

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use anyhow::{Context, Result, bail};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
        RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_HIDE, SendMessageTimeoutW, WM_SETTINGCHANGE};

    use super::{
        ElevatedPlan, ElevatedResult, PathEdit, WindowsRegistryOp, WindowsSnapshot, apply_windows_list_ops_inner,
        choose_registry_expand_sz, join_windows_path, merge_refreshed_windows_path, split_windows_path, unique_seq, verify_plan_sha256,
        write_backup,
    };
    use crate::dirs::Dirs;
    use crate::setup::tilde;

    const SYSTEM_ENV_SUBKEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
    const USER_ENV_SUBKEY: &str = "Environment";
    const ELEVATED_WAIT_MS: u32 = 60_000;

    #[derive(Clone, Copy)]
    enum Scope {
        User,
        System,
    }

    impl Scope {
        fn hive(self) -> HKEY {
            match self {
                Scope::User => HKEY_CURRENT_USER,
                Scope::System => HKEY_LOCAL_MACHINE,
            }
        }

        fn subkey(self) -> &'static str {
            match self {
                Scope::User => USER_ENV_SUBKEY,
                Scope::System => SYSTEM_ENV_SUBKEY,
            }
        }
    }

    struct OwnedKey(HKEY);
    impl Drop for OwnedKey {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an open registry key owned by this guard.
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
    }

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: `self.0` is a valid Win32 handle owned by this guard.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn wide_nul(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn wide_os_nul(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    /// Expand `%VAR%` references using Windows' `ExpandEnvironmentStringsW`.
    fn expand_env(raw: &str) -> String {
        if !raw.contains('%') {
            return raw.to_owned();
        }
        let src = wide_nul(raw);
        // SAFETY: `src` is NUL-terminated UTF-16; passing null/0 queries required buffer size.
        let needed = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), null_mut(), 0) };
        if needed == 0 {
            return raw.to_owned();
        }
        let mut buf = vec![0u16; needed as usize];
        // SAFETY: `buf` has space for `needed` UTF-16 code units.
        let written = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), needed) };
        if written == 0 || written > needed {
            return raw.to_owned();
        }
        while buf.last() == Some(&0) {
            buf.pop();
        }
        String::from_utf16_lossy(&buf)
    }

    /// Expand `raw` only when the Registry value's actual type is `REG_EXPAND_SZ`.
    fn expand_for_type(raw: &str, value_type: REG_VALUE_TYPE) -> String {
        if value_type == REG_EXPAND_SZ { expand_env(raw) } else { raw.to_owned() }
    }

    struct RegPathValue {
        entries: Vec<String>,
        value_type: REG_VALUE_TYPE,
        raw_string: String,
    }

    fn read_registry_path(scope: Scope) -> Result<RegPathValue> {
        let subkey = wide_nul(scope.subkey());
        let mut hkey: HKEY = null_mut();
        // SAFETY: `subkey` is NUL-terminated UTF-16; `hkey` receives the opened handle.
        let rc = unsafe { RegOpenKeyExW(scope.hive(), subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(RegPathValue { entries: Vec::new(), value_type: REG_EXPAND_SZ, raw_string: String::new() });
        }
        if rc != ERROR_SUCCESS {
            bail!("open registry key {} failed (error {rc})", scope.subkey());
        }
        let key = OwnedKey(hkey);
        let name = wide_nul("Path");
        let mut value_type: REG_VALUE_TYPE = 0;
        let mut byte_len: u32 = 0;
        // SAFETY: querying required byte length with null data pointer.
        let rc = unsafe { RegQueryValueExW(key.0, name.as_ptr(), null(), &mut value_type, null_mut(), &mut byte_len) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(RegPathValue { entries: Vec::new(), value_type: REG_EXPAND_SZ, raw_string: String::new() });
        }
        if rc != ERROR_SUCCESS && rc != ERROR_MORE_DATA {
            bail!("read registry Path from {} failed (error {rc})", scope.subkey());
        }
        if byte_len == 0 {
            return Ok(RegPathValue { entries: Vec::new(), value_type: REG_EXPAND_SZ, raw_string: String::new() });
        }
        let u16_len = (byte_len as usize).div_ceil(2);
        let mut buf = vec![0u16; u16_len];
        let mut actual_len = (buf.len() * 2) as u32;
        // SAFETY: `buf` is properly allocated for `actual_len` bytes.
        let rc = unsafe { RegQueryValueExW(key.0, name.as_ptr(), null(), &mut value_type, buf.as_mut_ptr().cast(), &mut actual_len) };
        if rc != ERROR_SUCCESS {
            bail!("read registry Path from {} failed (error {rc})", scope.subkey());
        }
        let valid_u16 = (actual_len as usize) / 2;
        buf.truncate(valid_u16);
        while buf.last() == Some(&0) {
            buf.pop();
        }
        let raw_string = String::from_utf16_lossy(&buf);
        let value_type = if value_type == REG_SZ || value_type == REG_EXPAND_SZ { value_type } else { REG_EXPAND_SZ };
        Ok(RegPathValue { entries: split_windows_path(&raw_string), value_type, raw_string })
    }

    enum WriteOutcome {
        Written,
        AccessDenied,
    }

    fn write_registry_path(scope: Scope, entries: &[String], reg_type: REG_VALUE_TYPE) -> Result<WriteOutcome> {
        let subkey = wide_nul(scope.subkey());
        let mut hkey: HKEY = null_mut();
        // SAFETY: `subkey` is NUL-terminated UTF-16; opens the key for writing values.
        let rc = unsafe { RegOpenKeyExW(scope.hive(), subkey.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) };
        if rc == ERROR_ACCESS_DENIED {
            return Ok(WriteOutcome::AccessDenied);
        }
        if rc != ERROR_SUCCESS {
            bail!("open registry key {} for writing failed (error {rc})", scope.subkey());
        }
        let key = OwnedKey(hkey);
        let joined = join_windows_path(entries);
        let name = wide_nul("Path");
        let wide = wide_nul(&joined);
        let byte_len = u32::try_from(wide.len() * 2).context("Windows PATH is too long for the registry")?;
        // SAFETY: `wide` is NUL-terminated UTF-16 with byte length `byte_len`.
        let rc = unsafe { RegSetValueExW(key.0, name.as_ptr(), 0, reg_type, wide.as_ptr().cast(), byte_len) };
        if rc == ERROR_ACCESS_DENIED {
            return Ok(WriteOutcome::AccessDenied);
        }
        if rc != ERROR_SUCCESS {
            bail!("write registry Path to {} failed (error {rc})", scope.subkey());
        }
        Ok(WriteOutcome::Written)
    }

    fn broadcast_env_change() {
        let param = wide_nul("Environment");
        let mut result: usize = 0;
        // SAFETY: `param` is a valid NUL-terminated UTF-16 string passed as LPARAM for WM_SETTINGCHANGE.
        unsafe {
            SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, param.as_ptr() as isize, SMTO_ABORTIFHUNG, 5000, &mut result);
        }
    }

    fn is_elevated() -> bool {
        let mut token: HANDLE = null_mut();
        // SAFETY: querying current process token with TOKEN_QUERY.
        let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if ok == 0 || token.is_null() {
            return false;
        }
        let token = OwnedHandle(token);
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut out_len: u32 = 0;
        // SAFETY: `elev` is sized to `size_of::<TOKEN_ELEVATION>()` for `TokenElevation`.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenElevation,
                (&raw mut elev).cast(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut out_len,
            )
        };
        ok != 0 && elev.TokenIsElevated != 0
    }

    fn is_interactive_session() -> bool {
        let mut session_id: u32 = 0;
        // SAFETY: `GetCurrentProcessId` returns this process's PID; `session_id` is a valid out pointer.
        let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) };
        ok != 0 && session_id != 0
    }

    pub(super) fn read_snapshot() -> WindowsSnapshot {
        let read_pairs = |scope: Scope| -> Vec<(String, String)> {
            read_registry_path(scope)
                .map(|v| {
                    let vt = v.value_type;
                    v.entries.into_iter().map(|raw| (raw.clone(), expand_for_type(&raw, vt))).collect()
                })
                .unwrap_or_default()
        };
        WindowsSnapshot { elevated: is_elevated(), system: read_pairs(Scope::System), user: read_pairs(Scope::User) }
    }

    pub(super) struct RegistryApplyOutcome {
        pub applied: usize,
        pub targets: Vec<String>,
        pub backups: Vec<String>,
        pub completed: Vec<PathEdit>,
        pub errors: Vec<String>,
        pub cancelled: bool,
        pub refreshed_path: Option<String>,
    }

    fn quote_win_arg(s: &str) -> String {
        if !s.is_empty() && !s.chars().any(|c| c.is_ascii_whitespace() || c == '"') {
            return s.to_owned();
        }
        let mut out = String::from('"');
        let mut backslashes = 0usize;
        for c in s.chars() {
            if c == '\\' {
                backslashes += 1;
            } else if c == '"' {
                for _ in 0..backslashes * 2 + 1 {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            } else {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(c);
            }
        }
        for _ in 0..backslashes * 2 {
            out.push('\\');
        }
        out.push('"');
        out
    }

    enum ElevationOutcome {
        Applied(usize),
        Cancelled,
    }

    fn apply_system_path_elevated(dirs: &Dirs, ops: &[WindowsRegistryOp], helper_exe: &Path) -> Result<ElevationOutcome> {
        if !is_interactive_session() {
            bail!(
                "Can't ask for administrator permission in a non-interactive session. Edit Windows system PATH from a local desktop session, or run goattyd as administrator."
            );
        }
        let tmp_dir = dirs.path_backups();
        std::fs::create_dir_all(&tmp_dir).with_context(|| format!("create {}", tmp_dir.display()))?;
        let tag = format!("{}-{}", std::process::id(), unique_seq());
        let plan_path = tmp_dir.join(format!(".system-path-plan-{tag}.json"));
        let result_path = tmp_dir.join(format!(".system-path-result-{tag}.json"));

        struct Cleanup<'a> {
            plan: &'a Path,
            result: &'a Path,
            keep: bool,
        }
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                if !self.keep {
                    let _ = std::fs::remove_file(self.plan);
                    let _ = std::fs::remove_file(self.result);
                }
            }
        }
        let mut cleanup = Cleanup { plan: &plan_path, result: &result_path, keep: false };

        let plan_json = serde_json::to_vec(&ElevatedPlan { ops: ops.to_vec() })?;
        let plan_sha256 = crate::install::sha256_hex(&plan_json);
        std::fs::write(&plan_path, &plan_json).with_context(|| format!("write {}", plan_path.display()))?;

        let verb = wide_nul("runas");
        let file = wide_os_nul(helper_exe.as_os_str());
        let params_str = format!(
            "apply-system-path --plan {} --result {} --sha256 {}",
            quote_win_arg(&plan_path.to_string_lossy()),
            quote_win_arg(&result_path.to_string_lossy()),
            plan_sha256,
        );
        let params = wide_nul(&params_str);

        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: verb.as_ptr(),
            lpFile: file.as_ptr(),
            lpParameters: params.as_ptr(),
            nShow: SW_HIDE,
            ..Default::default()
        };

        // SAFETY: `sei` has valid `cbSize` and pointers to live NUL-terminated UTF-16 buffers.
        let ok = unsafe { ShellExecuteExW(&mut sei) };
        if ok == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error().is_some_and(|c| c as u32 == ERROR_CANCELLED) {
                return Ok(ElevationOutcome::Cancelled);
            }
            return Err(err).context("request administrator permission to edit Windows system PATH");
        }
        if sei.hProcess.is_null() {
            bail!("elevated helper process didn't return a handle");
        }
        let proc_handle = OwnedHandle(sei.hProcess);

        let read_verified_result = |path: &Path, expected_sha: &str| -> Option<ElevatedResult> {
            let meta = std::fs::symlink_metadata(path).ok()?;
            if !meta.file_type().is_file() {
                return None;
            }
            let bytes = std::fs::read(path).ok()?;
            let res: ElevatedResult = serde_json::from_slice(&bytes).ok()?;
            res.sha256.eq_ignore_ascii_case(expected_sha).then_some(res)
        };

        // SAFETY: `proc_handle.0` is a valid process handle from `ShellExecuteExW`.
        let wait = unsafe { WaitForSingleObject(proc_handle.0, ELEVATED_WAIT_MS) };
        if wait != WAIT_OBJECT_0 {
            // Check if the helper wrote a verified result right at the timeout boundary.
            if let Some(res) = read_verified_result(&result_path, &plan_sha256) {
                if res.ok {
                    return Ok(ElevationOutcome::Applied(res.applied));
                }
                bail!("{}", res.error.unwrap_or_else(|| "elevated helper failed".into()));
            }
            // Keep the plan/result files intact so a still-running helper isn't raced.
            cleanup.keep = true;
            bail!(
                "timed out waiting for the administrator helper to finish updating Windows system PATH; wait a moment and click Check again before retrying"
            );
        }
        let mut exit_code: u32 = 1;
        // SAFETY: `proc_handle.0` has exited; reading its exit code.
        unsafe {
            GetExitCodeProcess(proc_handle.0, &mut exit_code);
        }

        if let Some(res) = read_verified_result(&result_path, &plan_sha256) {
            if exit_code == 0 && res.ok {
                return Ok(ElevationOutcome::Applied(res.applied));
            }
            bail!("{}", res.error.unwrap_or_else(|| format!("elevated helper exited with status {exit_code}")));
        }
        if exit_code == 0 {
            bail!("elevated helper exited without writing a verified result file")
        } else {
            bail!("failed to update Windows system PATH (exit status {exit_code})")
        }
    }

    pub(super) fn execute_elevated_plan(plan_path: &Path, expected_sha256: &str) -> Result<usize> {
        let bytes = std::fs::read(plan_path).with_context(|| format!("read {}", plan_path.display()))?;
        verify_plan_sha256(&bytes, expected_sha256)?;
        let plan: ElevatedPlan = serde_json::from_slice(&bytes).context("parse elevated PATH plan")?;
        let current = read_registry_path(Scope::System)?;
        let (updated, applied, untouched) = apply_windows_list_ops_inner(&current.entries, &plan.ops, false)?;
        if applied > 0 && updated != current.entries {
            let expand = choose_registry_expand_sz(current.value_type == REG_EXPAND_SZ, &untouched, &plan.ops)?;
            let reg_type = if expand { REG_EXPAND_SZ } else { REG_SZ };
            match write_registry_path(Scope::System, &updated, reg_type)? {
                WriteOutcome::Written => {}
                WriteOutcome::AccessDenied => bail!("administrator permission is required to edit Windows system PATH"),
            }
        }
        Ok(applied)
    }

    pub(super) fn apply_registry_edits(
        dirs: &Dirs,
        sys_pairs: &[(WindowsRegistryOp, PathEdit)],
        user_pairs: &[(WindowsRegistryOp, PathEdit)],
        daemon_exe: Option<&Path>,
        current_inherited_path: &str,
    ) -> Result<RegistryApplyOutcome> {
        let sys_ops: Vec<WindowsRegistryOp> = sys_pairs.iter().map(|(o, _)| o.clone()).collect();
        let user_ops: Vec<WindowsRegistryOp> = user_pairs.iter().map(|(o, _)| o.clone()).collect();

        let sys_before = read_registry_path(Scope::System)?;
        let user_before = read_registry_path(Scope::User)?;

        // Pre-validate both lists and value-type rules before touching anything.
        let (sys_after, sys_count, sys_untouched) = if sys_ops.is_empty() {
            (sys_before.entries.clone(), 0, sys_before.entries.clone())
        } else {
            apply_windows_list_ops_inner(&sys_before.entries, &sys_ops, false)?
        };
        let sys_expand = if sys_ops.is_empty() {
            sys_before.value_type == REG_EXPAND_SZ
        } else {
            choose_registry_expand_sz(sys_before.value_type == REG_EXPAND_SZ, &sys_untouched, &sys_ops)?
        };
        let (user_after_initial, user_count_initial, user_untouched_initial) = if user_ops.is_empty() {
            (user_before.entries.clone(), 0, user_before.entries.clone())
        } else {
            apply_windows_list_ops_inner(&user_before.entries, &user_ops, false)?
        };
        let user_expand_initial = if user_ops.is_empty() {
            user_before.value_type == REG_EXPAND_SZ
        } else {
            choose_registry_expand_sz(user_before.value_type == REG_EXPAND_SZ, &user_untouched_initial, &user_ops)?
        };

        let sys_changed = sys_count > 0 && sys_after != sys_before.entries;
        let user_changed_initial = user_count_initial > 0 && user_after_initial != user_before.entries;
        if !sys_changed && !user_changed_initial {
            let mut completed = Vec::new();
            completed.extend(sys_pairs.iter().map(|(_, e)| e.clone()));
            completed.extend(user_pairs.iter().map(|(_, e)| e.clone()));
            return Ok(RegistryApplyOutcome {
                applied: 0,
                targets: Vec::new(),
                backups: Vec::new(),
                completed,
                errors: Vec::new(),
                cancelled: false,
                refreshed_path: None,
            });
        }

        let mut outcome = RegistryApplyOutcome {
            applied: 0,
            targets: Vec::new(),
            backups: Vec::new(),
            completed: Vec::new(),
            errors: Vec::new(),
            cancelled: false,
            refreshed_path: None,
        };

        let reg_type_name = |t: REG_VALUE_TYPE| if t == REG_EXPAND_SZ { "REG_EXPAND_SZ" } else { "REG_SZ" };

        // Backup before writing anything (including original Registry value types
        // so restoration preserves REG_SZ vs REG_EXPAND_SZ); if UAC is cancelled
        // we remove it so cancelling leaves no trace.
        let backup_payload = serde_json::to_vec_pretty(&serde_json::json!({
            "system_path": sys_before.raw_string,
            "system_type": reg_type_name(sys_before.value_type),
            "user_path": user_before.raw_string,
            "user_type": reg_type_name(user_before.value_type),
        }))?;
        let bak_path = write_backup(dirs, "windows-path.json", &backup_payload)?;
        outcome.backups.push(tilde(&bak_path));

        // 1. System PATH first: if UAC is cancelled, nothing was written yet.
        let mut final_sys_entries = sys_after;
        let mut final_sys_type = if sys_expand { REG_EXPAND_SZ } else { REG_SZ };
        let mut waited_for_elevation = false;
        if sys_changed {
            match write_registry_path(Scope::System, &final_sys_entries, final_sys_type)? {
                WriteOutcome::Written => {
                    outcome.applied += sys_count;
                    outcome.targets.push("Windows system PATH".into());
                    outcome.completed.extend(sys_pairs.iter().map(|(_, e)| e.clone()));
                }
                WriteOutcome::AccessDenied => {
                    let helper = daemon_exe
                        .map(Path::to_path_buf)
                        .or_else(|| std::env::current_exe().ok())
                        .context("couldn't locate goatty binary for elevation")?;
                    waited_for_elevation = true;
                    match apply_system_path_elevated(dirs, &sys_ops, &helper)? {
                        ElevationOutcome::Cancelled => {
                            let _ = std::fs::remove_file(&bak_path);
                            outcome.backups.clear();
                            outcome.cancelled = true;
                            return Ok(outcome);
                        }
                        ElevationOutcome::Applied(n) => {
                            outcome.applied += n;
                            outcome.targets.push("Windows system PATH".into());
                            outcome.completed.extend(sys_pairs.iter().map(|(_, e)| e.clone()));
                            if let Ok(live) = read_registry_path(Scope::System) {
                                final_sys_entries = live.entries;
                                final_sys_type = live.value_type;
                            }
                        }
                    }
                }
            }
        } else if !sys_pairs.is_empty() {
            outcome.completed.extend(sys_pairs.iter().map(|(_, e)| e.clone()));
        }

        // 2. User PATH (no elevation needed). If we waited for UAC, re-read
        //    live User PATH and rebase operations so concurrent installer
        //    additions aren't overwritten.
        let mut final_user_entries = user_before.entries.clone();
        let mut final_user_type = user_before.value_type;
        if !user_ops.is_empty() {
            let user_write_res: Result<(Vec<String>, REG_VALUE_TYPE, usize)> = (|| {
                let (live_user, entries_to_write, count, reg_type) = if waited_for_elevation {
                    let live = read_registry_path(Scope::User)?;
                    let (rebased, cnt, untouched) = apply_windows_list_ops_inner(&live.entries, &user_ops, true)?;
                    let expand = choose_registry_expand_sz(live.value_type == REG_EXPAND_SZ, &untouched, &user_ops)?;
                    if live.raw_string != user_before.raw_string || live.value_type != user_before.value_type {
                        let extra_bak = serde_json::to_vec_pretty(&serde_json::json!({
                            "user_path": live.raw_string,
                            "user_type": reg_type_name(live.value_type),
                        }))?;
                        let p = write_backup(dirs, "windows-user-path.json", &extra_bak)?;
                        outcome.backups.push(tilde(&p));
                    }
                    let rt = if expand { REG_EXPAND_SZ } else { REG_SZ };
                    (live, rebased, cnt, rt)
                } else {
                    let rt = if user_expand_initial { REG_EXPAND_SZ } else { REG_SZ };
                    (
                        RegPathValue {
                            entries: user_before.entries.clone(),
                            value_type: user_before.value_type,
                            raw_string: user_before.raw_string.clone(),
                        },
                        user_after_initial,
                        user_count_initial,
                        rt,
                    )
                };
                if count > 0 && entries_to_write != live_user.entries {
                    match write_registry_path(Scope::User, &entries_to_write, reg_type)? {
                        WriteOutcome::Written => Ok((entries_to_write, reg_type, count)),
                        WriteOutcome::AccessDenied => bail!("access denied writing Windows user PATH"),
                    }
                } else {
                    Ok((live_user.entries, live_user.value_type, 0))
                }
            })();

            match user_write_res {
                Ok((entries, rt, count)) => {
                    final_user_entries = entries;
                    final_user_type = rt;
                    if count > 0 {
                        outcome.applied += count;
                        outcome.targets.push("Windows user PATH".into());
                    }
                    outcome.completed.extend(user_pairs.iter().map(|(_, e)| e.clone()));
                }
                Err(e) => {
                    if outcome.applied == 0 {
                        return Err(e);
                    }
                    outcome.errors.push(format!("Windows user PATH: {e:#}"));
                }
            }
        }

        // Notify Explorer and new desktop processes of the environment change.
        if outcome.applied > 0 {
            broadcast_env_change();

            let old_expanded: Vec<String> = sys_before
                .entries
                .iter()
                .map(|e| expand_for_type(e, sys_before.value_type))
                .chain(user_before.entries.iter().map(|e| expand_for_type(e, user_before.value_type)))
                .collect();
            let new_expanded: Vec<String> = final_sys_entries
                .iter()
                .map(|e| expand_for_type(e, final_sys_type))
                .chain(final_user_entries.iter().map(|e| expand_for_type(e, final_user_type)))
                .collect();
            outcome.refreshed_path = Some(merge_refreshed_windows_path(current_inherited_path, &old_expanded, &new_expanded));
        }

        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_list_ops_remove_and_replace_without_index_drift() {
        let live = vec![
            r"%SystemRoot%\system32".to_owned(),
            r"C:\OldTool\bin".to_owned(),
            r"C:\Java\jdk-17\bin".to_owned(),
            r"C:\Dead\bin".to_owned(),
            r"C:\ConcurrentInstaller\bin".to_owned(),
        ];
        let ops = vec![
            WindowsRegistryOp { index: 1, raw: r"C:\OldTool\bin".into(), op: PathOp::Remove },
            WindowsRegistryOp {
                index: 2,
                raw: r"C:\Java\jdk-17\bin".into(),
                op: PathOp::Replace { new_raw: r"C:\Java\jdk-21\bin".into() },
            },
            WindowsRegistryOp { index: 3, raw: r"C:\Dead\bin".into(), op: PathOp::Remove },
        ];
        let (updated, applied) = apply_windows_list_ops(&live, &ops).unwrap();
        assert_eq!(applied, 3);
        assert_eq!(
            updated,
            vec![r"%SystemRoot%\system32", r"C:\Java\jdk-21\bin", r"C:\ConcurrentInstaller\bin"],
            "concurrently added entry is preserved"
        );
    }

    #[test]
    fn windows_list_ops_fallback_matches_shifted_index() {
        // Another tool prepended an entry before our snapshot.
        let live = vec![r"C:\Prepended\bin".into(), r"C:\Dead\bin".into(), r"C:\Keep\bin".into()];
        let ops = vec![WindowsRegistryOp { index: 0, raw: r"C:\Dead\bin".into(), op: PathOp::Remove }];
        let (updated, applied) = apply_windows_list_ops(&live, &ops).unwrap();
        assert_eq!(applied, 1);
        assert_eq!(updated, vec![r"C:\Prepended\bin", r"C:\Keep\bin"]);
    }

    #[test]
    fn reg_sz_stays_literal_unless_replacement_introduces_env_var_safely() {
        let untouched_with_pct = vec![r"C:\Literal%NAME%\bin".to_owned()];
        let remove_op = vec![WindowsRegistryOp { index: 1, raw: r"C:\Dead".into(), op: PathOp::Remove }];
        assert!(!choose_registry_expand_sz(false, &untouched_with_pct, &remove_op).unwrap());

        let env_replace =
            vec![WindowsRegistryOp { index: 1, raw: r"C:\Old".into(), op: PathOp::Replace { new_raw: r"%USERPROFILE%\bin".into() } }];
        assert!(choose_registry_expand_sz(false, &untouched_with_pct, &env_replace).is_err());
        assert!(choose_registry_expand_sz(false, &[r"C:\Plain".to_owned()], &env_replace).unwrap());
        assert!(choose_registry_expand_sz(true, &untouched_with_pct, &remove_op).unwrap());
    }

    #[test]
    fn verify_plan_sha256_detects_tampering() {
        let plan = br#"{"ops":[]}"#;
        let digest = crate::install::sha256_hex(plan);
        assert!(verify_plan_sha256(plan, &digest).is_ok());
        assert!(verify_plan_sha256(br#"{"ops":[{"index":0,"raw":"x","op":{"op":"remove"}}]}"#, &digest).is_err());
    }

    #[test]
    fn merge_refreshed_windows_path_preserves_extra_process_entries() {
        let current = r"C:\Windows\System32;C:\Old\bin;C:\VCTools\bin";
        let old_reg = vec![r"C:\Windows\System32".into(), r"C:\Old\bin".into()];
        let new_reg = vec![r"C:\Windows\System32".into(), r"C:\New\bin".into()];
        let merged = merge_refreshed_windows_path(current, &old_reg, &new_reg);
        assert_eq!(merged, r"C:\Windows\System32;C:\New\bin;C:\VCTools\bin");
    }

    #[test]
    fn validates_windows_and_unix_edit_values() {
        let win_sys = EditSource::WindowsSystem { raw: r"C:\a".into(), index: 0 };
        assert_eq!(validate_edit_value(&win_sys, r"%SystemRoot%\system32", true), None);
        assert_eq!(validate_edit_value(&win_sys, r"C:\Tools\bin", true), None);
        assert_eq!(validate_edit_value(&win_sys, r"\\server\share\bin", true), None);
        assert!(validate_edit_value(&win_sys, r"~\bin", true).is_some());
        assert!(validate_edit_value(&win_sys, r"C:\a;C:\b", true).is_some());

        let unix_file = EditSource::File {
            path: "/home/u/.zshenv".into(),
            shown: "~/.zshenv".into(),
            line: 1,
            raw: "$HOME/bin".into(),
            line_text: None,
            refresh_import: false,
        };
        assert_eq!(validate_edit_value(&unix_file, "$HOME/.local/bin", false), None);
        assert_eq!(validate_edit_value(&unix_file, "/opt/tool/bin", false), None);
        assert_eq!(validate_edit_value(&unix_file, "~/bin", false), None);
        assert!(validate_edit_value(&unix_file, "/a:/b", false).is_some());
        assert!(validate_edit_value(&unix_file, "$(evil)", false).is_some());
    }

    #[test]
    fn unix_scalar_dotfile_find_replace_and_remove() {
        let home = Path::new("/home/u");
        let text = "# comment\n\
                    export PATH=\"$HOME/.cargo/bin:/opt/old/bin:$PATH\" # tools\n\
                    export PATH=\"/dead/only:$PATH\"\n\
                    eval \"$(/opt/homebrew/bin/brew shellenv)\"\n";

        let m1 = find_in_text(text, "/home/u/.cargo/bin", Some(home), false).unwrap();
        assert_eq!(m1.line, 2);
        assert_eq!(m1.raw, "$HOME/.cargo/bin");
        let m2 = find_in_text(text, "/opt/old/bin", Some(home), false).unwrap();
        assert_eq!(m2.line, 2);
        assert_eq!(m2.raw, "/opt/old/bin");
        let m3 = find_in_text(text, "/dead/only", Some(home), false).unwrap();
        assert_eq!(m3.line, 3);
        assert_eq!(m3.raw, "/dead/only");
        // Dynamic brew shellenv line is NOT matched.
        assert_eq!(find_in_text(text, "/opt/homebrew/bin", Some(home), false), None);

        let (updated, count) = apply_file_text_edits(
            text,
            &[
                FileLineEdit {
                    line: 2,
                    raw: "/opt/old/bin".into(),
                    line_text: Some(m2.line_text),
                    op: PathOp::Replace { new_raw: "/opt/new/bin".into() },
                },
                FileLineEdit { line: 3, raw: "/dead/only".into(), line_text: Some(m3.line_text), op: PathOp::Remove },
            ],
            false,
        )
        .unwrap();
        assert_eq!(count, 2);
        assert_eq!(
            updated,
            "# comment\n\
             export PATH=\"$HOME/.cargo/bin:/opt/new/bin:$PATH\" # tools\n\
             eval \"$(/opt/homebrew/bin/brew shellenv)\"\n",
            "empty export PATH line is removed cleanly, comment and dynamic line preserved"
        );
    }

    #[test]
    fn home_tilde_replacements_expand_in_quoted_zsh_and_powershell() {
        let zsh = "export PATH=\"/opt/old:$PATH\"\n";
        let (updated, _) = apply_file_text_edits(
            zsh,
            &[FileLineEdit { line: 1, raw: "/opt/old".into(), line_text: None, op: PathOp::Replace { new_raw: "~/bin".into() } }],
            false,
        )
        .unwrap();
        assert_eq!(updated, "export PATH=\"$HOME/bin:$PATH\"\n");

        let ps = "$env:PATH = \"C:\\Old;$env:PATH\"\r\n";
        let (updated_ps, _) = apply_file_text_edits(
            ps,
            &[FileLineEdit { line: 1, raw: r"C:\Old".into(), line_text: None, op: PathOp::Replace { new_raw: r"~\bin".into() } }],
            true,
        )
        .unwrap();
        assert_eq!(updated_ps, "$env:PATH = \"$HOME\\bin;$env:PATH\"\r\n");
    }

    #[test]
    fn single_quoted_line_with_literal_dollar_refuses_quote_promotion() {
        let zsh = "export PATH='/opt/$TOOLS/bin:/opt/old'\n";
        assert!(
            apply_file_text_edits(
                zsh,
                &[FileLineEdit { line: 1, raw: "/opt/old".into(), line_text: None, op: PathOp::Replace { new_raw: "$HOME/new".into() } }],
                false,
            )
            .is_err()
        );
        // Plain absolute replacement keeps single quotes intact.
        let (ok, _) = apply_file_text_edits(
            zsh,
            &[FileLineEdit { line: 1, raw: "/opt/old".into(), line_text: None, op: PathOp::Replace { new_raw: "/opt/new".into() } }],
            false,
        )
        .unwrap();
        assert_eq!(ok, "export PATH='/opt/$TOOLS/bin:/opt/new'\n");

        let ps = "$env:PATH = 'C:\\$LITERAL;C:\\Old'\n";
        assert!(
            apply_file_text_edits(
                ps,
                &[FileLineEdit { line: 1, raw: r"C:\Old".into(), line_text: None, op: PathOp::Replace { new_raw: r"$HOME\bin".into() } }],
                true,
            )
            .is_err()
        );
    }

    #[test]
    fn heredocs_and_here_strings_are_skipped_and_utf8_lines_never_panic() {
        let zsh = "cat <<'EOF'\nexport PATH=\"/opt/tool:$PATH\"\nEOF\nexport PATH=\"/opt/tool:$PATH\"\n";
        let m = find_in_text(zsh, "/opt/tool", None, false).unwrap();
        assert_eq!(m.line, 4, "must skip line inside heredoc");

        // Multi-byte UTF-8 where byte 9 splits `é` must not panic.
        let ps = "Write-Éé 'hello'\n@\"\n$env:PATH = \"C:\\Tool;$env:PATH\"\n\"@\n$env:PATH = \"C:\\Tool;$env:PATH\"\n";
        let pm = find_in_text(ps, r"C:\Tool", None, true).unwrap();
        assert_eq!(pm.line, 5, "must skip here-string and handle non-ASCII lines safely");
    }

    #[test]
    fn stale_line_edit_is_rejected_instead_of_editing_another_branch() {
        let text = "if true; then\n  export PATH=\"/opt/other:$PATH\"\nelse\n  export PATH=\"/opt/tool:$PATH\"\nfi\n";
        // Claiming line 2 originally held `/opt/tool` must fail instead of touching line 4.
        let err = apply_file_text_edits(
            text,
            &[FileLineEdit {
                line: 2,
                raw: "/opt/tool".into(),
                line_text: Some("  export PATH=\"/opt/tool:$PATH\"".into()),
                op: PathOp::Remove,
            }],
            false,
        );
        assert!(err.is_err());
    }

    #[test]
    fn zsh_path_array_find_replace_and_remove() {
        let home = Path::new("/home/u");
        let text = "path=($HOME/bin /opt/dead $path)\npath+=(/opt/only-dead)\n";

        assert_eq!(find_in_text(text, "/opt/dead", Some(home), false).map(|m| (m.line, m.raw)), Some((1, "/opt/dead".into())));
        assert_eq!(find_in_text(text, "/opt/only-dead", Some(home), false).map(|m| (m.line, m.raw)), Some((2, "/opt/only-dead".into())));

        let (updated, count) = apply_file_text_edits(
            text,
            &[
                FileLineEdit { line: 1, raw: "$HOME/bin".into(), line_text: None, op: PathOp::Replace { new_raw: "$HOME/my bin".into() } },
                FileLineEdit { line: 1, raw: "/opt/dead".into(), line_text: None, op: PathOp::Remove },
                FileLineEdit { line: 2, raw: "/opt/only-dead".into(), line_text: None, op: PathOp::Remove },
            ],
            false,
        )
        .unwrap();
        assert_eq!(count, 3);
        assert_eq!(updated, "path=(\"$HOME/my bin\" $path)\n");
    }

    #[test]
    fn powershell_profile_find_replace_and_remove() {
        let home = Path::new(r"C:\Users\u");
        let text = "$env:PATH = \"$HOME\\bin;C:\\Old\\bin;$env:PATH\"\r\n\
                    $env:Path += ';C:\\Dead\\Only'\r\n";

        assert_eq!(find_in_text(text, r"C:\Users\u\bin", Some(home), true).map(|m| (m.line, m.raw)), Some((1, r"$HOME\bin".into())));
        assert_eq!(find_in_text(text, r"C:\Dead\Only", Some(home), true).map(|m| (m.line, m.raw)), Some((2, r"C:\Dead\Only".into())));

        let (updated, count) = apply_file_text_edits(
            text,
            &[
                FileLineEdit { line: 1, raw: r"C:\Old\bin".into(), line_text: None, op: PathOp::Replace { new_raw: r"C:\New\bin".into() } },
                FileLineEdit { line: 2, raw: r"C:\Dead\Only".into(), line_text: None, op: PathOp::Remove },
            ],
            true,
        )
        .unwrap();
        assert_eq!(count, 2);
        assert_eq!(updated, "$env:PATH = \"$HOME\\bin;C:\\New\\bin;$env:PATH\"\r\n");
    }

    #[test]
    fn apply_edits_rewrites_dotfile_and_creates_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(&tmp.path().join("xdg"));
        let zshenv = tmp.path().join(".zshenv");
        std::fs::write(&zshenv, "export FOO=1\nexport PATH=\"/dead/bin:$PATH\"\n").unwrap();

        let edits = vec![PathEdit {
            source: EditSource::File {
                path: zshenv.to_string_lossy().into_owned(),
                shown: "~/.zshenv".into(),
                line: 2,
                raw: "/dead/bin".into(),
                line_text: Some("export PATH=\"/dead/bin:$PATH\"".into()),
                refresh_import: false,
            },
            op: PathOp::Remove,
        }];
        let applied = apply_edits(&dirs, &edits, None, "").unwrap();
        assert_eq!(applied.result.applied, 1);
        assert_eq!(applied.result.targets, vec!["~/.zshenv"]);
        assert_eq!(applied.result.backups.len(), 1);
        assert_eq!(applied.result.completed, edits);
        assert!(applied.result.errors.is_empty());
        assert_eq!(std::fs::read_to_string(&zshenv).unwrap(), "export FOO=1\n");
    }

    #[test]
    fn zsh_path_array_quotes_glob_characters_on_replacement() {
        let text = "path=(/opt/old $path)\n";
        let (updated, count) = apply_file_text_edits(
            text,
            &[FileLineEdit {
                line: 1,
                raw: "/opt/old".into(),
                line_text: None,
                op: PathOp::Replace { new_raw: "/opt/tools/[v1]/bin".into() },
            }],
            false,
        )
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(updated, "path=(\"/opt/tools/[v1]/bin\" $path)\n");
    }

    #[test]
    fn removing_sole_entry_of_full_replacement_path_is_refused() {
        for (text, raw, is_ps) in [
            ("export PATH=\"/opt/only\"\n", "/opt/only", false),
            ("path=(/opt/only)\n", "/opt/only", false),
            ("$env:PATH = \"C:\\Only\"\n", r"C:\Only", true),
        ] {
            let err = apply_file_text_edits(text, &[FileLineEdit { line: 1, raw: raw.into(), line_text: None, op: PathOp::Remove }], is_ps);
            assert!(err.is_err(), "expected refusal for replacement assignment: {text}");
        }
    }

    #[test]
    fn windows_drive_root_does_not_match_drive_relative() {
        // `C:` (drive-relative) precedes `C:\` (drive root) so shifted-index lookup
        // must not confuse them.
        let entries = vec!["C:".to_string(), r"C:\".to_string(), r"C:\Tools".to_string()];
        let (updated, applied) =
            apply_windows_list_ops(&entries, &[WindowsRegistryOp { index: 0, raw: r"C:\".into(), op: PathOp::Remove }]).unwrap();
        assert_eq!(applied, 1);
        assert_eq!(updated, vec!["C:".to_string(), r"C:\Tools".to_string()]);
    }
}
