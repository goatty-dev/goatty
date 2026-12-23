//! Agent forwarding: programs on the host ask for signatures by the phone's
//! keys. They never get a key, and the user is asked every time.
//!
//! The protocol is draft-ietf-sshm-ssh-agent: listing keys and signing, and
//! nothing that would change what's here.

use std::sync::Arc;

use russh::keys::signature::Signer as _;
use russh::keys::ssh_key::Signature;
use russh::keys::ssh_key::private::KeypairData;
use russh::keys::{HashAlg, PublicKey};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::keys::{append_p256_signature, parse_public_key};
use crate::{Ask, Credential, Hop, KeyPurpose, KeyUse};

const FAILURE: u8 = 5;
const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;
const RSA_SHA2_256: u32 = 2;
const RSA_SHA2_512: u32 = 4;

/// As OpenSSH's own limit.
const MAX_MESSAGE: usize = 256 << 10;

/// Answer one program on the host until it hangs up.
pub(crate) async fn serve(mut stream: impl AsyncRead + AsyncWrite + Unpin, ask: Arc<dyn Ask>, hop: Hop) {
    loop {
        let mut len = [0; 4];
        if stream.read_exact(&mut len).await.is_err() {
            return;
        }
        let len = u32::from_be_bytes(len) as usize;
        if len == 0 || len > MAX_MESSAGE {
            return;
        }
        let mut message = vec![0; len];
        if stream.read_exact(&mut message).await.is_err() {
            return;
        }
        let (ask, hop) = (ask.clone(), hop.clone());
        // It may wait for the user, or for the key store.
        let reply = tokio::task::spawn_blocking(move || answer(&message, &*ask, &hop)).await.unwrap_or_else(|_| vec![FAILURE]);
        let mut out = Vec::with_capacity(4 + reply.len());
        out.extend_from_slice(&(reply.len() as u32).to_be_bytes());
        out.extend_from_slice(&reply);
        if stream.write_all(&out).await.is_err() {
            return;
        }
    }
}

fn answer(message: &[u8], ask: &dyn Ask, hop: &Hop) -> Vec<u8> {
    let reply = match message.split_first() {
        Some((&REQUEST_IDENTITIES, _)) => Some(identities(&ask.agent_keys(hop))),
        Some((&SIGN_REQUEST, rest)) => sign(rest, ask, hop),
        _ => None,
    };
    reply.unwrap_or_else(|| vec![FAILURE])
}

/// The `authorized_keys` line of a key that can sign.
fn line(c: &Credential) -> Option<String> {
    match c {
        Credential::Key(k) => Some(k.info().public),
        Credential::Stored { public, .. } => Some(public.clone()),
        Credential::Password(_) => None,
        Credential::Certified { key, .. } => line(key),
    }
}

fn blob(c: &Credential) -> Option<(Vec<u8>, String)> {
    let key = PublicKey::from_openssh(&line(c)?).ok()?;
    Some((key.to_bytes().ok()?, String::from_utf8_lossy(key.comment().as_bytes()).into_owned()))
}

fn identities(keys: &[Credential]) -> Vec<u8> {
    let keys: Vec<_> = keys.iter().filter_map(blob).collect();
    let mut out = vec![IDENTITIES_ANSWER];
    out.extend_from_slice(&(keys.len() as u32).to_be_bytes());
    for (blob, comment) in keys {
        put(&mut out, &blob);
        put(&mut out, comment.as_bytes());
    }
    out
}

fn sign(mut rest: &[u8], ask: &dyn Ask, hop: &Hop) -> Option<Vec<u8>> {
    let wanted = take(&mut rest)?;
    let data = take(&mut rest)?;
    let flags = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?);
    // Only what was offered: a host can ask for any key it has seen.
    let key = ask.agent_keys(hop).into_iter().find(|k| blob(k).is_some_and(|(b, _)| b == wanted))?;
    let info = parse_public_key(&line(&key)?).ok()?;
    if !ask.use_key(&KeyUse { hop: hop.clone(), key: info, purpose: purpose(data) }) {
        log::info!("a program on {} was refused a signature", hop.host);
        return None;
    }
    let mut out = vec![SIGN_RESPONSE];
    match unwrap(&key) {
        Credential::Key(k) => {
            let signature: Signature = match k.0.key_data() {
                KeypairData::Rsa(rsa) => {
                    let hash = match flags {
                        f if f & RSA_SHA2_512 != 0 => HashAlg::Sha512,
                        f if f & RSA_SHA2_256 != 0 => HashAlg::Sha256,
                        // SHA-1: nobody should still want it.
                        _ => return None,
                    };
                    (rsa, Some(hash)).try_sign(data).ok()?
                }
                _ => k.0.try_sign(data).ok()?,
            };
            let mut s = Vec::new();
            put(&mut s, signature.algorithm().as_str().as_bytes());
            put(&mut s, signature.as_bytes());
            put(&mut out, &s);
        }
        Credential::Stored { id, .. } => {
            let der = ask.sign(id, data).map_err(|e| log::warn!("signing for {} failed: {e}", hop.host)).ok()?;
            append_p256_signature(&mut out, &der).ok()?;
        }
        _ => return None,
    }
    Some(out)
}

