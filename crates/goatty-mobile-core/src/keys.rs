//! SSH keys: made on the phone (in its secure hardware if it has any) or
//! imported. Only public halves are in the app's files.

use std::path::PathBuf;

use goatty_ssh::{Certificate, Credential, KeyKind, SoftwareKey};
use serde::{Deserialize, Serialize};

use crate::files;
use crate::platform::{Platform, PlatformError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum KeyHome {
    /// In the phone's secure hardware. It can sign, and can't be copied.
    Hardware,
    /// Encrypted in the app's vault.
    Vault,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SshKey {
    pub id: String,
    pub name: String,
    /// `Ed25519`, `ECDSA P-256`, `RSA 4096`, …
    pub algorithm: String,
    /// The line for `~/.ssh/authorized_keys`.
    pub public_key: String,
    /// `SHA256:…`
    pub fingerprint: String,
    pub home: KeyHome,
    pub created: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[uniffi(default = None)]
    pub certificate: Option<KeyCertificate>,
}

/// A certificate for a key, signed by somebody the host trusts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct KeyCertificate {
    /// The line in its file. Not secret.
    pub text: String,
    /// What the signer named it.
    pub name: String,
    /// Whom it logs in as. Empty: anybody.
    pub users: Vec<String>,
    /// In Unix seconds; `None`: no limit.
    pub from: Option<u64>,
    pub until: Option<u64>,
    /// The fingerprint of the signer's key.
    pub signed_by: String,
}

/// Why a key couldn't be made or imported.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum KeyError {
    /// It's encrypted, and the passphrase is missing.
    #[error("This key is protected with a passphrase.")]
    NeedsPassphrase,
    #[error("The key is already here, as {name}.")]
    Duplicate { name: String },
    #[error("cancelled")]
    Cancelled,
    #[error("{why}")]
    Failed { why: String },
}

impl From<PlatformError> for KeyError {
    fn from(e: PlatformError) -> Self {
        match e {
            PlatformError::Cancelled => KeyError::Cancelled,
            PlatformError::Failed { why: message } => KeyError::Failed { why: message },
        }
    }
}

fn failed(e: impl std::fmt::Display) -> KeyError {
    KeyError::Failed { why: e.to_string() }
}

pub struct Keys {
    path: PathBuf,
    list: Vec<SshKey>,
}

fn secret(id: &str) -> String {
    format!("key:{id}")
}

impl Keys {
    pub fn load(path: PathBuf) -> Self {
        Self { list: files::load(&path), path }
    }

    pub fn all(&self) -> &[SshKey] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&SshKey> {
        self.list.iter().find(|k| k.id == id)
    }

    pub fn add(&mut self, key: SshKey) -> Result<SshKey, KeyError> {
        if let Some(k) = self.list.iter().find(|k| k.fingerprint == key.fingerprint) {
            return Err(KeyError::Duplicate { name: k.name.clone() });
        }
        self.list.push(key.clone());
        if let Err(e) = files::save(&self.path, &self.list) {
            self.list.pop();
            return Err(failed(e));
        }
        Ok(key)
    }

    pub fn rename(&mut self, id: &str, name: &str) {
        if let Some(k) = self.list.iter_mut().find(|k| k.id == id) {
            k.name = name.trim().to_string();
            let _ = files::save(&self.path, &self.list);
        }
    }

    /// Add a certificate for the key, or take it away.
    pub fn certify(&mut self, id: &str, text: Option<&str>) -> Result<SshKey, KeyError> {
        let key = self.list.iter_mut().find(|k| k.id == id).ok_or_else(|| failed("That key is gone."))?;
        key.certificate = match text {
            Some(text) => {
                let c = Certificate::parse(text).map_err(failed)?;
                if !c.is_for(&key.public_key) {
                    return Err(failed("This certificate is for another key."));
                }
                let i = c.info();
                Some(KeyCertificate {
                    text: c.to_openssh().map_err(failed)?,
                    name: i.key_id,
                    users: i.users,
                    from: i.from,
                    until: i.until,
                    signed_by: i.signed_by,
                })
            }
            None => None,
        };
        let key = key.clone();
        files::save(&self.path, &self.list).map_err(failed)?;
        Ok(key)
    }

    /// The key a certificate is for, if it's here.
    pub fn for_certificate(&self, text: &str) -> Result<Option<&SshKey>, KeyError> {
        let c = Certificate::parse(text).map_err(failed)?;
        Ok(self.list.iter().find(|k| c.is_for(&k.public_key)))
    }

