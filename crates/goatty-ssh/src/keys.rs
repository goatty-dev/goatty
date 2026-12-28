//! Keys: making, importing and describing them, and SSH signatures.

use std::fmt;
use std::sync::Arc;

use russh::keys::ssh_key::{EcdsaCurve, LineEnding, Signature, private::KeypairData, public::KeyData};
use russh::keys::{Algorithm, HashAlg, PrivateKey, PublicKey, decode_secret_key};
use zeroize::Zeroizing;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Ed25519,
    EcdsaP256,
}

/// What an app shows about a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInfo {
    /// `ssh-ed25519`, `ecdsa-sha2-nistp256`, `ssh-rsa`, …
    pub algorithm: String,
    /// `SHA256:…`
    pub fingerprint: String,
    /// The line for `authorized_keys`.
    pub public: String,
    pub comment: String,
    /// The size of an RSA key in bits.
    pub rsa_bits: Option<u32>,
}

/// Fill `bytes` from the system's secure random numbers.
pub fn random(bytes: &mut [u8]) {
    use russh::keys::ssh_key::rand_core::Rng;
    russh::keys::key::safe_rng().fill_bytes(bytes);
}

/// A private key held in memory. Its text form is only for the platform's
/// encrypted vault.
#[derive(Clone)]
pub struct SoftwareKey(pub(crate) Arc<PrivateKey>);

impl fmt::Debug for SoftwareKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SoftwareKey({})", self.0.fingerprint(HashAlg::Sha256))
    }
}

impl SoftwareKey {
    pub fn generate(kind: KeyKind, comment: &str) -> Result<Self> {
        let algorithm = match kind {
            KeyKind::Ed25519 => Algorithm::Ed25519,
            KeyKind::EcdsaP256 => Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 },
        };
        let mut key = PrivateKey::random(&mut russh::keys::key::safe_rng(), algorithm).map_err(|e| Error::Key(e.to_string()))?;
        key.set_comment(comment);
        Ok(Self(Arc::new(key)))
    }

    /// Read a key file: OpenSSH, PEM (PKCS#1, PKCS#8, SEC1) or PuTTY.
    /// `Ok(None)`: it needs a passphrase, or another one.
    pub fn parse(text: &str, passphrase: Option<&str>) -> Result<Option<Self>> {
        // Pasted text may have Windows line ends, a byte order mark and
        // blank space around it.
        let text = Zeroizing::new(text.trim_start_matches('\u{feff}').replace("\r\n", "\n").trim().to_string() + "\n");
        if !text.contains("PRIVATE KEY") && !text.starts_with("PuTTY-User-Key-File") {
            return Err(Error::Key(if looks_public(&text) {
                "This is a public key. Choose the private key (the file without .pub).".into()
            } else {
                "This doesn't look like an SSH key.".into()
            }));
        }
        let encrypted = is_encrypted(&text);
        if encrypted && passphrase.is_none_or(str::is_empty) {
            return Ok(None);
        }
        match decode_secret_key(&text, passphrase.filter(|_| encrypted)) {
            Ok(key) if key.is_encrypted() => match key.decrypt(passphrase.unwrap_or_default()) {
                Ok(key) => Self::usable(key).map(Some),
                Err(_) => Ok(None),
            },
            Ok(key) => Self::usable(key).map(Some),
            Err(_) if encrypted => Ok(None),
            Err(e) => Err(Error::Key(format!("Couldn't read this key: {e}"))),
        }
    }

    fn usable(key: PrivateKey) -> Result<Self> {
        match key.key_data() {
            KeypairData::Ed25519(_) | KeypairData::Ecdsa(_) | KeypairData::Rsa(_) => Ok(Self(Arc::new(key))),
            _ => Err(Error::Key(format!("{} keys aren't supported", key.algorithm()))),
        }
    }

    /// The unencrypted OpenSSH form, for the vault.
    pub fn to_openssh(&self) -> Result<Zeroizing<String>> {
        let text = self.0.to_openssh(LineEnding::LF).map_err(|e| Error::Key(e.to_string()))?;
        Ok(Zeroizing::new(text.to_string()))
    }

    pub fn info(&self) -> KeyInfo {
        info(self.0.public_key())
    }
}

/// An OpenSSH certificate for a user's key: a company's or a team's CA signed
/// it, and hosts that trust the CA let its holder in.
#[derive(Clone, PartialEq, Eq)]
pub struct Certificate(pub(crate) Arc<russh::keys::Certificate>);

