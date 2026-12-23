//! The object the UI holds.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use goatty_proto::WorkspaceUid;
use parking_lot::{Mutex, RwLock};
use zeroize::Zeroizing;

use crate::conn::{HostView, Phase};
use crate::hosts::{Host, Hosts};
use crate::input::KeyInput;
use crate::keybar::{APP_ACTIONS, KeyLayout, Modifier, ModifierStates, Modifiers, ProgramRow};
use crate::keys::{self, KeyError, KeyHome, Keys, SshKey};
use crate::network::{DataUse, Network, NetworkState, Usage};
use crate::pane::{CellSize, Pane, PaneView};
use crate::platform::{Notice, Platform, Topic};
use crate::questions::{Answer, Question, Questions};
use crate::settings::{Settings, Store, ThemeChoice};
use crate::theme::UiColors;
use crate::workspace::Event;
use crate::workspace::act::WorkspaceAction;
use crate::workspace::catalog::Catalog;
use crate::workspace::desk::{Goal, Shared, Then};
use crate::workspace::view::{Opening, Resume, StartView, WorkspaceView};
use crate::{CoreError, Ctx, chord, demo};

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
    core: Arc<Shared>,
    left: Mutex<Option<Instant>>,
    /// Hosts that were let go in the background.
    resting: Mutex<Vec<String>>,
}

/// A place to go.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Target {
    Workspace {
        uid: String,
        tab: Option<u64>,
    },
    /// The workspace that was used last there.
    Host {
        host: String,
    },
    Session {
        host: String,
        session: u64,
    },
    /// A new shell, in the workspace that was used last there.
    Shell {
        host: String,
        cwd: Option<String>,
    },
    NewWorkspace {
        host: String,
        name: Option<String>,
    },
    /// A shell on another host, in the open workspace.
    AddHost {
        host: String,
    },
}

/// A pane on screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Shown {
    pub host_id: String,
    pub session: u64,
}

fn uid(text: &str) -> Result<WorkspaceUid, CoreError> {
    text.parse().map_err(|_| CoreError::from("This isn't a workspace.".to_string()))
}

impl App {
    fn drop_panes(&self, host: &str) {
        let gone: Vec<_> = {
            let mut panes = self.core.panes.lock();
            let (gone, kept) = std::mem::take(&mut *panes).into_iter().partition(|p| p.host.id == host);
            *panes = kept;
            gone
        };
        for p in &gone {
            p.detach();
        }
        if !gone.is_empty() {
            self.core.ctx.changed(Topic::Panes);
        }
    }

    fn add_key(&self, key: SshKey) -> Result<SshKey, KeyError> {
        let made = key.clone();
        let added = self.core.ctx.keys.lock().add(key);
        if added.is_err() {
            keys::discard(&made, &*self.core.ctx.platform);
        }
        self.core.ctx.changed(Topic::Keys);
        added
    }

    /// The host to connect first for a workspace: the one with the tab, else
    /// the one that was used last.
    fn host_for(&self, uid: WorkspaceUid, tab: Option<u64>) -> Option<String> {
        let saved: Vec<String> = self.core.ctx.hosts.lock().all().iter().map(|h| h.id.clone()).collect();
        let catalog = self.core.ctx.catalog.lock();
        let parts: Vec<_> = catalog.parts(uid).into_iter().filter(|(h, _)| saved.contains(h)).collect();
        let with = parts.iter().find(|(_, w)| w.layout.tabs.iter().chain(&w.layout.detached).any(|t| Some(t.id) == tab));
        with.or_else(|| parts.iter().max_by_key(|(_, w)| w.active)).map(|(h, _)| (*h).clone())
    }

