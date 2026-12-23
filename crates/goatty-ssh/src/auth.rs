//! Logging in: saved keys, the saved password, then the user.

use std::sync::Arc;
use std::time::Duration;

use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse as Interactive};
use russh::keys::agent::AgentIdentity;
use russh::keys::{Algorithm, HashAlg, PrivateKeyWithHashAlg, PublicKey};
use russh::{MethodKind, MethodSet};
use zeroize::Zeroizing;

use crate::keys::append_p256_signature;
use crate::login::{Clock, Events};
use crate::{Ask, Certificate, Credential, Error, Hop, LoggedIn, Prompt, Question, Reply, Result, SoftwareKey};

/// OpenSSH servers hang up after 6 tries by default; leave some for the
/// password.
const MAX_KEYS: usize = 4;
/// How often the user is asked again after a wrong answer.
const MAX_ASKED: usize = 3;
/// A host can chain any number of questions; stop at some point.
const MAX_ROUNDS: usize = 12;

struct Auth<'a> {
    handle: &'a mut Handle<Events>,
    hop: &'a Hop,
    ask: &'a Arc<dyn Ask>,
    clock: &'a Clock,
    limit: Duration,
    /// What the host still accepts.
    methods: MethodSet,
    /// What was tried, for the error.
    tried: Vec<String>,
    /// What was accepted; two factors can be both.
    accepted: LoggedIn,
    /// The saved password was refused, and nothing was answered since.
    saved_refused: bool,
}

enum Step {
    Done,
    /// Refused.
    Failed,
    /// Accepted, but the host wants more (two factors).
    Partial,
    /// The host asked nothing before it refused: this method isn't set up.
    Useless,
}

pub(crate) async fn log_in(
    handle: &mut Handle<Events>,
    hop: &Hop,
    ask: &Arc<dyn Ask>,
    interactive: bool,
    clock: &Clock,
    limit: Duration,
) -> Result<LoggedIn> {
    let mut a = Auth {
        handle,
        hop,
        ask,
        clock,
        limit,
        methods: MethodSet::empty(),
        tried: Vec::new(),
        accepted: LoggedIn::default(),
        saved_refused: false,
    };
    // Some hosts need nothing more (Tailscale SSH); the others answer with
    // what they accept.
    let none = a.handle.authenticate_none(hop.user.as_str());
    let none = a.clock.limit(&hop.host, limit, none).await?;
    if matches!(a.step(none)?, Step::Done) {
        return Ok(a.accepted);
    }

    let credentials = {
        let (ask, hop) = (ask.clone(), hop.clone());
        clock.ask(move || ask.credentials(&hop, interactive)).await?
    };
    let mut password = None;
    let mut keys = Vec::new();
    for c in credentials {
        match c {
            Credential::Password(p) => password = password.or(Some(p)),
            key => keys.push(key),
        }
    }
    keys.truncate(MAX_KEYS);
    let mut keys = keys.into_iter();
    let mut asked = 0;
    loop {
        if a.offers(MethodKind::PublicKey)
            && let Some(key) = keys.next()
        {
            let step = a.key(key).await?;
            a.accepted.key |= matches!(step, Step::Done | Step::Partial);
            match step {
                Step::Done => return Ok(a.accepted),
                _ => continue,
            }
        }
        let kind = [MethodKind::KeyboardInteractive, MethodKind::Password].into_iter().find(|m| a.offers(*m));
        let Some(kind) = kind else {
            return Err(a.denied(asked > 0));
        };
        let saved = password.take();
        if saved.is_none() && (!interactive || asked >= MAX_ASKED) {
            return Err(a.denied(asked > 0));
        }
        let automatic = saved.is_some();
        let step = match kind {
            MethodKind::KeyboardInteractive => a.interactive(saved.clone(), interactive, asked > 0).await?,
            _ => a.password(saved.clone(), asked > 0).await?,
        };
        a.accepted.answers |= matches!(step, Step::Done | Step::Partial);
        match step {
            Step::Done => return Ok(a.accepted),
            // Try the saved password with the next method.
            Step::Useless => {
                a.methods.remove(kind);
                password = saved;
            }
            Step::Failed if automatic => a.saved_refused = true,
            Step::Failed => {
                asked += 1;
                a.saved_refused = false;
            }
            Step::Partial => {}
        }
    }
}