/// What an app shows about a certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificateInfo {
    /// The name the CA gave it.
    pub key_id: String,
    pub serial: u64,
    /// The users it can log in as; empty: any.
    pub users: Vec<String>,
    /// In Unix seconds. `None`: since ever, and for ever.
    pub from: Option<u64>,
    pub until: Option<u64>,
    /// The fingerprint of the key it belongs to.
    pub key: String,
    /// The fingerprint of the CA's key.
    pub signed_by: String,
}

impl fmt::Debug for Certificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.info().fmt(f)
    }
}

impl Certificate {
    /// Read a certificate file (`id_ed25519-cert.pub`).
    pub fn parse(text: &str) -> Result<Self> {
        let line = text.trim_start_matches('\u{feff}').lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
        if !line.split(' ').next().is_some_and(|t| t.contains("-cert-v01@")) {
            return Err(Error::Key("This isn't an SSH certificate. Its file usually ends in -cert.pub.".into()));
        }
        let c = russh::keys::Certificate::from_openssh(line).map_err(|e| Error::Key(format!("Couldn't read this certificate: {e}")))?;
        if c.cert_type() != russh::keys::ssh_key::certificate::CertType::User {
            return Err(Error::Key("This certificate is for a host, not for a user.".into()));
        }
        c.verify_signature().map_err(|_| Error::Key("This certificate is damaged: its signature is wrong.".into()))?;
        Ok(Self(Arc::new(c)))
    }

    pub fn to_openssh(&self) -> Result<String> {
        self.0.to_openssh().map_err(|e| Error::Key(e.to_string()))
    }

    pub fn info(&self) -> CertificateInfo {
        let of = |k: &KeyData| fingerprint(&PublicKey::new(k.clone(), ""));
        CertificateInfo {
            key_id: self.0.key_id().to_string(),
            serial: self.0.serial(),
            users: self.0.valid_principals().to_vec(),
            from: Some(self.0.valid_after()).filter(|t| *t > 0),
            until: Some(self.0.valid_before()).filter(|t| *t < i64::MAX as u64),
            key: of(self.0.public_key()),
            signed_by: of(self.0.signature_key()),
        }
    }

    /// Whether it is for the key with this `authorized_keys` line.
    pub fn is_for(&self, public: &str) -> bool {
        PublicKey::from_openssh(public.trim()).is_ok_and(|k| k.key_data() == self.0.public_key())
    }

    /// Why a login as `user` can't work with it now.
    pub(crate) fn unusable(&self, user: &str) -> Option<&'static str> {
        let i = self.info();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        if i.until.is_some_and(|t| t <= now) {
            Some("has expired")
        } else if i.from.is_some_and(|t| t > now + 60) {
            Some("isn't valid yet")
        } else {
            // A host can map other names to a user, so this is only a hint.
            if !i.users.is_empty() && !i.users.iter().any(|u| u == user) {
                log::info!("the certificate {} is for {}, not for {user}", i.key_id, i.users.join(", "));
            }
            None
        }
    }
}

/// Describe a public key line (`ssh-ed25519 AAAA… comment`).
pub fn parse_public_key(line: &str) -> Result<KeyInfo> {
    PublicKey::from_openssh(line.trim()).map(|k| info(&k)).map_err(|e| Error::Key(format!("Couldn't read this public key: {e}")))
}

fn info(key: &PublicKey) -> KeyInfo {
    KeyInfo {
        algorithm: key.algorithm().as_str().to_string(),
        fingerprint: fingerprint(key),
        public: key.to_openssh().unwrap_or_default(),
        comment: String::from_utf8_lossy(key.comment().as_bytes()).into_owned(),
        rsa_bits: match key.key_data() {
            KeyData::Rsa(k) => Some(k.key_size()),
            _ => None,
        },
    }
}

pub(crate) fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

fn looks_public(text: &str) -> bool {
    ["ssh-", "ecdsa-", "sk-"].iter().any(|p| text.starts_with(p))
        || text.contains("BEGIN SSH2 PUBLIC KEY")
        || text.contains("BEGIN PUBLIC KEY")
}

