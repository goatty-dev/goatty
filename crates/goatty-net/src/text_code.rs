//! What goatty's text codes (`goatty-pair:…`, `goatty-ssh:…`) share: base64url
//! and finding a code in pasted text.

use anyhow::{Context, Result, bail};

/// The `<prefix>…` code inside pasted text, which may be more than the code: a
/// whole command line, quotes, or a code wrapped across terminal lines.
/// `None` when there's no code.
pub(crate) fn find(s: &str, prefix: &str) -> Option<String> {
    let at = s.find(prefix)?;
    let rest = &s[at + prefix.len()..];
    let is_code = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '=');
    let mut lines = rest.split('\n');
    let first = lines.next().unwrap_or_default();
    let end = first.find(|c: char| !is_code(c)).unwrap_or(first.len());
    let mut payload = first[..end].to_string();
    // A code wrapped across terminal lines continues on the next lines,
    // each nothing but code; anything else after it ends the code.
    if first[end..].trim().is_empty() {
        for line in lines {
            let line = line.trim();
            if line.is_empty() || !line.chars().all(is_code) {
                break;
            }
            payload.push_str(line);
        }
    }
    (!payload.is_empty()).then(|| format!("{prefix}{payload}"))
}

/// Every code in pasted text, in order and without repeats.
pub(crate) fn find_all(s: &str, prefix: &str) -> Vec<String> {
    let starts: Vec<usize> = s.match_indices(prefix).map(|(i, _)| i).collect();
    let mut out: Vec<String> = Vec::new();
    for (n, &at) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(s.len());
        if let Some(code) = find(&s[at..end], prefix)
            && !out.contains(&code)
        {
            out.push(code);
        }
    }
    out
}

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub(crate) fn b64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64URL[((triple >> 18) & 0x3f) as usize] as char);
        out.push(B64URL[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64URL[((triple >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64URL[(triple & 0x3f) as usize] as char);
        }
    }
    out
}

fn b64url_val(b: u8) -> Option<u32> {
    match b {
        b'A'..=b'Z' => Some(u32::from(b - b'A')),
        b'a'..=b'z' => Some(u32::from(b - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(b - b'0') + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

pub(crate) fn b64url_decode(s: &str) -> Result<Vec<u8>> {
    let s = s.trim_end_matches('=');
    let bytes = s.as_bytes();
    if bytes.len() % 4 == 1 {
        bail!("bad base64url length");
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    for chunk in bytes.chunks(4) {
        let v0 = b64url_val(chunk[0]).context("bad base64url character")?;
        let v1 = b64url_val(chunk[1]).context("bad base64url character")?;
        let v2 = chunk.get(2).map(|&b| b64url_val(b).context("bad base64url character")).transpose()?;
        let v3 = chunk.get(3).map(|&b| b64url_val(b).context("bad base64url character")).transpose()?;
        out.push(((v0 << 2) | (v1 >> 4)) as u8);
        if let Some(v2) = v2 {
            out.push((((v1 & 0x0f) << 4) | (v2 >> 2)) as u8);
            if let Some(v3) = v3 {
                out.push((((v2 & 0x03) << 6) | v3) as u8);
            }
        }
    }
    Ok(out)
}