impl Auth<'_> {
    fn offers(&self, m: MethodKind) -> bool {
        self.methods.contains(&m)
    }

    fn denied(&self, asked: bool) -> Error {
        let why = if self.tried.is_empty() {
            let accepts: Vec<&str> = self.methods.iter().map(<&str>::from).collect();
            format!("it accepts: {}", if accepts.is_empty() { "nothing we can do".into() } else { accepts.join(", ") })
        } else {
            format!("tried {}", self.tried.join(", "))
        };
        Error::Denied { host: self.hop.host.clone(), user: self.hop.user.clone(), asked, why }
    }

    fn step(&mut self, r: std::result::Result<AuthResult, russh::Error>) -> Result<Step> {
        match r.map_err(|e| Error::from_russh(&self.hop.host, e))? {
            AuthResult::Success => Ok(Step::Done),
            AuthResult::Failure { remaining_methods, partial_success } => self.refused(remaining_methods, partial_success),
        }
    }

    fn refused(&mut self, remaining: MethodSet, partial: bool) -> Result<Step> {
        if remaining.is_empty() && self.handle.is_closed() {
            // Hosts hang up after too many wrong tries.
            return Err(if self.tried.is_empty() { Error::closed(&self.hop.host, "during the login") } else { self.denied(true) });
        }
        self.methods = remaining;
        Ok(if partial { Step::Partial } else { Step::Failed })
    }

    fn note(&mut self, what: &str) {
        if !self.tried.iter().any(|t| t == what) {
            self.tried.push(what.into());
        }
    }

    async fn key(&mut self, credential: Credential) -> Result<Step> {
        if let Credential::Certified { certificate, key } = credential {
            let step = self.certificate(&certificate, &key).await?;
            return if matches!(step, Step::Failed) { Box::pin(self.key(*key)).await } else { Ok(step) };
        }
        let host = self.hop.host.clone();
        let user = self.hop.user.clone();
        match credential {
            Credential::Password(_) | Credential::Certified { .. } => Ok(Step::Failed),
            Credential::Key(key) => {
                self.note("a key");
                let hashes = self.hashes(&key).await?;
                let mut step = Step::Failed;
                for hash in hashes {
                    let key = PrivateKeyWithHashAlg::new(key.0.clone(), hash);
                    let r = self.clock.limit(&host, self.limit, self.handle.authenticate_publickey(user.as_str(), key)).await?;
                    step = self.step(r)?;
                    if !matches!(step, Step::Failed) {
                        break;
                    }
                }
                Ok(step)
            }
            Credential::Stored { id, public } => {
                self.note("this phone's key");
                let public = PublicKey::from_openssh(&public).map_err(|e| Error::Key(e.to_string()))?;
                let mut signer = Signer { ask: self.ask.clone(), clock: self.clock.clone(), id };
                let auth = self.handle.authenticate_publickey_with(user.as_str(), public, None, &mut signer);
                let r = self.clock.limit(&host, self.limit, auth).await?;
                self.signed(r)
            }
        }
    }

    fn signed(&mut self, r: std::result::Result<AuthResult, SignError>) -> Result<Step> {
        match r {
            Ok(r) => self.step(Ok(r)),
            Err(SignError::Ssh(e)) => Err(Error::from_russh(&self.hop.host, e)),
            // The user dismissed the fingerprint prompt, or the key store
            // lost the key: other ways may still work.
            Err(SignError::Key(e)) => {
                log::warn!("signing with the phone's key failed: {e}");
                self.note(&format!("this phone's key ({e})"));
                Ok(Step::Failed)
            }
        }
    }

    /// The signature algorithms to try with a key, the best first.
    async fn hashes(&mut self, key: &SoftwareKey) -> Result<Vec<Option<HashAlg>>> {
        if !matches!(key.0.algorithm(), Algorithm::Rsa { .. }) {
            return Ok(vec![None]);
        }
        let host = self.hop.host.clone();
        let best = self.clock.limit(&host, self.limit, self.handle.best_supported_rsa_hash()).await?;
        Ok(match best.map_err(|e| Error::from_russh(&host, e))? {
            Some(best) => vec![best],
            // Didn't say: today's algorithm, then the old one.
            None => vec![Some(HashAlg::Sha512), None],
        })
    }

    async fn certificate(&mut self, certificate: &Certificate, key: &Credential) -> Result<Step> {
        let (host, user) = (self.hop.host.clone(), self.hop.user.clone());
        if let Some(why) = certificate.unusable(&user) {
            // The host would refuse it, and count that as a try.
            self.note(&format!("a certificate that {why}"));
            return Ok(Step::Failed);
        }
        self.note("a certificate");
        match key {
            Credential::Key(key) => {
                let hash = self.hashes(key).await?.swap_remove(0);
                let key = PrivateKeyWithHashAlg::new(key.0.clone(), hash);
                let auth = self.handle.authenticate_openssh_cert(user, key, (*certificate.0).clone());
                let r = self.clock.limit(&host, self.limit, auth).await?;
                self.step(r)
            }
            Credential::Stored { id, .. } => {
                let mut signer = Signer { ask: self.ask.clone(), clock: self.clock.clone(), id: id.clone() };
                let auth = self.handle.authenticate_certificate_with(user, (*certificate.0).clone(), None, &mut signer);
                let r = self.clock.limit(&host, self.limit, auth).await?;
                self.signed(r)
            }
            _ => Ok(Step::Failed),
        }
    }

    async fn question(&self, q: Question) -> Result<Reply> {
        let ask = self.ask.clone();
        let n = q.prompts.len();
        let mut reply = self.clock.ask(move || ask.answer(&q)).await?.ok_or(Error::Cancelled)?;
        reply.answers.resize_with(n, Zeroizing::default);
        Ok(reply)
    }

    async fn remember(&self, password: Zeroizing<String>) {
        let (ask, hop) = (self.ask.clone(), self.hop.clone());
        let _ = self.clock.ask(move || ask.remember_password(&hop, &password)).await;
    }

    /// The `password` method, with the saved one or by asking.
    async fn password(&mut self, saved: Option<Zeroizing<String>>, retry: bool) -> Result<Step> {
        let (password, remember) = match saved {
            Some(p) => {
                self.note("the saved password");
                (p, false)
            }
            None => {
                let prompts = vec![Prompt { text: "Password".into(), echo: false }];
                let q = Question {
                    hop: self.hop.clone(),
                    title: String::new(),
                    instructions: String::new(),
                    prompts,
                    retry,
                    saved_refused: self.saved_refused,
                    can_remember: true,
                };
                let mut reply = self.question(q).await?;
                self.note("the password");
                (reply.answers.swap_remove(0), reply.remember)
            }
        };
        let r = self.handle.authenticate_password(self.hop.user.as_str(), password.as_str());
        let r = self.clock.limit(&self.hop.host, self.limit, r).await?;
        let step = self.step(r)?;
        if remember && !matches!(step, Step::Failed) {
            self.remember(password).await;
        }
        Ok(step)
    }

    /// The `keyboard-interactive` method: the host asks what it likes,
    /// usually just for the password, or for a one-time code after it.
    async fn interactive(&mut self, mut saved: Option<Zeroizing<String>>, may_ask: bool, mut retry: bool) -> Result<Step> {
        let host = self.hop.host.clone();
        let start = self.handle.authenticate_keyboard_interactive_start(self.hop.user.as_str(), None);
        let mut r = self.clock.limit(&host, self.limit, start).await?;
        let mut keep: Option<Zeroizing<String>> = None;
        let mut asked_anything = false;
        for _ in 0..MAX_ROUNDS {
            match r.map_err(|e| Error::from_russh(&host, e))? {
                Interactive::Success => {
                    if let Some(p) = keep {
                        self.remember(p).await;
                    }
                    return Ok(Step::Done);
                }
                Interactive::Failure { remaining_methods, partial_success } => {
                    let step = self.refused(remaining_methods, partial_success)?;
                    if partial_success && let Some(p) = keep {
                        self.remember(p).await;
                    }
                    return Ok(if asked_anything || partial_success { step } else { Step::Useless });
                }
                Interactive::InfoRequest { name, instructions, prompts } => {
                    let is_password = prompts.len() == 1 && !prompts[0].echo && asks_for_password(&prompts[0].prompt);
                    let answers = if prompts.is_empty() && instructions.trim().is_empty() && name.trim().is_empty() {
                        // Just a message without content: continue.
                        Vec::new()
                    } else if let (true, Some(p)) = (is_password, saved.take()) {
                        asked_anything = true;
                        self.note("the saved password");
                        vec![p]
                    } else if !may_ask {
                        return Err(self.denied(false));
                    } else {
                        asked_anything = true;
                        self.note(if is_password { "the password" } else { "the host's questions" });
                        let q = Question {
                            hop: self.hop.clone(),
                            title: name,
                            instructions,
                            prompts: prompts.into_iter().map(|p| Prompt { text: p.prompt, echo: p.echo }).collect(),
                            retry: std::mem::take(&mut retry),
                            saved_refused: is_password && self.saved_refused,
                            can_remember: is_password,
                        };
                        let reply = self.question(q).await?;
                        if is_password && reply.remember {
                            keep = reply.answers.first().cloned();
                        }
                        reply.answers
                    };
                    let answers = answers.iter().map(|a| a.to_string()).collect();
                    let next = self.handle.authenticate_keyboard_interactive_respond(answers);
                    r = self.clock.limit(&host, self.limit, next).await?;
                }
            }
        }
        Err(Error::closed(&host, "it keeps asking questions"))
    }
}