    /// Forget the key and delete its private half.
    pub fn remove(&mut self, id: &str, platform: &dyn Platform) {
        if let Some(i) = self.list.iter().position(|k| k.id == id) {
            let key = self.list.remove(i);
            let _ = files::save(&self.path, &self.list);
            discard(&key, platform);
        }
    }
}

/// Delete a key's private half.
pub fn discard(key: &SshKey, platform: &dyn Platform) {
    match key.home {
        KeyHome::Hardware => platform.delete_key(key.id.clone()),
        KeyHome::Vault => platform.secret_delete(secret(&key.id)),
    }
}

/// A new key, not in the list yet.
pub fn generate(name: &str, home: KeyHome, platform: &dyn Platform) -> Result<SshKey, KeyError> {
    let id = crate::new_id();
    let comment = comment(name);
    match home {
        KeyHome::Hardware => {
            let spki = platform.create_key(id.clone())?;
            let line = goatty_ssh::p256_line(&spki, &comment).inspect_err(|_| platform.delete_key(id.clone())).map_err(failed)?;
            let info = goatty_ssh::parse_public_key(&line).map_err(failed)?;
            Ok(describe(id, name, home, info))
        }
        KeyHome::Vault => store(id, name, SoftwareKey::generate(KeyKind::Ed25519, &comment).map_err(failed)?, platform),
    }
}

/// A key from a file or the clipboard: OpenSSH, PEM or PKCS#8.
pub fn import(name: &str, text: &str, passphrase: Option<&str>, platform: &dyn Platform) -> Result<SshKey, KeyError> {
    let key = SoftwareKey::parse(text, passphrase).map_err(failed)?.ok_or(KeyError::NeedsPassphrase)?;
    store(crate::new_id(), name, key, platform)
}

fn store(id: String, name: &str, key: SoftwareKey, platform: &dyn Platform) -> Result<SshKey, KeyError> {
    let text = key.to_openssh().map_err(failed)?;
    platform.secret_put(secret(&id), text.as_bytes().to_vec())?;
    Ok(describe(id, name, KeyHome::Vault, key.info()))
}

fn describe(id: String, name: &str, home: KeyHome, info: goatty_ssh::KeyInfo) -> SshKey {
    let algorithm = match (info.algorithm.as_str(), info.rsa_bits) {
        ("ssh-rsa", Some(bits)) => format!("RSA {bits}"),
        ("ssh-ed25519", _) => "Ed25519".into(),
        ("ecdsa-sha2-nistp256", _) => "ECDSA P-256".into(),
        (other, _) => other.to_string(),
    };
    let name = [name.trim(), info.comment.trim(), &algorithm].into_iter().find(|n| !n.is_empty()).unwrap_or_default().to_string();
    SshKey {
        id,
        name,
        algorithm,
        public_key: info.public,
        fingerprint: info.fingerprint,
        home,
        created: crate::now_unix(),
        certificate: None,
    }
}

/// The comment in the public key, so it can be told apart in
/// `authorized_keys`.
fn comment(name: &str) -> String {
    let words: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let words = words.trim_matches('-');
    if words.is_empty() { "goatty-mobile".into() } else { format!("goatty-{words}") }
}

/// The key, ready to log in with, and its certificate if it has one. `None`:
/// it can't be read without asking.
pub fn credential(key: &SshKey, platform: &dyn Platform, interactive: bool) -> Result<Option<Credential>, PlatformError> {
    let Some(plain) = bare_credential(key, platform, interactive)? else { return Ok(None) };
    Ok(Some(match key.certificate.as_ref().map(|c| Certificate::parse(&c.text)) {
        Some(Ok(certificate)) => Credential::Certified { certificate, key: Box::new(plain) },
        Some(Err(e)) => {
            log::warn!("the certificate of {}: {e}", key.name);
            plain
        }
        None => plain,
    }))
}

fn bare_credential(key: &SshKey, platform: &dyn Platform, interactive: bool) -> Result<Option<Credential>, PlatformError> {
    if key.home == KeyHome::Hardware {
        return Ok(Some(Credential::Stored { id: key.id.clone(), public: key.public_key.clone() }));
    }
    let Some(bytes) = platform.secret_get(secret(&key.id), interactive)? else { return Ok(None) };
    let bytes = zeroize::Zeroizing::new(bytes);
    let text = std::str::from_utf8(&bytes).map_err(|_| PlatformError::Failed { why: "the saved key is damaged".into() })?;
    match SoftwareKey::parse(text, None) {
        Ok(Some(k)) => Ok(Some(Credential::Key(k))),
        _ => Err(PlatformError::Failed { why: "the saved key is damaged".into() }),
    }
}