fn unwrap(c: &Credential) -> &Credential {
    match c {
        Credential::Certified { key, .. } => unwrap(key),
        c => c,
    }
}

/// What is to be signed, as far as it says so itself.
fn purpose(data: &[u8]) -> KeyPurpose {
    let login = || {
        // RFC 4252, section 7: session id, SSH_MSG_USERAUTH_REQUEST, user, …
        let mut rest = data;
        take(&mut rest)?;
        rest = rest.strip_prefix(&[50])?;
        let user = take(&mut rest)?;
        (take(&mut rest)? == b"ssh-connection").then(|| KeyPurpose::Login { user: plain(user) })
    };
    let file = || {
        let mut rest = data.strip_prefix(b"SSHSIG")?;
        Some(KeyPurpose::Signature { namespace: plain(take(&mut rest)?) })
    };
    login().or_else(file).unwrap_or(KeyPurpose::Unknown)
}

/// Text from the host, for a question to the user.
fn plain(text: &[u8]) -> String {
    String::from_utf8_lossy(text).chars().filter(|c| !c.is_control()).take(64).collect()
}

fn take<'a>(from: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (len, rest) = from.split_first_chunk::<4>()?;
    let (s, rest) = rest.split_at_checked(u32::from_be_bytes(*len) as usize)?;
    *from = rest;
    Some(s)
}

fn put(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s);
}

#[cfg(test)]
mod tests {
    use parking_lot::Mutex;
    use russh::keys::signature::Verifier;

    use super::*;
    use crate::{HostKeyQuestion, KeyKind, Question, Reply, SoftwareKey};

    struct Phone {
        keys: Vec<Credential>,
        allow: bool,
        asked: Mutex<Vec<KeyUse>>,
    }

    impl Ask for Phone {
        fn credentials(&self, _: &Hop, _: bool) -> Vec<Credential> {
            Vec::new()
        }
        fn host_key(&self, _: &HostKeyQuestion) -> bool {
            false
        }
        fn answer(&self, _: &Question) -> Option<Reply> {
            None
        }
        fn remember_password(&self, _: &Hop, _: &str) {}
        fn sign(&self, _: &str, _: &[u8]) -> Result<Vec<u8>, String> {
            Err("no key store".into())
        }
        fn agent_keys(&self, _: &Hop) -> Vec<Credential> {
            self.keys.clone()
        }
        fn use_key(&self, request: &KeyUse) -> bool {
            self.asked.lock().push(request.clone());
            self.allow
        }
    }

    fn request(key: &SoftwareKey, data: &[u8]) -> Vec<u8> {
        let mut m = vec![SIGN_REQUEST];
        put(&mut m, &key.0.public_key().to_bytes().unwrap());
        put(&mut m, data);
        m.extend_from_slice(&[0; 4]);
        m
    }

    #[test]
    fn signs_only_offered_keys_and_only_when_allowed() {
        let key = |k| SoftwareKey::generate(k, "phone").unwrap();
        let (mine, other) = (key(KeyKind::Ed25519), key(KeyKind::EcdsaP256));
        let mut phone = Phone { keys: vec![Credential::Key(mine.clone())], allow: true, asked: Mutex::default() };
        let hop = Hop::new("1", "box", 22, "me");

        let list = answer(&[REQUEST_IDENTITIES], &phone, &hop);
        assert_eq!(list[..5], [IDENTITIES_ANSWER, 0, 0, 0, 1]);
        assert!(list.ends_with(b"phone"));

        let mut data = Vec::new();
        put(&mut data, b"session");
        data.push(50);
        put(&mut data, b"root");
        put(&mut data, b"ssh-connection");
        let reply = answer(&request(&mine, &data), &phone, &hop);
        assert_eq!(reply[0], SIGN_RESPONSE);
        let mut rest = &reply[1..];
        let mut s = take(&mut rest).unwrap();
        assert_eq!(take(&mut s).unwrap(), b"ssh-ed25519");
        let signature = Signature::new(russh::keys::Algorithm::Ed25519, take(&mut s).unwrap()).unwrap();
        Verifier::verify(mine.0.public_key(), &data, &signature).unwrap();
        assert_eq!(phone.asked.lock()[0].purpose, KeyPurpose::Login { user: "root".into() });

        let mut git = b"SSHSIG".to_vec();
        put(&mut git, b"git");
        assert_eq!(purpose(&git), KeyPurpose::Signature { namespace: "git".into() });

        assert_eq!(answer(&request(&other, &data), &phone, &hop), [FAILURE], "a key that wasn't offered");
        assert_eq!(phone.asked.lock().len(), 1, "and nobody was bothered with it");
        phone.allow = false;
        assert_eq!(answer(&request(&mine, &data), &phone, &hop), [FAILURE]);
        // Adding or removing keys, and nonsense.
        for bad in [&[17, 0, 0][..], &[19], &[SIGN_REQUEST], &[SIGN_REQUEST, 0xff, 0xff, 0xff, 0xff], &[]] {
            assert_eq!(answer(bad, &phone, &hop), [FAILURE]);
        }
    }
}