/// Whether a key file says it is encrypted.
fn is_encrypted(text: &str) -> bool {
    if text.starts_with("PuTTY-User-Key-File") {
        return text.lines().any(|l| l.strip_prefix("Encryption:").is_some_and(|v| v.trim() != "none"));
    }
    if text.contains("BEGIN ENCRYPTED PRIVATE KEY") || text.contains("Proc-Type: 4,ENCRYPTED") {
        return true;
    }
    text.contains("BEGIN OPENSSH PRIVATE KEY") && PrivateKey::from_openssh(text).is_ok_and(|k| k.is_encrypted())
}

/// The `authorized_keys` line of a P-256 public key from its X.509 `SubjectPublicKeyInfo`
/// (what Android's key store gives), or from the bare 65 byte point.
pub fn p256_line(spki: &[u8], comment: &str) -> Result<String> {
    let point = spki.len().checked_sub(65).map(|at| &spki[at..]).filter(|p| p[0] == 4);
    let point = point.ok_or_else(|| Error::Key("not a P-256 public key".into()))?;
    let point =
        russh::keys::ssh_key::sec1::point::EncodedPoint::from_bytes(point).map_err(|_| Error::Key("not a P-256 public key".into()))?;
    let key = PublicKey::new(KeyData::Ecdsa(russh::keys::ssh_key::public::EcdsaPublicKey::NistP256(point)), comment);
    key.to_openssh().map_err(|e| Error::Key(e.to_string()))
}

/// `data` followed by the SSH form of a signature over it: what russh expects
/// from a signer. `der` is an ASN.1 `ECDSA-Sig-Value`, as key stores make it.
pub(crate) fn append_p256_signature(data: &mut Vec<u8>, der: &[u8]) -> Result<()> {
    let (r, s) = parse_ecdsa_der(der).ok_or_else(|| Error::Key("the key store returned a signature in an unknown format".into()))?;
    let mut inner = Vec::with_capacity(74);
    for n in [r, s] {
        push_mpint(&mut inner, n);
    }
    // Checked by ssh-key: both numbers are in range.
    Signature::new(Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 }, inner.clone()).map_err(|e| Error::Key(e.to_string()))?;
    let name = b"ecdsa-sha2-nistp256";
    push_u32(data, 4 + name.len() + 4 + inner.len());
    push_u32(data, name.len());
    data.extend_from_slice(name);
    push_u32(data, inner.len());
    data.extend_from_slice(&inner);
    Ok(())
}

fn push_u32(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&(n as u32).to_be_bytes());
}

/// An SSH `mpint`: no leading zeros, except one that keeps it positive.
fn push_mpint(out: &mut Vec<u8>, n: &[u8]) {
    let start = n.iter().position(|b| *b != 0).unwrap_or(n.len());
    let n = &n[start..];
    let pad = n.first().is_some_and(|b| b & 0x80 != 0);
    push_u32(out, n.len() + usize::from(pad));
    if pad {
        out.push(0);
    }
    out.extend_from_slice(n);
}

