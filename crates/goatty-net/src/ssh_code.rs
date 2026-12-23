//! `goatty-ssh:…`: how to reach a host over SSH, as text a phone scans or
//! pastes (`goattyd ssh-code`), for hosts without Tailscale.
//!
//! It holds addresses, port, user and the fingerprints of the host's SSH keys,
//! so the phone can check the host on the first connection instead of asking.
//! It holds nothing secret: logging in still takes the user's key or password.
//! Whoever made the code decides where the client connects, so clients show the
//! host before they log in, as with an address someone typed.
//!
//! Version 1, base64url: version (1 byte), port (2, big endian), user, name
//! (each a length byte and UTF-8), number of addresses and the addresses (same
//! strings), number of keys and their SHA-256 (32 bytes each). Bytes after that
//! are ignored, so later fields don't need a new version.

use std::net::IpAddr;

use anyhow::{Context, Result, bail};

use crate::text_code;

/// Prefix of SSH codes.
pub const SSH_CODE_PREFIX: &str = "goatty-ssh:";
const VERSION: u8 = 1;

/// At most this many addresses in a code.
pub const MAX_ADDRS: usize = 8;
/// At most this many host keys in a code.
pub const MAX_KEYS: usize = 8;
/// Longest host name (DNS' limit).
const MAX_ADDR: usize = 253;
const MAX_USER: usize = 64;
/// Longest name to show, in bytes.
pub const MAX_NAME: usize = 64;
/// No code is longer than this (base64url characters), whatever it holds.
const MAX_ENCODED: usize = 4096;
/// How OpenSSH writes a SHA-256 fingerprint: this and unpadded base64.
const FINGERPRINT_PREFIX: &str = "SHA256:";

/// How to reach a host over SSH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshCode {
    /// Host names and IP addresses, best first; at least one. The host
    /// answers on all of them on [`Self::port`], but the phone may reach only
    /// some (at home, elsewhere, on the tailnet).
    pub addrs: Vec<String>,
    pub port: u16,
    pub user: String,
    /// The host's name, to show; may be empty.
    pub name: String,
    /// `SHA256:…` of each of the host's SSH keys, as OpenSSH prints them; at
    /// least one. The key the host shows must be one of them.
    pub fingerprints: Vec<String>,
}

impl SshCode {
    /// Whether `s` starts with [`SSH_CODE_PREFIX`].
    pub fn looks_like(s: &str) -> bool {
        s.trim().starts_with(SSH_CODE_PREFIX)
    }

    /// The `goatty-ssh:…` code inside pasted text (more than the code, or
    /// wrapped across lines). `None` when there's no code.
    pub fn find(s: &str) -> Option<String> {
        text_code::find(s, SSH_CODE_PREFIX)
    }

    /// Encode as a single-line `goatty-ssh:<base64url>` string. Fails on
    /// anything [`Self::decode`] would refuse.
    pub fn encode(&self) -> Result<String> {
        self.check()?;
        let mut buf = vec![VERSION];
        buf.extend_from_slice(&self.port.to_be_bytes());
        // `check` keeps every length far below 256.
        let string = |buf: &mut Vec<u8>, s: &str| {
            buf.push(s.len() as u8);
            buf.extend_from_slice(s.as_bytes());
        };
        string(&mut buf, &self.user);
        string(&mut buf, &self.name);
        buf.push(self.addrs.len() as u8);
        for a in &self.addrs {
            string(&mut buf, a);
        }
        buf.push(self.fingerprints.len() as u8);
        for f in &self.fingerprints {
            buf.extend_from_slice(&parse_fingerprint(f)?);
        }
        Ok(format!("{SSH_CODE_PREFIX}{}", text_code::b64url_encode(&buf)))
    }

    /// Decode a `goatty-ssh:<base64url>` string (whitespace inside is
    /// ignored). Control characters are dropped from names; what's left must
    /// be usable as it is: nothing in it can be taken for an option or a
    /// second argument.
    pub fn decode(input: &str) -> Result<Self> {
        let rest = input.trim().strip_prefix(SSH_CODE_PREFIX).context("not a goatty SSH code (expected `goatty-ssh:…`)")?;
        if rest.len() > MAX_ENCODED * 2 {
            bail!("SSH code is too long");
        }
        let compact: String = rest.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        if compact.len() > MAX_ENCODED {
            bail!("SSH code is too long");
        }
        let buf = text_code::b64url_decode(&compact).context("corrupted SSH code")?;
        let mut r = Reader(&buf);
        let version = r.byte()?;
        if version != VERSION {
            bail!("unsupported SSH code version {version} (update goatty)");
        }
        let port = u16::from_be_bytes([r.byte()?, r.byte()?]);
        let user = r.string()?;
        let name = r.string()?;
        let addrs = (0..r.count(MAX_ADDRS, "addresses")?).map(|_| r.string()).collect::<Result<_>>()?;
        let fingerprints = (0..r.count(MAX_KEYS, "host keys")?).map(|_| r.take(32).map(fingerprint_text)).collect::<Result<_>>()?;
        let code = Self { addrs, port, user, name, fingerprints };
        code.check()?;
        Ok(code)
    }

