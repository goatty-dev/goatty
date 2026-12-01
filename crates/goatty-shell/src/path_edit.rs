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
/// Returns `(updated_entries, applied_count)`.
pub fn apply_windows_list_ops(entries: &[String], ops: &[WindowsRegistryOp]) -> Result<(Vec<String>, usize)> {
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
            (None, PathOp::Remove) => {
                // Already removed externally: nothing to do.
            }
            (None, PathOp::Replace { .. }) => {
                bail!("PATH entry {:?} is no longer in Windows PATH (refresh and try again)", item.raw);
            }
        }
    }

    let mut out = Vec::with_capacity(entries.len());
    for (entry, act) in entries.iter().zip(actions) {
        match act {
            None => out.push(entry.clone()),
            Some(PathOp::Remove) => {}
            Some(PathOp::Replace { new_raw }) => out.push(new_raw.trim().to_owned()),
        }
    }
    Ok((out, applied))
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
    for (idx, line) in text.lines().enumerate() {
        let parsed = if powershell { parse_ps_path_line(line) } else { parse_unix_path_line(line) };
        let Some(p) = parsed else { continue };
        for seg in p.entries() {
            let Some(exp) = expand_file_segment(&seg, home, powershell) else { continue };
            if normalize_compare(&exp, powershell) == want {
                return Some(FileMatch { line: idx + 1, raw: seg });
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
    /// Returns `Ok(None)` when the line became an empty/no-op PATH statement
    /// and should be deleted; `Ok(Some(new_line))` otherwise.
    fn apply(&mut self, edits: &[(String, PathOp)], powershell: bool) -> Result<(Option<String>, usize)> {
        let mut applied = 0usize;
        match self {
            ParsedLine::UnixScalar { prefix, quote, segments, trailing } => {
                let mut actions: Vec<Option<PathOp>> = vec![None; segments.len()];
                for (raw, op) in edits {
                    let Some(i) = segments.iter().enumerate().find(|(i, s)| **s == *raw && actions[*i].is_none()).map(|(i, _)| i) else {
                        if matches!(op, PathOp::Remove) {
                            continue;
                        }
                        bail!("entry {raw:?} is no longer on that line");
                    };
                    actions[i] = Some(op.clone());
                    applied += 1;
                }
                let mut next = Vec::with_capacity(segments.len());
                let mut quote = *quote;
                for (seg, act) in segments.iter().zip(actions) {
                    match act {
                        None => next.push(seg.clone()),
                        Some(PathOp::Remove) => {}
                        Some(PathOp::Replace { new_raw }) => {
                            let v = new_raw.trim().to_owned();
                            if (quote == Quote::None && v.chars().any(char::is_whitespace)) || (quote == Quote::Single && v.contains('$')) {
                                quote = Quote::Double;
                            }
                            next.push(v);
                        }
                    }
                }
                let has_real = next.iter().any(|s| !s.is_empty() && !is_unix_path_ref(s));
                if !has_real {
                    return Ok((None, applied));
                }
                let joined = next.join(":");
                let rhs = match quote {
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
                        if matches!(op, PathOp::Remove) {
                            continue;
                        }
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
                            let v = new_raw.trim().to_owned();
                            let nq = if v.chars().any(char::is_whitespace) || (*q == Quote::Single && v.contains('$')) {
                                Quote::Double
                            } else {
                                *q
                            };
                            next.push((v, nq));
                        }
                    }
                }
                let has_real = next.iter().any(|(s, _)| !s.is_empty() && !is_unix_path_ref(s));
                if !has_real || (*append && next.is_empty()) {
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
                        if matches!(op, PathOp::Remove) {
                            continue;
                        }
                        bail!("entry {raw:?} is no longer on that line");
                    };
                    actions[i] = Some(op.clone());
                    applied += 1;
                }
                let mut next = Vec::with_capacity(segments.len());
                let mut quote = *quote;
                for (seg, act) in segments.iter().zip(actions) {
                    match act {
                        None => next.push(seg.clone()),
                        Some(PathOp::Remove) => {}
                        Some(PathOp::Replace { new_raw }) => {
                            let v = new_raw.trim().to_owned();
                            if quote == Quote::Single && v.contains('$') {
                                quote = Quote::Double;
                            }
                            next.push(v);
                        }
                    }
                }
                let has_real = next.iter().any(|s| !s.is_empty() && !s.eq_ignore_ascii_case("$env:path"));
                if !has_real || (*append && next.is_empty()) {
                    return Ok((None, applied));
                }
                let mut joined = next.join(";");
                if *leading_semi && !joined.starts_with(';') {
                    joined.insert(0, ';');
                }
                let rhs = match quote {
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
    if trimmed_start.len() < 9 || !trimmed_start[..9].eq_ignore_ascii_case("$env:path") {
        return None;
    }
    let var_name = &trimmed_start[..9];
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

/// Apply `edits` (`(line_1based, raw, op)`) to file `text`.
/// Returns `(new_text, applied_count)`.
pub fn apply_file_text_edits(text: &str, edits: &[(usize, String, PathOp)], powershell: bool) -> Result<(String, usize)> {
    let raw_lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut by_line: std::collections::BTreeMap<usize, Vec<(String, PathOp)>> = std::collections::BTreeMap::new();

    // Resolve each edit to a 0-based line index before modifying any lines.
    for (line_1based, raw, op) in edits {
        let preferred = line_1based.saturating_sub(1);
        let line_has_raw = |idx: usize| -> bool {
            let Some(raw_line) = raw_lines.get(idx) else { return false };
            let stripped = raw_line.trim_end_matches(['\r', '\n']);
            let parsed = if powershell { parse_ps_path_line(stripped) } else { parse_unix_path_line(stripped) };
            parsed.is_some_and(|p| p.entries().iter().any(|e| e == raw))
        };
        let target_idx = if line_has_raw(preferred) { Some(preferred) } else { (0..raw_lines.len()).find(|&idx| line_has_raw(idx)) };
        match (target_idx, op) {
            (Some(idx), op) => by_line.entry(idx).or_default().push((raw.clone(), op.clone())),
            (None, PathOp::Remove) => {
                // Already removed externally: nothing to do.
            }
            (None, PathOp::Replace { .. }) => {
                bail!("PATH entry {raw:?} is no longer on line {line_1based} (refresh and try again)");
            }
        }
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
/// 1. Validates every edit up front before writing anything.
/// 2. On Windows, runs System PATH edits first (triggering at most ONE UAC
///    prompt if not already elevated), so cancelling UAC leaves everything
///    untouched.
/// 3. Applies Windows User PATH edits and writable dotfile edits, creating
///    backups in `Dirs::path_backups()` before modifying each target.
pub fn apply_edits(dirs: &Dirs, edits: &[PathEdit], daemon_exe: Option<&Path>, current_inherited_path: &str) -> Result<AppliedEdits> {
    if edits.is_empty() {
        return Ok(AppliedEdits { result: EditResult::default(), refreshed_windows_path: None });
    }

    struct FileEditBatch {
        shown: String,
        refresh_import: bool,
        ops: Vec<(usize, String, PathOp)>,
    }

    let mut win_sys_ops: Vec<WindowsRegistryOp> = Vec::new();
    let mut win_user_ops: Vec<WindowsRegistryOp> = Vec::new();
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
                win_sys_ops.push(WindowsRegistryOp { index: *index, raw: raw.clone(), op: edit.op.clone() });
            }
            EditSource::WindowsUser { raw, index } => {
                win_user_ops.push(WindowsRegistryOp { index: *index, raw: raw.clone(), op: edit.op.clone() });
            }
            EditSource::File { path, shown, line, raw, refresh_import } => {
                let entry = file_ops.entry(path.clone()).or_insert_with(|| FileEditBatch {
                    shown: shown.clone(),
                    refresh_import: false,
                    ops: Vec::new(),
                });
                entry.refresh_import |= *refresh_import;
                entry.ops.push((*line, raw.clone(), edit.op.clone()));
            }
        }
    }

    if (!win_sys_ops.is_empty() || !win_user_ops.is_empty()) && !cfg!(windows) {
        bail!("Windows Registry PATH can only be edited on a Windows host");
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

    // Apply dotfile edits.
    for (path_str, FileEditBatch { shown, refresh_import, ops }) in file_ops {
        let path = Path::new(&path_str);
        if !is_writable_file(path) {
            bail!("{shown} isn't writable");
        }
        let original = std::fs::read_to_string(path).with_context(|| format!("read {shown}"))?;
        let powershell = is_ps1_path(&path_str);
        let (updated, count) = apply_file_text_edits(&original, &ops, powershell).with_context(|| format!("edit {shown}"))?;
        if count > 0 && updated != original {
            let bak = write_backup(dirs, &shown, original.as_bytes())?;
            write_file_atomic(path, &updated)?;
            result.applied += count;
            result.targets.push(shown);
            result.backups.push(tilde(&bak));
            if refresh_import {
                result.refreshed_import = true;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Entry point for the hidden `apply-system-path --plan … --result …` CLI
/// subcommand on Windows (invoked via `ShellExecuteExW("runas")`).
pub fn run_elevated_plan(plan_path: &Path, result_path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        let outcome = win::execute_elevated_plan(plan_path);
        let res = match &outcome {
            Ok(applied) => ElevatedResult { ok: true, applied: *applied, error: None },
            Err(e) => ElevatedResult { ok: false, applied: 0, error: Some(format!("{e:#}")) },
        };
        if let Ok(json) = serde_json::to_vec(&res) {
            let _ = std::fs::write(result_path, json);
        }
        outcome.map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = (plan_path, result_path);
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
        ElevatedPlan, ElevatedResult, WindowsRegistryOp, WindowsSnapshot, apply_windows_list_ops, join_windows_path,
        merge_refreshed_windows_path, split_windows_path, unique_seq, write_backup,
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

    fn write_registry_path(scope: Scope, entries: &[String], original_type: REG_VALUE_TYPE) -> Result<WriteOutcome> {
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
        // Preserve REG_EXPAND_SZ whenever original was REG_EXPAND_SZ or any entry uses `%VAR%`.
        let reg_type = if original_type == REG_EXPAND_SZ || joined.contains('%') { REG_EXPAND_SZ } else { REG_SZ };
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
                .map(|v| v.entries.into_iter().map(|raw| (raw.clone(), expand_env(&raw))).collect())
                .unwrap_or_default()
        };
        WindowsSnapshot { elevated: is_elevated(), system: read_pairs(Scope::System), user: read_pairs(Scope::User) }
    }

    pub(super) struct RegistryApplyOutcome {
        pub applied: usize,
        pub targets: Vec<String>,
        pub backups: Vec<String>,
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

        struct Cleanup<'a>(&'a Path, &'a Path);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0);
                let _ = std::fs::remove_file(self.1);
            }
        }
        let _cleanup = Cleanup(&plan_path, &result_path);

        let plan_json = serde_json::to_vec(&ElevatedPlan { ops: ops.to_vec() })?;
        std::fs::write(&plan_path, plan_json).with_context(|| format!("write {}", plan_path.display()))?;

        let verb = wide_nul("runas");
        let file = wide_os_nul(helper_exe.as_os_str());
        let params_str = format!(
            "apply-system-path --plan {} --result {}",
            quote_win_arg(&plan_path.to_string_lossy()),
            quote_win_arg(&result_path.to_string_lossy())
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

        // SAFETY: `proc_handle.0` is a valid process handle from `ShellExecuteExW`.
        let wait = unsafe { WaitForSingleObject(proc_handle.0, ELEVATED_WAIT_MS) };
        if wait != WAIT_OBJECT_0 {
            bail!("timed out waiting for the administrator helper to finish updating Windows system PATH");
        }
        let mut exit_code: u32 = 1;
        // SAFETY: `proc_handle.0` has exited; reading its exit code.
        unsafe {
            GetExitCodeProcess(proc_handle.0, &mut exit_code);
        }

        if let Ok(bytes) = std::fs::read(&result_path)
            && let Ok(res) = serde_json::from_slice::<ElevatedResult>(&bytes)
        {
            if res.ok {
                return Ok(ElevationOutcome::Applied(res.applied));
            }
            bail!("{}", res.error.unwrap_or_else(|| format!("elevated helper exited with status {exit_code}")));
        }
        if exit_code == 0 {
            Ok(ElevationOutcome::Applied(ops.len()))
        } else {
            bail!("failed to update Windows system PATH (exit status {exit_code})")
        }
    }

    pub(super) fn execute_elevated_plan(plan_path: &Path) -> Result<usize> {
        let bytes = std::fs::read(plan_path).with_context(|| format!("read {}", plan_path.display()))?;
        let plan: ElevatedPlan = serde_json::from_slice(&bytes).context("parse elevated PATH plan")?;
        let current = read_registry_path(Scope::System)?;
        let (updated, applied) = apply_windows_list_ops(&current.entries, &plan.ops)?;
        if applied > 0 && updated != current.entries {
            match write_registry_path(Scope::System, &updated, current.value_type)? {
                WriteOutcome::Written => broadcast_env_change(),
                WriteOutcome::AccessDenied => bail!("administrator permission is required to edit Windows system PATH"),
            }
        }
        Ok(applied)
    }

    pub(super) fn apply_registry_edits(
        dirs: &Dirs,
        sys_ops: &[WindowsRegistryOp],
        user_ops: &[WindowsRegistryOp],
        daemon_exe: Option<&Path>,
        current_inherited_path: &str,
    ) -> Result<RegistryApplyOutcome> {
        let sys_before = read_registry_path(Scope::System)?;
        let user_before = read_registry_path(Scope::User)?;

        // Pre-validate both lists before touching anything so we fail cleanly.
        let (sys_after, sys_count) =
            if sys_ops.is_empty() { (sys_before.entries.clone(), 0) } else { apply_windows_list_ops(&sys_before.entries, sys_ops)? };
        let (user_after, user_count) =
            if user_ops.is_empty() { (user_before.entries.clone(), 0) } else { apply_windows_list_ops(&user_before.entries, user_ops)? };

        let sys_changed = sys_count > 0 && sys_after != sys_before.entries;
        let user_changed = user_count > 0 && user_after != user_before.entries;
        if !sys_changed && !user_changed {
            return Ok(RegistryApplyOutcome {
                applied: 0,
                targets: Vec::new(),
                backups: Vec::new(),
                cancelled: false,
                refreshed_path: None,
            });
        }

        let mut outcome =
            RegistryApplyOutcome { applied: 0, targets: Vec::new(), backups: Vec::new(), cancelled: false, refreshed_path: None };

        // Backup before writing anything; if UAC is cancelled we remove it so
        // cancelling leaves no trace.
        let backup_payload = serde_json::to_vec_pretty(&serde_json::json!({
            "system_path": sys_before.raw_string,
            "user_path": user_before.raw_string,
        }))?;
        let bak_path = write_backup(dirs, "windows-path.json", &backup_payload)?;
        outcome.backups.push(tilde(&bak_path));

        // 1. System PATH first: if UAC is cancelled, nothing was written yet.
        let mut final_sys_entries = sys_after;
        if sys_changed {
            match write_registry_path(Scope::System, &final_sys_entries, sys_before.value_type)? {
                WriteOutcome::Written => {
                    outcome.applied += sys_count;
                    outcome.targets.push("Windows system PATH".into());
                }
                WriteOutcome::AccessDenied => {
                    let helper = daemon_exe
                        .map(Path::to_path_buf)
                        .or_else(|| std::env::current_exe().ok())
                        .context("couldn't locate goatty binary for elevation")?;
                    match apply_system_path_elevated(dirs, sys_ops, &helper)? {
                        ElevationOutcome::Cancelled => {
                            let _ = std::fs::remove_file(&bak_path);
                            outcome.backups.clear();
                            outcome.cancelled = true;
                            return Ok(outcome);
                        }
                        ElevationOutcome::Applied(n) => {
                            outcome.applied += n;
                            outcome.targets.push("Windows system PATH".into());
                            if let Ok(live) = read_registry_path(Scope::System) {
                                final_sys_entries = live.entries;
                            }
                        }
                    }
                }
            }
        }

        // 2. User PATH (no elevation needed).
        if user_changed {
            match write_registry_path(Scope::User, &user_after, user_before.value_type)? {
                WriteOutcome::Written => {
                    outcome.applied += user_count;
                    outcome.targets.push("Windows user PATH".into());
                }
                WriteOutcome::AccessDenied => {
                    bail!("access denied writing Windows user PATH");
                }
            }
        }

        // Notify Explorer and new desktop processes of the environment change.
        broadcast_env_change();

        // Compute the refreshed inherited PATH for new goatty sessions without
        // restarting goattyd.
        let old_expanded: Vec<String> = sys_before.entries.iter().chain(&user_before.entries).map(|e| expand_env(e)).collect();
        let new_expanded: Vec<String> = final_sys_entries.iter().chain(&user_after).map(|e| expand_env(e)).collect();
        outcome.refreshed_path = Some(merge_refreshed_windows_path(current_inherited_path, &old_expanded, &new_expanded));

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
        assert_eq!(m1, FileMatch { line: 2, raw: "$HOME/.cargo/bin".into() });
        let m2 = find_in_text(text, "/opt/old/bin", Some(home), false).unwrap();
        assert_eq!(m2, FileMatch { line: 2, raw: "/opt/old/bin".into() });
        let m3 = find_in_text(text, "/dead/only", Some(home), false).unwrap();
        assert_eq!(m3, FileMatch { line: 3, raw: "/dead/only".into() });
        // Dynamic brew shellenv line is NOT matched.
        assert_eq!(find_in_text(text, "/opt/homebrew/bin", Some(home), false), None);

        let (updated, count) = apply_file_text_edits(
            text,
            &[(2, "/opt/old/bin".into(), PathOp::Replace { new_raw: "/opt/new/bin".into() }), (3, "/dead/only".into(), PathOp::Remove)],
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
    fn zsh_path_array_find_replace_and_remove() {
        let home = Path::new("/home/u");
        let text = "path=($HOME/bin /opt/dead $path)\npath+=(/opt/only-dead)\n";

        assert_eq!(find_in_text(text, "/opt/dead", Some(home), false), Some(FileMatch { line: 1, raw: "/opt/dead".into() }));
        assert_eq!(find_in_text(text, "/opt/only-dead", Some(home), false), Some(FileMatch { line: 2, raw: "/opt/only-dead".into() }));

        let (updated, count) = apply_file_text_edits(
            text,
            &[
                (1, "$HOME/bin".into(), PathOp::Replace { new_raw: "$HOME/my bin".into() }),
                (1, "/opt/dead".into(), PathOp::Remove),
                (2, "/opt/only-dead".into(), PathOp::Remove),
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

        assert_eq!(find_in_text(text, r"C:\Users\u\bin", Some(home), true), Some(FileMatch { line: 1, raw: r"$HOME\bin".into() }));
        assert_eq!(find_in_text(text, r"C:\Dead\Only", Some(home), true), Some(FileMatch { line: 2, raw: r"C:\Dead\Only".into() }));

        let (updated, count) = apply_file_text_edits(
            text,
            &[(1, r"C:\Old\bin".into(), PathOp::Replace { new_raw: r"C:\New\bin".into() }), (2, r"C:\Dead\Only".into(), PathOp::Remove)],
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
                refresh_import: false,
            },
            op: PathOp::Remove,
        }];
        let applied = apply_edits(&dirs, &edits, None, "").unwrap();
        assert_eq!(applied.result.applied, 1);
        assert_eq!(applied.result.targets, vec!["~/.zshenv"]);
        assert_eq!(applied.result.backups.len(), 1);
        assert_eq!(std::fs::read_to_string(&zshenv).unwrap(), "export FOO=1\n");
    }
}