/// A one-time code must never be answered with, or saved as, the password.
/// Prompts are free text in the host's language, so this only recognises the
/// usual ones; anything else goes to the user.
fn asks_for_password(prompt: &str) -> bool {
    let p = prompt.to_lowercase();
    let otp = ["one-time", "one time", "otp", "code", "token", "verification", "authenticator", "new ", "retype"];
    let words = [
        "password",
        "passwort",
        "passphrase",
        "mot de passe",
        "contraseña",
        "senha",
        "wachtwoord",
        "パスワード",
        "密码",
        "пароль",
        "hasło",
    ];
    words.iter().any(|w| p.contains(w)) && !otp.iter().any(|w| p.contains(w))
}

enum SignError {
    Ssh(russh::Error),
    Key(String),
}

impl From<russh::SendError> for SignError {
    fn from(_: russh::SendError) -> Self {
        SignError::Ssh(russh::Error::SendError)
    }
}

/// Signs with a key in the platform's key store.
struct Signer {
    ask: Arc<dyn Ask>,
    clock: Clock,
    id: String,
}

impl russh::Signer for Signer {
    type Error = SignError;

    async fn auth_sign(
        &mut self,
        _key: &AgentIdentity,
        _hash: Option<HashAlg>,
        to_sign: Vec<u8>,
    ) -> std::result::Result<Vec<u8>, SignError> {
        let (ask, id) = (self.ask.clone(), self.id.clone());
        let work = self.clock.ask(move || {
            let der = ask.sign(&id, &to_sign)?;
            let mut out = to_sign;
            append_p256_signature(&mut out, &der).map_err(|e| e.to_string())?;
            Ok(out)
        });
        work.await.map_err(|e| SignError::Key(e.to_string()))?.map_err(SignError::Key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_not_passwords() {
        for yes in ["Password: ", "leon@box's password:", "(leon@box) Password for leon@box:", "Passwort:"] {
            assert!(asks_for_password(yes), "{yes}");
        }
        for no in ["Verification code: ", "One-time password (OATH) for `leon':", "New password: ", "PIN+Token:", "Duo two-factor login"] {
            assert!(!asks_for_password(no), "{no}");
        }
    }
}
