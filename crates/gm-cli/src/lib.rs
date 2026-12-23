//! What a phone does for the core, done by a desktop: for [`main`](../main.rs)
//! and the end-to-end tests. The vault is a directory of plain files, so
//! don't keep real secrets in it.

pub mod paint;

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use goatty_mobile_core::questions::QuestionKind;
use goatty_mobile_core::tailnet::TailnetWay;
use goatty_mobile_core::{App, AppConfig, CoreError, Notice, PaneEvent, Platform, PlatformError, Progress, Topic};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{DerSignature, SigningKey};
use p256::pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _, EncodePublicKey as _};
use parking_lot::{Condvar, Mutex};

fn failed(e: impl std::fmt::Display) -> PlatformError {
    PlatformError::Failed { why: e.to_string() }
}

/// What happened since the start, for whoever waits for it.
pub struct Desktop {
    vault: PathBuf,
    changes: Mutex<u64>,
    woken: Condvar,
    events: Mutex<Vec<(u64, PaneEvent)>>,
    dirty: Mutex<HashMap<u64, u64>>,
    /// The notices shown now.
    pub notices: Mutex<Vec<Notice>>,
    pub signatures: AtomicU64,
    /// The desktop's own routes lead into the tailnet, if it's in one.
    pub tailnet: Mutex<TailnetWay>,
    /// In none of the networks its hosts are in.
    pub away: AtomicBool,
}

impl Desktop {
    pub fn app(dir: PathBuf) -> Result<(Arc<App>, Arc<Self>), CoreError> {
        let me = Arc::new(Self {
            vault: dir.join("vault"),
            changes: Mutex::default(),
            woken: Condvar::new(),
            events: Mutex::default(),
            dirty: Mutex::default(),
            notices: Mutex::default(),
            signatures: AtomicU64::new(0),
            tailnet: Mutex::new(TailnetWay::Through { network: 0 }),
            away: AtomicBool::new(false),
        });
        std::fs::create_dir_all(&me.vault).map_err(|e| CoreError::Failed { why: e.to_string() })?;
        let config = AppConfig { dir: dir.join("app").to_string_lossy().into_owned(), device: "gm-cli".into() };
        Ok((App::new(config, me.clone())?, me))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.vault.join(name.replace([':', '/'], "-"))
    }

    fn notify(&self) {
        *self.changes.lock() += 1;
        self.woken.notify_all();
    }

    /// Wait until `f` says something. It's asked again after every change.
    pub fn wait_for<T>(&self, limit: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
        let end = Instant::now() + limit;
        loop {
            let seen = *self.changes.lock();
            if let Some(v) = f() {
                return Some(v);
            }
            let mut now = self.changes.lock();
            if *now == seen {
                // Some states (round trip times) change without a word.
                self.woken.wait_until(&mut now, end.min(Instant::now() + Duration::from_millis(200)));
            }
            drop(now);
            if Instant::now() >= end {
                return f();
            }
        }
    }

    pub fn take_events(&self) -> Vec<(u64, PaneEvent)> {
        std::mem::take(&mut *self.events.lock())
    }

    /// Whether the pane wants to be drawn (again).
    pub fn take_dirty(&self, pane: u64) -> bool {
        self.dirty.lock().remove(&pane).is_some()
    }
}

impl Platform for Desktop {
    fn changed(&self, _: Topic) {
        self.notify();
    }

    fn pane_dirty(&self, pane: u64) {
        *self.dirty.lock().entry(pane).or_default() += 1;
        self.notify();
    }

    fn pane_event(&self, pane: u64, event: PaneEvent) {
        self.events.lock().push((pane, event));
        self.notify();
    }

    fn notice(&self, notice: Notice) {
        let mut all = self.notices.lock();
        all.retain(|n| n.key != notice.key);
        all.push(notice);
        drop(all);
        self.notify();
    }

    fn notice_over(&self, key: String) {
        self.notices.lock().retain(|n| n.key != key);
        self.notify();
    }

    fn secret_get(&self, name: String, _: bool) -> Result<Option<Vec<u8>>, PlatformError> {
        match std::fs::read(self.file(&name)) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(failed(e)),
        }
    }

    fn secret_put(&self, name: String, value: Vec<u8>) -> Result<(), PlatformError> {
        std::fs::write(self.file(&name), value).map_err(failed)
    }

    fn secret_delete(&self, name: String) {
        let _ = std::fs::remove_file(self.file(&name));
    }

    fn create_key(&self, id: String) -> Result<Vec<u8>, PlatformError> {
        let secret = loop {
            let mut bytes = [0u8; 32];
            std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).map_err(failed)?;
            if let Ok(key) = SigningKey::from_slice(&bytes) {
                break key;
            }
        };
        std::fs::write(self.file(&format!("hardware:{id}")), secret.to_pkcs8_der().map_err(failed)?.as_bytes()).map_err(failed)?;
        Ok(secret.verifying_key().to_public_key_der().map_err(failed)?.into_vec())
    }

    fn delete_key(&self, id: String) {
        self.secret_delete(format!("hardware:{id}"));
    }

    fn sign(&self, id: String, data: Vec<u8>) -> Result<Vec<u8>, PlatformError> {
        self.signatures.fetch_add(1, Ordering::Relaxed);
        let der = std::fs::read(self.file(&format!("hardware:{id}"))).map_err(failed)?;
        let signature: DerSignature = SigningKey::from_pkcs8_der(&der).map_err(failed)?.sign(&data);
        Ok(signature.as_bytes().to_vec())
    }

    fn tailnet_way(&self, _: String) -> TailnetWay {
        *self.tailnet.lock()
    }

    fn lan_way(&self, _: String) -> Option<u64> {
        (!self.away.load(Ordering::Relaxed)).then_some(0)
    }

    fn download(&self, url: String, path: String, progress: Arc<Progress>) -> Result<(), PlatformError> {
        let response = ureq::get(&url).call().map_err(failed)?;
        let total = response.body().content_length().unwrap_or(0);
        let mut body = response.into_body().into_reader();
        let mut file = std::fs::File::create(path).map_err(failed)?;
        let (mut done, mut buf) = (0, vec![0; 64 * 1024]);
        loop {
            let n = body.read(&mut buf).map_err(failed)?;
            if n == 0 {
                return Ok(());
            }
            file.write_all(&buf[..n]).map_err(failed)?;
            done += n as u64;
            if !progress.report(done, total) {
                return Err(PlatformError::Cancelled);
            }
        }
    }
}

/// Answer every question: accept host keys, and use `password` for logins.
/// Returns whether there was one.
pub fn answer_all(app: &App, password: &str) -> bool {
    let questions = app.questions();
    for q in &questions {
        let fields = match &q.kind {
            QuestionKind::HostKey { .. } | QuestionKind::UseKey { .. } => vec![],
            QuestionKind::Login { fields, .. } => vec![password.to_string(); fields.len()],
        };
        app.answer(q.id, true, fields, false);
    }
    !questions.is_empty()
}