/// The two integers of `SEQUENCE { INTEGER r, INTEGER s }` (short lengths
/// only: a P-256 signature is at most 72 bytes).
fn parse_ecdsa_der(der: &[u8]) -> Option<(&[u8], &[u8])> {
    fn tlv(tag: u8, b: &[u8]) -> Option<(&[u8], &[u8])> {
        let (&t, rest) = b.split_first()?;
        let (&len, rest) = rest.split_first()?;
        (t == tag && len < 0x80 && rest.len() >= len as usize).then(|| rest.split_at(len as usize))
    }
    let (seq, rest) = tlv(0x30, der)?;
    let (r, more) = tlv(0x02, seq)?;
    let (s, end) = tlv(0x02, more)?;
    let trim = |n: &[u8]| n.iter().skip_while(|b| **b == 0).count() <= 32;
    (rest.is_empty() && end.is_empty() && !r.is_empty() && !s.is_empty() && trim(r) && trim(s)).then_some((r, s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_survive_the_vault() {
        for kind in [KeyKind::Ed25519, KeyKind::EcdsaP256] {
            let key = SoftwareKey::generate(kind, "phone").unwrap();
            let text = key.to_openssh().unwrap();
            let back = SoftwareKey::parse(&text, None).unwrap().unwrap();
            assert_eq!(key.info(), back.info());
            assert_eq!(back.info().comment, "phone");
            assert!(back.info().fingerprint.starts_with("SHA256:"));
            assert!(!format!("{key:?}").contains("PRIVATE"));
        }
    }

    #[test]
    fn encrypted_keys_ask_for_their_passphrase() {
        let key = SoftwareKey::generate(KeyKind::Ed25519, "x").unwrap();
        let locked = key.0.encrypt(&mut russh::keys::key::safe_rng(), "secret").unwrap().to_openssh(LineEnding::CRLF).unwrap();
        assert!(SoftwareKey::parse(&locked, None).unwrap().is_none());
        assert!(SoftwareKey::parse(&locked, Some("wrong")).unwrap().is_none());
        let open = SoftwareKey::parse(&format!("\u{feff}  {}", locked.as_str()), Some("secret")).unwrap().unwrap();
        assert_eq!(open.info().fingerprint, key.info().fingerprint);
    }

    /// Made for this test only: version 3 without, version 2 with a passphrase.
    #[test]
    fn putty_keys() {
        const FINGERPRINT: &str = "SHA256:9YLa/5o/APCT0Msg6T7hoi4f7vlvEt93zD5Ci1jcJ2g";
        let plain = "PuTTY-User-Key-File-3: ssh-ed25519\n\
            Encryption: none\n\
            Comment: goatty test key\n\
            Public-Lines: 2\n\
            AAAAC3NzaC1lZDI1NTE5AAAAILiNz0UGMDgVMyLOf0N7us86Oo5MHgQB4+PEj1Q7\n\
            5CBI\n\
            Private-Lines: 1\n\
            AAAAIOB/Ljz9yrfJ905qOew+jDQtncxGty9JlDjsmxVzqe6n\n\
            Private-MAC: fab7e53e7e7ea7706dce8c768cb6c1726ef31d731499ed6910fc31e95a8e9f78\n\
            ";
        let locked = "PuTTY-User-Key-File-2: ssh-ed25519\n\
            Encryption: aes256-cbc\n\
            Comment: goatty test key\n\
            Public-Lines: 2\n\
            AAAAC3NzaC1lZDI1NTE5AAAAILiNz0UGMDgVMyLOf0N7us86Oo5MHgQB4+PEj1Q7\n\
            5CBI\n\
            Private-Lines: 1\n\
            qaDqcunB3nRZ/i99kcLDwYjUk2XU2S0d2E+bT1t5ccSmZLrnYKcBDoBQ1G4IwR2R\n\
            Private-MAC: d57446b2d34897f40528b19d4931c610f4ebfe39\n\
            ";
        let key = SoftwareKey::parse(&plain.replace('\n', "\r\n"), None).unwrap().unwrap();
        assert_eq!(key.info().fingerprint, FINGERPRINT);
        assert!(SoftwareKey::parse(locked, None).unwrap().is_none());
        assert!(SoftwareKey::parse(locked, Some("wrong")).unwrap().is_none());
        assert_eq!(SoftwareKey::parse(locked, Some("secret")).unwrap().unwrap().info().fingerprint, FINGERPRINT);
    }

    #[test]
    fn helpful_errors_for_wrong_files() {
        let public = SoftwareKey::generate(KeyKind::Ed25519, "x").unwrap().info().public;
        assert!(SoftwareKey::parse(&public, None).unwrap_err().to_string().contains("public key"));
        assert!(SoftwareKey::parse("hello", None).unwrap_err().to_string().contains("doesn't look like"));
        assert!(parse_public_key(&public).unwrap().algorithm == "ssh-ed25519");
    }

    #[test]
    fn der_signatures() {
        // r with a sign byte, s short.
        let der = [0x30, 0x08, 0x02, 0x02, 0x00, 0x80, 0x02, 0x02, 0x12, 0x34];
        assert_eq!(parse_ecdsa_der(&der), Some((&[0u8, 0x80][..], &[0x12u8, 0x34][..])));
        for bad in [&der[..9], &[][..], &[0x30, 0x00], &[0x31, 0x08, 0x02, 0x02, 0, 0x80, 0x02, 0x02, 0x12, 0x34]] {
            assert!(parse_ecdsa_der(bad).is_none(), "{bad:?}");
        }
        let mut out = Vec::new();
        push_mpint(&mut out, &[0, 0, 0x80]);
        push_mpint(&mut out, &[0x12]);
        assert_eq!(out, [0, 0, 0, 2, 0, 0x80, 0, 0, 0, 1, 0x12]);
    }
}