    /// What both directions insist on.
    fn check(&self) -> Result<()> {
        if self.port == 0 {
            bail!("SSH code has port 0");
        }
        if self.user.is_empty() || self.user.len() > MAX_USER || self.user.starts_with('-') || self.user.chars().any(char::is_control) {
            bail!("SSH code has an invalid user name");
        }
        if self.name.len() > MAX_NAME || self.name.chars().any(char::is_control) {
            bail!("SSH code has an invalid host name");
        }
        if self.addrs.is_empty() || self.addrs.len() > MAX_ADDRS {
            bail!("SSH code needs 1 to {MAX_ADDRS} addresses");
        }
        if let Some(bad) = self.addrs.iter().find(|a| !is_address(a)) {
            bail!("SSH code has an invalid address {bad:?}");
        }
        if self.fingerprints.is_empty() || self.fingerprints.len() > MAX_KEYS {
            bail!("SSH code needs 1 to {MAX_KEYS} host keys");
        }
        self.fingerprints.iter().try_for_each(|f| parse_fingerprint(f).map(drop))
    }
}

/// Whether `s` is an IP address or a host name (letters, digits, `-`, `_` and
/// dots, not starting with `-`; international names in their `xn--` form).
pub fn is_address(s: &str) -> bool {
    if s.parse::<IpAddr>().is_ok() {
        return true;
    }
    s.len() <= MAX_ADDR
        && s.split('.').all(|label| {
            !label.is_empty() && !label.starts_with('-') && label.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

/// The fingerprint of an SSH public key (its wire form, what the base64 in a
/// `.pub` file holds), as `ssh-keygen -l` prints it: `SHA256:…`.
pub fn fingerprint(public_key: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    fingerprint_text(&Sha256::digest(public_key))
}

/// OpenSSH uses the standard base64 alphabet, the code the URL-safe one.
fn fingerprint_text(sha256: &[u8]) -> String {
    format!("{FINGERPRINT_PREFIX}{}", text_code::b64url_encode(sha256).replace('-', "+").replace('_', "/"))
}

fn parse_fingerprint(s: &str) -> Result<[u8; 32]> {
    s.strip_prefix(FINGERPRINT_PREFIX)
        .filter(|b| !b.contains(['-', '_', '=']))
        .and_then(|b| text_code::b64url_decode(&b.replace('+', "-").replace('/', "_")).ok())
        .and_then(|b| b.try_into().ok())
        .with_context(|| format!("not an SSH key fingerprint: {s:?} (expected SHA256:…)"))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n).context("SSH code is incomplete")?;
        self.0 = rest;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn count(&mut self, max: usize, what: &str) -> Result<usize> {
        let n = usize::from(self.byte()?);
        if n > max {
            bail!("SSH code has too many {what}");
        }
        Ok(n)
    }

    fn string(&mut self) -> Result<String> {
        let n = usize::from(self.byte()?);
        let s = std::str::from_utf8(self.take(n)?).context("SSH code contains invalid UTF-8")?;
        Ok(s.chars().filter(|c| !c.is_control()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SshCode {
        SshCode {
            addrs: vec!["192.168.1.20".into(), "home.example.org".into(), "100.64.0.9".into(), "fd7a:115c:a1e0::9".into()],
            port: 2222,
            user: "alex".into(),
            name: "desk".into(),
            fingerprints: vec![fingerprint(b"one"), fingerprint(b"two"), fingerprint(b"three")],
        }
    }

    /// A code with these bytes.
    fn raw(bytes: &[u8]) -> String {
        format!("{SSH_CODE_PREFIX}{}", text_code::b64url_encode(bytes))
    }

    fn bytes(code: &str) -> Vec<u8> {
        text_code::b64url_decode(code.strip_prefix(SSH_CODE_PREFIX).unwrap()).unwrap()
    }

    #[test]
    fn fingerprints_look_like_opensshs() {
        // `printf '' | sha256sum`, in base64.
        assert_eq!(fingerprint(b""), "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU");
        let f = fingerprint(b"key");
        assert_eq!(fingerprint_text(&parse_fingerprint(&f).unwrap()), f);
        for bad in ["", "MD5:aa", "SHA256:", "SHA256:abc", "SHA256:47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU"] {
            assert!(parse_fingerprint(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn round_trips_and_is_found_in_pasted_text() {
        let code = sample().encode().unwrap();
        assert!(SshCode::looks_like(&code) && !code.contains(char::is_whitespace), "{code}");
        assert_eq!(SshCode::decode(&code).unwrap(), sample());
        let nameless = SshCode { name: String::new(), addrs: vec!["::1".into()], port: 65535, ..sample() };
        assert_eq!(SshCode::decode(&nameless.encode().unwrap()).unwrap(), nameless);
        let wrapped = format!("  {}\n  {}  ", &code[..50], &code[50..]);
        assert_eq!(SshCode::decode(&wrapped).unwrap(), sample());
        for text in [wrapped, format!("my code: '{code}', scan it"), format!("{code}\r\nThen open goatty.")] {
            assert_eq!(SshCode::find(&text).as_deref(), Some(code.as_str()), "{text}");
        }
        assert_eq!(SshCode::find("ssh alex@desk"), None);
        assert_eq!(SshCode::find("goatty-ssh:"), None);
        assert_eq!(crate::pairing::PairToken::find(&code), None);
    }

    #[test]
    fn every_truncation_is_refused() {
        let whole = bytes(&sample().encode().unwrap());
        for n in 0..whole.len() {
            assert!(SshCode::decode(&raw(&whole[..n])).is_err(), "{n} of {} bytes", whole.len());
        }
        // Fields a later goatty appends don't matter to this one.
        let longer = [&whole[..], b"\x05later"].concat();
        assert_eq!(SshCode::decode(&raw(&longer)).unwrap(), sample());
    }

    #[test]
    fn other_versions_and_other_codes_are_refused() {
        let mut other = bytes(&sample().encode().unwrap());
        for version in [0, 2, 255] {
            other[0] = version;
            let e = SshCode::decode(&raw(&other)).unwrap_err().to_string();
            assert!(e.contains(&format!("version {version}")), "{e}");
        }
        for bad in ["", "goatty-ssh:", "goatty-ssh:!!!", "goatty-ssh:A", "goatty-pair:AQAW", "ssh://alex@desk"] {
            assert!(SshCode::decode(bad).is_err(), "{bad:?}");
        }
        assert!(SshCode::decode(&format!("goatty-ssh:{}", "A".repeat(1 << 20))).is_err());
    }

    #[test]
    fn limits_hold_in_both_directions() {
        let refused = |c: SshCode| assert!(c.encode().is_err(), "{c:?}");
        refused(SshCode { port: 0, ..sample() });
        refused(SshCode { addrs: vec![], ..sample() });
        refused(SshCode { addrs: vec!["a".into(); MAX_ADDRS + 1], ..sample() });
        refused(SshCode { fingerprints: vec![], ..sample() });
        refused(SshCode { fingerprints: vec![fingerprint(b"k"); MAX_KEYS + 1], ..sample() });
        for user in ["", "-oProxyCommand=x", "a\nb", &"u".repeat(65)] {
            refused(SshCode { user: user.into(), ..sample() });
        }
        for addr in ["", "-oProxyCommand=x", "a b", "a..b", "a/b", "me@desk", "desk:22", "fe80::1%eth0", "dësk", &"a".repeat(254)] {
            refused(SshCode { addrs: vec![addr.into()], ..sample() });
        }
        // The biggest code there is still decodes.
        let label = format!("{}.", "a".repeat(63)).repeat(4);
        let big = SshCode {
            addrs: vec![label[..MAX_ADDR].into(); MAX_ADDRS],
            user: "u".repeat(MAX_USER),
            name: "n".repeat(MAX_NAME),
            fingerprints: vec![fingerprint(b"k"); MAX_KEYS],
            port: 22,
        };
        assert_eq!(SshCode::decode(&big.encode().unwrap()).unwrap(), big);
        // The same rules for a code made by something else.
        let made = |user: &[u8], addr: &[u8]| {
            let mut b = vec![1, 0, 22, user.len() as u8];
            b.extend_from_slice(user);
            b.extend_from_slice(&[0, 1, addr.len() as u8]);
            b.extend_from_slice(addr);
            b.push(1);
            b.extend_from_slice(&[7; 32]);
            SshCode::decode(&raw(&b))
        };
        let ok = made(b"al\x1b\x07ex", b"de\x00sk").unwrap();
        assert_eq!((ok.user.as_str(), ok.addrs[0].as_str()), ("alex", "desk"), "control characters are dropped");
        assert!(made(b"\x07-oProxyCommand=x", b"desk").is_err());
        assert!(made(b"alex", b"\x07-desk").is_err());
        assert!(made(b"\x07", b"desk").is_err());
        assert!(made(b"\xff", b"desk").is_err());
    }

    /// Garbage and damaged codes never panic, and whatever does decode is
    /// within the limits (it encodes again to the same).
    #[test]
    fn garbage_never_panics() {
        // xorshift: the same bytes on every run.
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let good = bytes(&sample().encode().unwrap());
        let mut decoded = 0;
        for i in 0..20_000 {
            let data: Vec<u8> = if i % 2 == 0 {
                let mut d: Vec<u8> = (0..next() % 200).map(|_| next() as u8).collect();
                if let Some(v) = d.first_mut() {
                    *v = 1;
                }
                d
            } else {
                let mut d = good.clone();
                for _ in 0..=next() % 4 {
                    let at = next() as usize % d.len();
                    d[at] = next() as u8;
                }
                d
            };
            if let Ok(c) = SshCode::decode(&raw(&data)) {
                decoded += 1;
                assert_eq!(SshCode::decode(&c.encode().unwrap()).unwrap(), c);
            }
            let text: String = data.iter().map(|&b| char::from(b)).collect();
            let _ = SshCode::decode(&format!("{SSH_CODE_PREFIX}{text}"));
            let _ = SshCode::find(&format!("{SSH_CODE_PREFIX}{text}"));
        }
        assert!(decoded > 100, "damaged fingerprints still decode ({decoded})");
    }
}
