//! The object the UI holds.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use zeroize::Zeroizing;

use crate::conn::{HostConn, HostView, Phase};
use crate::hosts::{Host, Hosts};
use crate::input::KeyInput;
use crate::keybar::{APP_ACTIONS, KeyLayout, Modifier, ModifierStates, Modifiers, ProgramRow};
use crate::keys::{self, KeyError, KeyHome, Keys, SshKey};
use crate::pane::{CellSize, Pane, PaneView};
use crate::platform::{Platform, Topic};
use crate::questions::{Answer, Question, Questions};
use crate::settings::{Settings, Store, ThemeChoice};
use crate::theme::UiColors;
use crate::{CoreError, Ctx, chord};

#[derive(Debug, Clone, uniffi::Record)]
pub struct AppConfig {
    /// A directory only this app can read.
    pub dir: String,
    /// The phone's name, shown on the computer.
    pub device: String,
}

/// An app action for the key bar's editor.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AppDescription {
    pub action: String,
    pub label: String,
}

#[derive(uniffi::Object)]
pub struct App {
    ctx: Arc<Ctx>,
    conns: Mutex<HashMap<String, Arc<HostConn>>>,
    /// Open terminals, in the order they were opened.
    panes: Mutex<Vec<Arc<Pane>>>,
    left: Mutex<Option<Instant>>,
}

impl App {
    fn conn(&self, id: &str) -> Arc<HostConn> {
        self.conns.lock().entry(id.to_string()).or_insert_with(|| HostConn::new(self.ctx.clone(), id)).clone()
    }

    fn drop_panes(&self, host: &str) {
        let gone: Vec<_> = {
            let mut panes = self.panes.lock();
            let (gone, kept) = std::mem::take(&mut *panes).into_iter().partition(|p| p.host.id == host);
            *panes = kept;
            gone
        };
        for p in &gone {
            p.detach();
        }
        if !gone.is_empty() {
            self.ctx.changed(Topic::Panes);
        }
    }

    fn add_key(&self, key: SshKey) -> Result<SshKey, KeyError> {
        let made = key.clone();
        let added = self.ctx.keys.lock().add(key);
        if added.is_err() {
            keys::discard(&made, &*self.ctx.platform);
        }
        self.ctx.changed(Topic::Keys);
        added
    }

    fn settings_changed(&self) {
        for p in self.panes.lock().iter() {
            p.apply_settings();
        }
        self.ctx.changed(Topic::Settings);
    }
}

#[uniffi::export]
impl App {
    #[uniffi::constructor]
    pub fn new(config: AppConfig, platform: Arc<dyn Platform>) -> Result<Arc<Self>, CoreError> {
        let dir = PathBuf::from(&config.dir);
        std::fs::create_dir_all(&dir).map_err(CoreError::failed)?;
        // Files fetched for viewing last for one run.
        let _ = std::fs::remove_dir_all(dir.join("downloads"));
        let ctx = Ctx {
            host_keys: goatty_ssh::HostKeys::new(dir.join("known_hosts")),
            hosts: Mutex::new(Hosts::load(dir.join("hosts.json"))),
            keys: Mutex::new(Keys::load(dir.join("keys.json"))),
            settings: RwLock::new(Store::load(&dir)),
            modifiers: Mutex::new(Modifiers::default()),
            questions: Questions::default(),
            foreground: AtomicBool::new(true),
            client_name: format!("goatty-mobile {} ({})", env!("CARGO_PKG_VERSION"), config.device),
            platform,
            dir,
        };
        Ok(Arc::new(Self { ctx: Arc::new(ctx), conns: Mutex::default(), panes: Mutex::default(), left: Mutex::default() }))
    }

    // ---- computers ----

    pub fn hosts(&self) -> Vec<HostView> {
        let hosts = self.ctx.hosts.lock().all().to_vec();
        let panes = self.panes.lock().iter().map(|p| ((p.host.id.clone(), p.session()), p.id())).collect();
        hosts.into_iter().map(|h| self.conn(&h.id).view(h, &panes)).collect()
    }