    fn settings_changed(&self) {
        for p in self.core.panes.lock().iter() {
            p.apply_settings();
        }
        self.core.sync_panes();
        self.core.ctx.changed(Topic::Workspaces);
        self.core.ctx.changed(Topic::Settings);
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
        let (events, heard) = flume::unbounded();
        let ctx = Ctx {
            network: Network::default(),
            usage: Usage::load(dir.join("usage.json")),
            catalog: Mutex::new(Catalog::load(dir.join("workspaces.json"))),
            events,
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
        Ok(Arc::new(Self { core: Shared::new(Arc::new(ctx), heard), left: Mutex::default(), resting: Mutex::default() }))
    }

    // ---- computers ----

    pub fn hosts(&self) -> Vec<HostView> {
        let hosts = self.core.ctx.hosts.lock().all().to_vec();
        let panes = self.core.panes.lock().iter().map(|p| ((p.host.id.clone(), p.session()), p.id())).collect();
        hosts.into_iter().map(|h| self.core.conn(&h.id).view(h, &panes)).collect()
    }

    /// Add a computer, or change one. `password`: save it in the vault; an
    /// empty one forgets it. Returns the computer's id.
    pub fn save_host(&self, mut host: Host, password: Option<String>) -> Result<String, CoreError> {
        let old = self.core.ctx.hosts.lock().get(&host.id).cloned();
        host.has_password = old.as_ref().is_some_and(|h| h.has_password);
        let moved = old.is_some_and(|o| {
            (o.address, o.port, o.user, o.jump) != (host.address.clone(), host.port, host.user.clone(), host.jump.clone())
        });
        let id = self.core.ctx.hosts.lock().put(host)?;
        if let Some(password) = password {
            let name = Host::password_secret(&id);
            let keep = !password.is_empty();
            if keep {
                self.core.ctx.platform.secret_put(name, password.into_bytes()).map_err(CoreError::failed)?;
            } else {
                self.core.ctx.platform.secret_delete(name);
            }
            self.core.ctx.hosts.lock().edit(&id, |h| h.has_password = keep);
        }
        if moved {
            self.disconnect(id.clone());
        }
        self.core.ctx.changed(Topic::Hosts);
        Ok(id)
    }

    /// Show what the app does without a real host ([`crate::demo`]).
    pub fn look_around(&self) -> Result<(), CoreError> {
        {
            let mut hosts = self.core.ctx.hosts.lock();
            if hosts.get(demo::ID).is_none() {
                hosts.put(demo::host())?;
            }
        }
        self.core.ctx.changed(Topic::Hosts);
        self.open(Target::Workspace { uid: demo::UID.to_string(), tab: None })
            .or_else(|_| self.open(Target::Host { host: demo::ID.into() }))
    }

    pub fn forget_host(&self, id: String) -> Result<(), CoreError> {
        self.core.ctx.hosts.lock().remove(&id)?;
        self.disconnect(id.clone());
        if id == demo::ID {
            demo::start_over();
        }
        self.core.conns.lock().remove(&id);
        self.core.ctx.catalog.lock().forget(&id);
        self.core.ctx.usage.forget(&id);
        self.core.ctx.platform.secret_delete(Host::password_secret(&id));
        self.core.ctx.changed(Topic::Hosts);
        self.core.ctx.changed(Topic::Workspaces);
        Ok(())
    }

    /// Forget the computer's host key, after the user confirmed that it
    /// really has a new one. The next connect shows the new key.
    pub fn forget_host_key(&self, id: String) -> Result<(), CoreError> {
        let host = self.core.ctx.hosts.lock().get(&id).cloned();
        if let Some(h) = host {
            self.core.ctx.host_keys.forget(&h.address, h.port).map_err(CoreError::failed)?;
        }
        Ok(())
    }

    pub fn connect(&self, id: String) {
        self.core.conn(&id).connect();
    }

    /// Also closes the computer's terminals here. They keep running there.
    pub fn disconnect(&self, id: String) {
        self.drop_panes(&id);
        self.core.conn(&id).disconnect();
        self.core.host_left(&id);
    }

    /// Let go of every connection, as after a while in the background. The
    /// open workspace stays, and coming to the front connects again.
    pub fn rest(&self) {
        let ids: Vec<String> = {
            let conns = self.core.conns.lock();
            conns.iter().filter(|(_, c)| c.connection().is_some()).map(|(id, _)| id.clone()).collect()
        };
        for id in &ids {
            self.drop_panes(id);
            self.core.conn(id).disconnect();
            self.core.host_rests(id);
        }
        self.resting.lock().extend(ids);
    }

    /// One of the theme's 16 colors for its tabs; `None`: one from its name.
    pub fn set_host_color(&self, id: String, ansi: Option<u8>) -> Result<(), CoreError> {
        let Some(label) = self.core.ctx.hosts.lock().get(&id).map(|h| h.label().to_string()) else { return Ok(()) };
        {
            let mut s = self.core.ctx.settings.write();
            s.set_host_color(&label, ansi);
            s.save()?;
        }
        self.core.ctx.changed(Topic::Hosts);
        self.core.ctx.changed(Topic::Workspaces);
        Ok(())
    }

    /// Move a host up or down in the list.
    pub fn move_host(&self, id: String, by: i32) -> Result<(), CoreError> {
        self.core.ctx.hosts.lock().shift(&id, by)?;
        self.core.ctx.changed(Topic::Hosts);
        Ok(())
    }

    /// How much data went to and from it.
    pub fn data_use(&self, id: String) -> DataUse {
        self.core.conn(&id).data_use()
    }

    pub fn reset_data_use(&self, id: String) {
        self.core.ctx.usage.forget(&id);
    }

    /// Read the computer's sessions again. Blocks.
    pub fn refresh(&self, id: String) {
        self.core.conn(&id).refresh();
    }

    /// Install or update goattyd there, after the user agreed.
    /// `end_sessions`: also if the running one has to stop for it.
    pub fn install_daemon(&self, id: String, end_sessions: bool) {
        self.core.conn(&id).install(end_sessions);
    }

    /// End a session, open here or not. Blocks.
    pub fn end_session(&self, id: String, session: u64) -> Result<(), CoreError> {
        let pane = self.core.panes.lock().iter().find(|p| p.host.id == id && p.session() == session).map(|p| p.id());
        if let Some(pane) = pane {
            return self.close_pane(pane, true);
        }
        let conn = self.core.conn(&id);
        conn.connection().ok_or(CoreError::NotConnected)?.kill(session)?;
        conn.refresh();
        Ok(())
    }

    // ---- questions ----

    pub fn questions(&self) -> Vec<Question> {
        self.core.ctx.questions.list()
    }

    /// `accept: false` cancels the login.
    pub fn answer(&self, question: u64, accept: bool, fields: Vec<String>, remember: bool) {
        let fields = fields.into_iter().map(Zeroizing::new).collect();
        self.core.ctx.questions.answer(question, accept.then_some(Answer { fields, remember }));
    }

    // ---- keys ----

    pub fn keys(&self) -> Vec<SshKey> {
        self.core.ctx.keys.lock().all().to_vec()
    }

    /// Blocks.
    pub fn create_key(&self, name: String, home: KeyHome) -> Result<SshKey, KeyError> {
        let key = keys::generate(&name, home, &*self.core.ctx.platform)?;
        self.add_key(key)
    }

    /// Blocks.
    pub fn import_key(&self, name: String, text: String, passphrase: Option<String>) -> Result<SshKey, KeyError> {
        let text = Zeroizing::new(text);
        let passphrase = passphrase.map(Zeroizing::new);
        let key = keys::import(&name, &text, passphrase.as_ref().map(|p| p.as_str()), &*self.core.ctx.platform)?;
        self.add_key(key)
    }

    pub fn rename_key(&self, id: String, name: String) {
        self.core.ctx.keys.lock().rename(&id, &name);
        self.core.ctx.changed(Topic::Keys);
    }

    /// Computers that used it ask for a password again.
    pub fn delete_key(&self, id: String) {
        self.core.ctx.keys.lock().remove(&id, &*self.core.ctx.platform);
        let users: Vec<String> =
            self.core.ctx.hosts.lock().all().iter().filter(|h| h.key.as_ref() == Some(&id)).map(|h| h.id.clone()).collect();
        for host in users {
            self.core.ctx.hosts.lock().edit(&host, |h| h.key = None);
        }
        self.core.ctx.changed(Topic::Keys);
        self.core.ctx.changed(Topic::Hosts);
    }

    /// "Set up a key for me": put a key on a connected computer and check that
    /// it logs in. Without `key`, the phone's own key is used, and made if
    /// there's none yet. Blocks.
    pub fn set_up_key(&self, host: String, key: Option<String>) -> Result<SshKey, CoreError> {
        let (known, own) = {
            let keys = self.core.ctx.keys.lock();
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
        if let Err(e) = self.core.conn(&host).set_up_key(&key) {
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
        let conn = self.core.conn(&host);
        let pane = match session {
            Some(id) => {
                let open = self.core.panes.lock().iter().find(|p| p.host.id == host && p.session() == id).cloned();
                if let Some(p) = open {
                    return Ok(p);
                }
                Pane::attach(&conn, &self.core.ctx, id, size)?
            }
            None => Pane::create(&conn, &self.core.ctx, size, cwd)?,
        };
        self.core.panes.lock().push(pane.clone());
        self.core.ctx.changed(Topic::Panes);
        conn.refresh();
        Ok(pane)
    }

    pub fn panes(&self) -> Vec<PaneView> {
        let panes = self.core.panes.lock().clone();
        panes.iter().map(|p| p.view()).collect()
    }

    pub fn pane(&self, id: u64) -> Option<Arc<Pane>> {
        self.core.panes.lock().iter().find(|p| p.id() == id).cloned()
    }

    /// Close a terminal here. `end`: also end its session; otherwise it keeps
    /// running. Blocks with `end`.
    pub fn close_pane(&self, id: u64, end: bool) -> Result<(), CoreError> {
        let Some(pane) = self.pane(id) else { return Ok(()) };
        if end {
            pane.kill()?;
        }
        self.core.panes.lock().retain(|p| p.id() != id);
        pane.detach();
        self.core.ctx.changed(Topic::Panes);
        let conn = pane.host.clone();
        std::thread::spawn(move || conn.refresh());
        Ok(())
    }

    // ---- workspaces ----

    /// Go to a place, connecting on the way ([`App::opening`]). Returns at
    /// once.
    pub fn open(&self, target: Target) -> Result<(), CoreError> {
        match target {
            Target::Workspace { uid: text, tab } => {
                let uid = uid(&text)?;
                let host = self.host_for(uid, tab).ok_or_else(|| CoreError::from("This workspace isn't there anymore.".to_string()))?;
                self.core.go(Goal::new(host, Some(uid), tab.map_or(Then::Show, Then::Tab)));
            }
            Target::Host { host } => self.core.go(Goal::new(host, None, Then::Show)),
            Target::Session { host, session } => self.core.go(Goal::new(host, None, Then::Session(session))),
            Target::Shell { host, cwd } => self.core.go(Goal::new(host, None, Then::Shell { cwd })),
            Target::NewWorkspace { host, name } => self.core.go_new(host, name),
            Target::AddHost { host } => self.core.go_add(host),
        }
        Ok(())
    }

    /// Where the app is on its way to.
    pub fn opening(&self) -> Option<Opening> {
        self.core.opening()
    }

    pub fn stop_opening(&self) {
        self.core.stop_going();
    }

    pub fn workspace(&self) -> Option<WorkspaceView> {
        self.core.workspace()
    }

    /// Stop showing the open workspace. Everything in it keeps running.
    pub fn leave_workspace(&self) {
        self.core.leave();
    }

    /// Connect the open workspace's hosts again.
    pub fn connect_workspace(&self) {
        self.core.connect_parts();
    }

    /// Blocks when it starts a shell.
    pub fn act(&self, action: WorkspaceAction) -> Result<(), CoreError> {
        self.core.act(action)
    }

    /// Blocks.
    pub fn rename_workspace(&self, workspace: String, name: String) -> Result<(), CoreError> {
        self.core.rename_workspace(uid(&workspace)?, &name)
    }

    /// `end`: also what runs in it. Blocks.
    pub fn close_workspace(&self, workspace: String, end: bool) -> Result<(), CoreError> {
        self.core.close_workspace(uid(&workspace)?, end)
    }

    /// Open the next one, or with a negative `by` one before.
    pub fn step_workspace(&self, by: i32) -> bool {
        let Some(uid) = self.core.neighbor_workspace(by) else { return false };
        let Some(host) = self.host_for(uid, None) else { return false };
        self.core.go(Goal::new(host, Some(uid), Then::Show));
        true
    }

    pub fn start_view(&self) -> StartView {
        self.core.start()
    }

    /// Where the app should open instead of the start screen.
    pub fn resume(&self) -> Option<Resume> {
        self.core.resume()
    }

    /// Something the user should know, like that a session ended. Once.
    pub fn take_note(&self) -> Option<String> {
        self.core.desk.lock().note.take()
    }

    /// The terminal's whole area. `splits`: a tab's panes show side by side
    /// in it.
    pub fn set_area(&self, size: CellSize, splits: bool) {
        self.core.set_area(size, splits);
    }

    /// The panes on screen now.
    pub fn set_visible(&self, panes: Vec<Shown>) {
        self.core.set_visible(panes.into_iter().map(|p| (p.host_id, p.session)).collect());
    }

    // ---- notifications ----

    /// Newest first.
    pub fn recent_notices(&self) -> Vec<Notice> {
        self.core.recent_notices()
    }

    pub fn dismiss_notices(&self) {
        self.core.dismiss_notices();
    }

    // ---- the phone ----

    /// The app came to the front or left it.
    pub fn set_foreground(&self, on: bool) {
        if self.core.ctx.foreground.swap(on, Ordering::AcqRel) == on {
            return;
        }
        self.core.ctx.send(Event::Foreground(on));
        let mut left = self.left.lock();
        if !on {
            *left = Some(Instant::now());
            return;
        }
        let rested = std::mem::take(&mut *self.resting.lock());
        if !rested.is_empty() {
            for id in &rested {
                self.core.conn(id).connect();
            }
            *left = None;
            return;
        }
        for p in self.core.panes.lock().iter() {
            p.wake();
        }
        // Away for a moment only: the links are fine.
        if left.take().is_none_or(|t| t.elapsed() < Duration::from_secs(5)) {
            return;
        }
        for conn in self.core.conns.lock().values() {
            if conn.phase() == Phase::Connected {
                let conn = conn.clone();
                std::thread::spawn(move || {
                    conn.check_alive(Duration::from_secs(2));
                    conn.refresh();
                });
            }
        }
    }

    /// What the phone knows about its network. `switched`: it's another one,
    /// so the connections over the last one are dead.
    pub fn set_network(&self, state: NetworkState, switched: bool) {
        let before = self.core.ctx.network.get();
        self.core.ctx.network.set(state);
        if switched && state.online {
            for conn in self.core.conns.lock().values() {
                conn.network_changed();
            }
        }
        if before.metered != state.metered {
            self.core.sync_panes();
        }
    }

    /// Whether only what's on screen uses data now.
    pub fn saves_data(&self) -> bool {
        self.core.ctx.saves_data()
    }

    // ---- settings ----

    pub fn settings(&self) -> Settings {
        self.core.ctx.settings.read().view()
    }

    pub fn set_settings(&self, settings: Settings) -> Result<(), CoreError> {
        {
            let mut store = self.core.ctx.settings.write();
            store.apply(settings);
            store.save()?;
        }
        self.settings_changed();
        Ok(())
    }

    /// The phone's dark mode, for themes that follow it.
    pub fn set_system_dark(&self, dark: bool) {
        let changed = self.core.ctx.settings.write().set_system_dark(dark);
        if changed {
            self.settings_changed();
        }
    }

    pub fn colors(&self) -> UiColors {
        self.core.ctx.settings.read().ui_colors()
    }

    pub fn themes(&self) -> Vec<ThemeChoice> {
        self.core.ctx.settings.read().themes()
    }

    // ---- the key bar ----

    pub fn key_layout(&self) -> KeyLayout {
        self.core.ctx.settings.read().mobile.keys.clone()
    }

    pub fn default_key_layout(&self) -> KeyLayout {
        KeyLayout::default()
    }

    pub fn set_key_layout(&self, layout: KeyLayout) -> Result<(), CoreError> {
        layout.check()?;
        {
            let mut store = self.core.ctx.settings.write();
            store.mobile.keys = layout;
            store.save()?;
        }
        self.core.ctx.changed(Topic::Settings);
        Ok(())
    }

    /// The layout as text, to share or keep.
    pub fn export_key_layout(&self) -> String {
        serde_json::to_string_pretty(&self.core.ctx.settings.read().mobile.keys).unwrap_or_default()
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
        self.core.ctx.settings.read().mobile.keys.program_row(program.as_deref()).cloned()
    }

    pub fn modifiers(&self) -> ModifierStates {
        self.core.ctx.modifiers.lock().states()
    }

    /// A finger went down on a modifier, …
    pub fn modifier_down(&self, modifier: Modifier) {
        self.core.ctx.modifiers.lock().press(modifier);
        self.core.ctx.changed(Topic::Modifiers);
    }

    /// … and up again; `cancelled`: it slid away.
    pub fn modifier_up(&self, modifier: Modifier, cancelled: bool) {
        {
            let mut m = self.core.ctx.modifiers.lock();
            if cancelled { m.cancel(modifier) } else { m.release(modifier, Instant::now()) }
        }
        self.core.ctx.changed(Topic::Modifiers);
    }

    pub fn clear_modifiers(&self) {
        self.core.ctx.modifiers.lock().clear();
        self.core.ctx.changed(Topic::Modifiers);
    }

    /// goatty's shortcut for a hardware key press, by its action name.
    pub fn shortcut(&self, key: KeyInput) -> Option<String> {
        self.core.ctx.settings.read().action_for(&chord::spell(&key)?)
    }
}