    /// Add a computer, or change one. `password`: save it in the vault; an
    /// empty one forgets it. Returns the computer's id.
    pub fn save_host(&self, mut host: Host, password: Option<String>) -> Result<String, CoreError> {
        let old = self.ctx.hosts.lock().get(&host.id).cloned();
        host.has_password = old.as_ref().is_some_and(|h| h.has_password);
        let moved = old.is_some_and(|o| {
            (o.address, o.port, o.user, o.jump) != (host.address.clone(), host.port, host.user.clone(), host.jump.clone())
        });
        let id = self.ctx.hosts.lock().put(host)?;
        if let Some(password) = password {
            let name = Host::password_secret(&id);
            let keep = !password.is_empty();
            if keep {
                self.ctx.platform.secret_put(name, password.into_bytes()).map_err(CoreError::failed)?;
            } else {
                self.ctx.platform.secret_delete(name);
            }
            self.ctx.hosts.lock().edit(&id, |h| h.has_password = keep);
        }
        if moved {
            self.disconnect(id.clone());
        }
        self.ctx.changed(Topic::Hosts);
        Ok(id)
    }

    pub fn forget_host(&self, id: String) -> Result<(), CoreError> {
        self.ctx.hosts.lock().remove(&id)?;
        self.disconnect(id.clone());
        self.conns.lock().remove(&id);
        self.ctx.platform.secret_delete(Host::password_secret(&id));
        self.ctx.changed(Topic::Hosts);
        Ok(())
    }

    /// Forget the computer's host key, after the user confirmed that it
    /// really has a new one. The next connect shows the new key.
    pub fn forget_host_key(&self, id: String) -> Result<(), CoreError> {
        let host = self.ctx.hosts.lock().get(&id).cloned();
        if let Some(h) = host {
            self.ctx.host_keys.forget(&h.address, h.port).map_err(CoreError::failed)?;
        }
        Ok(())
    }

    pub fn connect(&self, id: String) {
        self.conn(&id).connect();
    }

    /// Also closes the computer's terminals here. They keep running there.
    pub fn disconnect(&self, id: String) {
        self.drop_panes(&id);
        self.conn(&id).disconnect();
    }

    /// Read the computer's sessions again. Blocks.
    pub fn refresh(&self, id: String) {
        self.conn(&id).refresh();
    }

    /// Install or update goattyd there, after the user agreed.
    /// `end_sessions`: also if the running one has to stop for it.
    pub fn install_daemon(&self, id: String, end_sessions: bool) {
        self.conn(&id).install(end_sessions);
    }

    /// End a session, open here or not. Blocks.
    pub fn end_session(&self, id: String, session: u64) -> Result<(), CoreError> {
        let pane = self.panes.lock().iter().find(|p| p.host.id == id && p.session() == session).map(|p| p.id());
        if let Some(pane) = pane {
            return self.close_pane(pane, true);
        }
        let conn = self.conn(&id);
        conn.connection().ok_or(CoreError::NotConnected)?.kill(session)?;
        conn.refresh();
        Ok(())
    }

    // ---- questions ----

    pub fn questions(&self) -> Vec<Question> {
        self.ctx.questions.list()
    }

    /// `accept: false` cancels the login.
    pub fn answer(&self, question: u64, accept: bool, fields: Vec<String>, remember: bool) {
        let fields = fields.into_iter().map(Zeroizing::new).collect();
        self.ctx.questions.answer(question, accept.then_some(Answer { fields, remember }));
    }

    // ---- keys ----

    pub fn keys(&self) -> Vec<SshKey> {
        self.ctx.keys.lock().all().to_vec()
    }

    /// Blocks.
    pub fn create_key(&self, name: String, home: KeyHome) -> Result<SshKey, KeyError> {
        let key = keys::generate(&name, home, &*self.ctx.platform)?;
        self.add_key(key)
    }

    /// Blocks.
    pub fn import_key(&self, name: String, text: String, passphrase: Option<String>) -> Result<SshKey, KeyError> {
        let text = Zeroizing::new(text);
        let passphrase = passphrase.map(Zeroizing::new);
        let key = keys::import(&name, &text, passphrase.as_ref().map(|p| p.as_str()), &*self.ctx.platform)?;
        self.add_key(key)
    }

    pub fn rename_key(&self, id: String, name: String) {
        self.ctx.keys.lock().rename(&id, &name);
        self.ctx.changed(Topic::Keys);
    }

    /// Computers that used it ask for a password again.
    pub fn delete_key(&self, id: String) {
        self.ctx.keys.lock().remove(&id, &*self.ctx.platform);
        let users: Vec<String> = self.ctx.hosts.lock().all().iter().filter(|h| h.key.as_ref() == Some(&id)).map(|h| h.id.clone()).collect();
        for host in users {
            self.ctx.hosts.lock().edit(&host, |h| h.key = None);
        }
        self.ctx.changed(Topic::Keys);
        self.ctx.changed(Topic::Hosts);
    }

    /// "Set up a key for me": put a key on a connected computer and check that
    /// it logs in. Without `key`, the phone's own key is used, and made if
    /// there's none yet. Blocks.
    pub fn set_up_key(&self, host: String, key: Option<String>) -> Result<SshKey, CoreError> {
        let (known, own) = {
            let keys = self.ctx.keys.lock();
            let known = key.as_ref().and_then(|id| keys.get(id).cloned());
            (known, keys.all().iter().find(|k| k.home == KeyHome::Hardware).cloned())
        };
        let (key, fresh) = match known.or(own) {
            Some(k) => (k, false),
            None => {
                let make = |home| self.create_key("This phone".into(), home);
                let made = make(KeyHome::Hardware).or_else(|e| {
                    log::warn!("no key in secure hardware: {e}");
                    make(KeyHome::Vault)
                });
                (made.map_err(CoreError::failed)?, true)
            }
        };
        if let Err(e) = self.conn(&host).set_up_key(&key) {
            if fresh {
                self.delete_key(key.id.clone());
            }
            return Err(e.into());
        }
        Ok(key)
    }

    // ---- terminals ----

    /// Open a session of a connected computer, or a new shell in `cwd`.
    /// Blocks.
    pub fn open_pane(&self, host: String, session: Option<u64>, size: CellSize, cwd: Option<String>) -> Result<Arc<Pane>, CoreError> {
        let conn = self.conn(&host);
        let pane = match session {
            Some(id) => {
                let open = self.panes.lock().iter().find(|p| p.host.id == host && p.session() == id).cloned();
                if let Some(p) = open {
                    return Ok(p);
                }
                Pane::attach(&conn, &self.ctx, id, size)?
            }
            None => Pane::create(&conn, &self.ctx, size, cwd)?,
        };
        self.panes.lock().push(pane.clone());
        self.ctx.changed(Topic::Panes);
        conn.refresh();
        Ok(pane)
    }

    pub fn panes(&self) -> Vec<PaneView> {
        let panes = self.panes.lock().clone();
        panes.iter().map(|p| p.view()).collect()
    }

    pub fn pane(&self, id: u64) -> Option<Arc<Pane>> {
        self.panes.lock().iter().find(|p| p.id() == id).cloned()
    }

    /// Close a terminal here. `end`: also end its session; otherwise it keeps
    /// running. Blocks with `end`.
    pub fn close_pane(&self, id: u64, end: bool) -> Result<(), CoreError> {
        let Some(pane) = self.pane(id) else { return Ok(()) };
        if end {
            pane.kill()?;
        }
        self.panes.lock().retain(|p| p.id() != id);
        pane.detach();
        self.ctx.changed(Topic::Panes);
        let conn = pane.host.clone();
        std::thread::spawn(move || conn.refresh());
        Ok(())
    }

    // ---- the phone ----

    /// The app came to the front or left it.
    pub fn set_foreground(&self, on: bool) {
        self.ctx.foreground.store(on, Ordering::Release);
        let mut left = self.left.lock();
        if !on {
            *left = Some(Instant::now());
            return;
        }
        // Away for a moment only: the links are fine.
        if left.take().is_none_or(|t| t.elapsed() < Duration::from_secs(5)) {
            return;
        }
        for conn in self.conns.lock().values() {
            if conn.phase() == Phase::Connected {
                let conn = conn.clone();
                std::thread::spawn(move || {
                    conn.check_alive(Duration::from_secs(3));
                    conn.refresh();
                });
            }
        }
    }

    /// The phone's way to the internet changed.
    pub fn network_changed(&self) {
        for conn in self.conns.lock().values() {
            conn.network_changed();
        }
    }

    // ---- settings ----

    pub fn settings(&self) -> Settings {
        self.ctx.settings.read().view()
    }

    pub fn set_settings(&self, settings: Settings) -> Result<(), CoreError> {
        {
            let mut store = self.ctx.settings.write();
            store.apply(settings);
            store.save()?;
        }
        self.settings_changed();
        Ok(())
    }

    /// The phone's dark mode, for themes that follow it.
    pub fn set_system_dark(&self, dark: bool) {
        let changed = self.ctx.settings.write().set_system_dark(dark);
        if changed {
            self.settings_changed();
        }
    }

    pub fn colors(&self) -> UiColors {
        self.ctx.settings.read().ui_colors()
    }

    pub fn themes(&self) -> Vec<ThemeChoice> {
        self.ctx.settings.read().themes()
    }

    // ---- the key bar ----

    pub fn key_layout(&self) -> KeyLayout {
        self.ctx.settings.read().mobile.keys.clone()
    }

    pub fn default_key_layout(&self) -> KeyLayout {
        KeyLayout::default()
    }

    pub fn set_key_layout(&self, layout: KeyLayout) -> Result<(), CoreError> {
        layout.check()?;
        {
            let mut store = self.ctx.settings.write();
            store.mobile.keys = layout;
            store.save()?;
        }
        self.ctx.changed(Topic::Settings);
        Ok(())
    }

    /// The layout as text, to share or keep.
    pub fn export_key_layout(&self) -> String {
        serde_json::to_string_pretty(&self.ctx.settings.read().mobile.keys).unwrap_or_default()
    }

    pub fn parse_key_layout(&self, text: String) -> Result<KeyLayout, CoreError> {
        let layout: KeyLayout = serde_json::from_str(&text).map_err(|e| CoreError::from(format!("This isn't a key bar layout: {e}")))?;
        layout.check()?;
        Ok(layout)
    }

    /// Whether `chord` names a key ([`crate::keybar::KeyAction::Key`]).
    pub fn is_chord(&self, chord: String) -> bool {
        chord::parse(&chord).is_some()
    }

    pub fn app_actions(&self) -> Vec<AppDescription> {
        APP_ACTIONS.iter().map(|(a, l)| AppDescription { action: (*a).into(), label: (*l).into() }).collect()
    }

    /// The extra keys for the program in front.
    pub fn program_row(&self, program: Option<String>) -> Option<ProgramRow> {
        self.ctx.settings.read().mobile.keys.program_row(program.as_deref()).cloned()
    }

    pub fn modifiers(&self) -> ModifierStates {
        self.ctx.modifiers.lock().states()
    }

    /// A finger went down on a modifier, …
    pub fn modifier_down(&self, modifier: Modifier) {
        self.ctx.modifiers.lock().press(modifier);
        self.ctx.changed(Topic::Modifiers);
    }

    /// … and up again; `cancelled`: it slid away.
    pub fn modifier_up(&self, modifier: Modifier, cancelled: bool) {
        {
            let mut m = self.ctx.modifiers.lock();
            if cancelled { m.cancel(modifier) } else { m.release(modifier, Instant::now()) }
        }
        self.ctx.changed(Topic::Modifiers);
    }

    pub fn clear_modifiers(&self) {
        self.ctx.modifiers.lock().clear();
        self.ctx.changed(Topic::Modifiers);
    }

    /// goatty's shortcut for a hardware key press, by its action name.
    pub fn shortcut(&self, key: KeyInput) -> Option<String> {
        self.ctx.settings.read().action_for(&chord::spell(&key)?)
    }
}
