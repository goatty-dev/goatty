//! One shared shell config on every host, from the GUI's side (#313, #382).
//!
//! Sync is explicitly opt-in and discovery is read-only until the user
//! chooses to share or adopt a config:
//!
//! * **Fresh installs** start local-only (`member = None`) and never auto-seed
//!   or send `Trust`/`Push` to remote hosts on connect.
//! * **Discovery** (`host_shared::inspect`) reads `Status` and pulls entries
//!   without writing to any peer. Only confirmed members of this computer's
//!   active sync group receive automatic background pushes.
//! * **One decision per new host/group**:
//!   1. New client connects to a host carrying an existing shared config →
//!      one sticky toast combines trust + join + direction (and suppresses
//!      the redundant missing-tools toast on adoption).
//!   2. Synced client connects to an undecided host → one sticky toast to
//!      sync (keeping differences as overrides, or replacing) or keep separate.
//!   3. Neither machine has a shared config yet → one sticky toast picking
//!      the direction or keeping them separate.
//!   4. Decisions are keyed by host/group identity (never config hash), and
//!      dismissing snoozes quietly for the session so local edits and
//!      reconnects never re-ask.
//!   5. A question goes away once it's settled elsewhere (Settings → Sync,
//!      another window, another computer): every toast here that asks for
//!      something says when it still holds, from what [`Shared`] knows now
//!      ([`Shared::question`], `trust_question`, `open_conflicts`).
//! * **Causal conflicts** (#382): genuine concurrent edits to the same key
//!   preserve each host's active value and surface one non-blocking toast
//!   linking to the flat conflict list in Settings → Sync.
//!
//! Hosts that follow but have no tab open are visited in the background
//! ([`background`]), so changes don't wait for the next connect.
//!
//! Older daemons keep the push sync (`shell_sync`). Edits made in the
//! settings window go through [`publish`].

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use goatty_client::Connection;
use goatty_config::shared::{self, ClientState, Conflict, Entry, Hlc, PluginPin, SharedDoc, Signer, Trust};
use goatty_config::{HostSettings, store};
use goatty_shell::shared::api::Status;
use goatty_shell::shared::{self as host_shared, Device, Peer, PeerAccess};
use gpui::{App, Global};

use crate::settings_window::{self, HostLink, Page};
use crate::toast::{self, Toast};

pub mod background;

/// What the user chose for syncing right after installing `goattyd` on a new
/// host from [`crate::connect::ConnectView`] (#382).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InstallSync {
    /// Normal connect (not a fresh install, or no sync toggle was shown).
    #[default]
    None,
    /// User opted into syncing in the install prompt: join without another ask.
    Sync,
    /// User left the sync toggle off in the install prompt: don't nag again.
    Separate,
}

/// An active shared config discovered on a remote host that this computer
/// hasn't adopted/trusted yet (#382).
#[derive(Debug, Clone)]
pub struct AvailableShared {
    pub label: String,
    /// Active signer `(device_id, display_name)` pairs from that host's trust view.
    pub signers: Vec<(String, String)>,
    /// Whether the user explicitly chose "Keep separate" for this host/group.
    pub declined: bool,
}

impl AvailableShared {
    pub fn signer_ids(&self) -> Vec<String> {
        self.signers.iter().map(|(id, _)| id.clone()).collect()
    }

    pub fn signer_names(&self) -> String {
        let names: Vec<&str> = self.signers.iter().map(|(_, n)| n.as_str()).collect();
        crate::shell_setup::names(&names)
    }
}

/// What inline direction prompt Settings → Sync should show before turning
/// sync on for a host (#382).
#[derive(Debug, Clone)]
pub enum DirectionChoice {
    /// No ambiguity: already started or nothing differs.
    Immediate,
    /// Local isn't synced yet, remote follows an existing shared config, and
    /// local has its own customizations.
    AdoptShared { host_id: String, label: String, signers: String, local_summary: String },
    /// Local follows a shared config, remote is undecided/separate and has
    /// differences from the shared config.
    JoinRemote { host_id: String, label: String, remote_summary: String },
    /// Neither machine has a shared config yet and remote has custom settings.
    FirstSync { host_id: String, label: String, local_summary: Option<String>, remote_summary: String },
}

/// What this process knows about the shared config.
#[derive(Default)]
pub struct Shared {
    /// Everything the last exchange saw, merged.
    pub doc: SharedDoc,
    /// The devices this computer trusts.
    pub trust: Trust,
    /// This device (and this computer's host id: the same key).
    pub me: Option<String>,
    /// Every host met or named in the shared config, by id.
    pub hosts: BTreeMap<String, Known>,
    /// Devices the user chose not to be asked about again.
    pub ignored: BTreeSet<String>,
    /// Remote host ids explicitly declined ("Keep separate") while local isn't synced.
    pub declined_hosts: BTreeSet<String>,
    /// Signer device ids of remote shared configs explicitly declined.
    pub declined_groups: BTreeSet<String>,
    /// The newest exchange started, and the newest one recorded: an older
    /// result finishing later doesn't replace a newer one.
    started: u64,
    recorded: u64,
    /// Exchanges running now.
    running: usize,
    /// Visits to hosts without a connection.
    away: background::Away,
}

impl Global for Shared {}

/// What to ask about a host nobody decided about yet ([`Shared::question`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Question {
    /// It has a shared config, this computer doesn't follow one.
    Adopt,
    /// Neither follows one.
    Start,
    /// This computer follows one, the host doesn't.
    Join,
    /// Both follow one, but not the same.
    Merge,
}

/// A host as the scope picker and the Hosts page show it.
#[derive(Clone)]
pub struct Known {
    pub label: String,
    /// The connection the last exchange used (`None`: not connected).
    pub link: Option<HostLink>,
    pub status: Option<Status>,
    /// When it was last exchanged with (unix seconds).
    pub synced_unix: Option<u64>,
    pub error: Option<String>,
}

/// How a host stands, for the badge next to it (#382).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Member + trusts the active signers + had everything when it was last
    /// exchanged with, connected now or not (green).
    Synced,
    /// Remote host has an unadopted / unapproved shared config available (amber).
    Available,
    /// Member, but behind, not met yet in this run, or the last exchange/apply failed (amber).
    Waiting,
    /// Explicitly opted out (`member == false`, or declined) (neutral).
    Separate,
    /// Never decided / not synced yet (neutral).
    NotSynced,
    /// Not connected and doesn't follow (neutral).
    Offline,
}

impl Standing {
    pub fn label(self) -> &'static str {
        match self {
            Standing::Synced => "Synced",
            Standing::Available => "Shared config available",
            Standing::Waiting => "Waiting to sync",
            Standing::Separate => "Separate",
            Standing::NotSynced => "Not synced",
            Standing::Offline => "Offline",
        }
    }
}

impl Shared {
    /// What `id` is called.
    pub fn label(&self, id: &str) -> String {
        if self.me.as_deref() == Some(id) {
            return "This computer".into();
        }
        self.hosts
            .get(id)
            .map(|k| k.label.clone())
            .or_else(|| self.doc.name(id, &self.trust))
            .or_else(|| {
                // Fall back to any self-signed name in the document for display.
                self.doc
                    .all_for(&shared::Key::Name(id.to_owned()).to_string())
                    .filter_map(|e| e.value().and_then(serde_json::Value::as_str))
                    .next()
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| shared::short_id(id).to_owned())
    }

    /// This computer's own membership state (`Some(true)` = opted in).
    pub fn local_member_state(&self) -> Option<bool> {
        let me = self.me.as_deref()?;
        self.hosts.get(me).and_then(|k| k.status.as_ref()).and_then(|s| s.member).or_else(|| self.doc.member(me, &self.trust))
    }

    /// Whether `This computer` actively follows a shared config.
    pub fn is_local_member(&self) -> bool {
        self.local_member_state() == Some(true)
    }

    /// The version of personal plugin `id` the shared config carries
    /// (`None`: it doesn't carry it).
    pub fn shared_personal_version(&self, id: &str) -> Option<String> {
        let (value, _) = self.doc.personal(&self.trust).remove(id)?;
        Some(value.get("version").and_then(serde_json::Value::as_str).unwrap_or_default().to_owned())
    }

    /// Whether `id` follows THIS computer's trusted shared config.
    /// Never reports a remote host as following when `This computer` isn't a
    /// member or doesn't trust that host's signers (#382).
    pub fn member(&self, id: &str) -> Option<bool> {
        if self.me.as_deref() == Some(id) {
            return self.local_member_state();
        }
        if !self.is_local_member() {
            return None;
        }
        self.doc.member(id, &self.trust)
    }

    /// If remote host `id` carries an active shared config that this computer
    /// hasn't adopted/trusted yet, describe it.
    pub fn remote_shared_available(&self, id: &str) -> Option<AvailableShared> {
        if self.me.as_deref() == Some(id) {
            return None;
        }
        let known = self.hosts.get(id)?;
        let st = known.status.as_ref()?;
        if st.member != Some(true) {
            return None;
        }
        if self.is_local_member() && self.doc.member(id, &self.trust) == Some(true) {
            return None;
        }
        let signers = active_signers_of(&self.doc, st, &self.hosts);
        if self.is_local_member() && !signers.is_empty() && signers.iter().all(|(d, _)| self.trust.contains(d)) {
            return None;
        }
        let declined = self.declined_hosts.contains(id)
            || (!signers.is_empty() && signers.iter().all(|(d, _)| self.declined_groups.contains(d) || self.ignored.contains(d)));
        Some(AvailableShared { label: self.label(id), signers, declined })
    }

    /// The one question to ask about host `id` now; `None` once it's decided
    /// (or for a host no exchange met).
    fn question(&self, id: &str) -> Option<Question> {
        if self.me.as_deref() == Some(id) || !self.hosts.contains_key(id) {
            return None;
        }
        let available = self.remote_shared_available(id);
        if !self.is_local_member() {
            return match available {
                Some(a) => (!a.declined).then_some(Question::Adopt),
                None => {
                    let declined = self.local_member_state() == Some(false) || self.declined_hosts.contains(id);
                    (!declined).then_some(Question::Start)
                }
            };
        }
        if self.doc.member(id, &self.trust).is_some() {
            return None;
        }
        match available {
            Some(a) => (!a.declined).then_some(Question::Merge),
            None => Some(Question::Join),
        }
    }

    /// How many settings here would change by trusting `device`, when that's
    /// worth asking: not once it's trusted or ignored, and not when its
    /// changes say what this config says already (the review would be empty).
    fn trust_question(&self, device: &str) -> Option<usize> {
        if !self.is_local_member() || self.ignored.contains(device) || self.trust.contains(device) {
            return None;
        }
        if !self.untrusted_devices().iter().any(|u| u.device == device) {
            return None;
        }
        Some(self.doc.trust_preview(&self.trust, device).changes.len()).filter(|n| *n > 0)
    }

    /// Which of the conflicts `told` (by what was on each side) are still open.
    fn open_conflicts(&self, told: &ConflictFingerprint) -> usize {
        let now = fingerprint(&self.conflicts());
        told.iter().filter(|c| now.contains(c)).count()
    }

    /// Whether host `id` still waits for a review of one of the plugins `ids`.
    fn needs_review(&self, id: &str, ids: &[String]) -> bool {
        let status = self.hosts.get(id).and_then(|k| k.status.as_ref());
        self.is_local_member() && status.is_some_and(|s| s.needs_review.iter().any(|r| ids.contains(&r.id)))
    }

    /// Connected remote hosts offering an unadopted (non-declined) shared config.
    pub fn available_shared(&self) -> Vec<AvailableShared> {
        self.hosts
            .iter()
            .filter(|(_, k)| k.link.as_ref().is_some_and(HostLink::is_connected))
            .filter_map(|(id, _)| self.remote_shared_available(id))
            .filter(|a| !a.declined)
            .collect()
    }

    /// Active causal conflicts in this computer's trusted shared config (#382).
    pub fn conflicts(&self) -> Vec<Conflict> {
        if !self.is_local_member() {
            return Vec::new();
        }
        self.doc.conflicts(&self.trust)
    }

    pub fn standing(&self, id: &str) -> Standing {
        let k = self.hosts.get(id);
        let online = k.and_then(|k| k.link.as_ref()).is_some_and(HostLink::is_connected);
        if self.me.as_deref() == Some(id) {
            return match self.local_member_state() {
                Some(true) => {
                    let st = k.and_then(|k| k.status.as_ref());
                    let failed = k.is_some_and(|k| k.error.is_some()) || st.and_then(|s| s.last_apply.as_ref()).is_some_and(apply_failed);
                    let behind = st.is_some_and(|s| !self.doc.newer_than(&s.have).is_empty());
                    if online && !failed && !behind { Standing::Synced } else { Standing::Waiting }
                }
                Some(false) => Standing::Separate,
                None => Standing::NotSynced,
            };
        }
        if self.is_local_member() {
            match self.doc.member(id, &self.trust) {
                Some(true) => {
                    let st = k.and_then(|k| k.status.as_ref());
                    // A host without a connection counts too: it has what it had
                    // when goatty last visited it.
                    let agrees = st.is_some_and(|s| s.member == Some(true));
                    let failed = k.is_some_and(|k| k.error.is_some()) || st.and_then(|s| s.last_apply.as_ref()).is_some_and(apply_failed);
                    let behind = st.is_some_and(|s| !self.doc.newer_than(&s.have).is_empty());
                    if agrees && !failed && !behind { Standing::Synced } else { Standing::Waiting }
                }
                Some(false) => Standing::Separate,
                None => {
                    if self.remote_shared_available(id).is_some_and(|a| !a.declined) {
                        Standing::Available
                    } else if online {
                        Standing::NotSynced
                    } else {
                        Standing::Offline
                    }
                }
            }
        } else if let Some(avail) = self.remote_shared_available(id) {
            if avail.declined { Standing::Separate } else { Standing::Available }
        } else if self.declined_hosts.contains(id) {
            Standing::Separate
        } else if online {
            Standing::NotSynced
        } else {
            Standing::Offline
        }
    }

    /// Whether goatty can reach `id` now (this computer always).
    pub fn online(&self, id: &str) -> bool {
        self.me.as_deref() == Some(id) || self.hosts.get(id).and_then(|k| k.link.as_ref()).is_some_and(HostLink::is_connected)
    }

    /// The hosts that follow this computer's shared config (empty when this
    /// computer doesn't), as [`listed`](Self::listed) orders them.
    pub fn members(&self) -> Vec<String> {
        if !self.is_local_member() {
            return Vec::new();
        }
        self.listed().into_iter().filter(|id| self.member(id) == Some(true)).collect()
    }

    /// Every host to list: this computer first, then the others by name.
    pub fn listed(&self) -> Vec<String> {
        let mut ids: BTreeSet<String> = self.hosts.keys().cloned().collect();
        if self.is_local_member() {
            ids.extend(self.doc.members(&self.trust).into_keys());
        }
        let mut out: Vec<String> = ids.into_iter().collect();
        out.sort_by_key(|id| (self.me.as_deref() != Some(id.as_str()), self.label(id).to_lowercase()));
        out
    }

    /// The WSL distribution `distro` of this computer, if an exchange met it.
    pub fn wsl_id(&self, distro: &str) -> Option<String> {
        self.hosts.iter().find(|(_, k)| k.link.as_ref().and_then(HostLink::wsl_distro) == Some(distro)).map(|(id, _)| id.clone())
    }

    /// Whether `id` is a WSL distribution of this computer.
    pub fn is_wsl(&self, id: &str) -> bool {
        self.hosts.get(id).and_then(|k| k.link.as_ref()).is_some_and(HostLink::is_wsl)
    }

    /// The host behind `link`, if an exchange met it.
    pub fn id_of(&self, link: &HostLink) -> Option<String> {
        if link.is_local() {
            return self.me.clone();
        }
        self.hosts.iter().find(|(_, k)| k.link.as_ref().is_some_and(|l| l.same(link))).map(|(id, _)| id.clone())
    }

    /// Other devices whose entries wait to be trusted on this computer.
    /// Never includes this computer's own device key (#379).
    pub fn untrusted_devices(&self) -> Vec<goatty_shell::shared::api::Untrusted> {
        let Some(me) = self.me.as_deref() else { return Vec::new() };
        let Some(local) = self.hosts.get(me).and_then(|k| k.status.as_ref()) else { return Vec::new() };
        untrusted_other_devices(local, me)
    }
}

/// Untrusted devices reported by `local`, excluding this computer's own key `me` (#379).
fn untrusted_other_devices(local: &Status, me: &str) -> Vec<goatty_shell::shared::api::Untrusted> {
    local.untrusted.iter().filter(|u| u.device != me).cloned().collect()
}

/// Active signers of a remote host's shared config, with display names.
fn active_signers_of(doc: &SharedDoc, st: &Status, hosts: &BTreeMap<String, Known>) -> Vec<(String, String)> {
    let remote_roots: BTreeSet<String> = st.roots.iter().cloned().collect();
    let remote_trust = doc.trust(&remote_roots);
    let mut active: BTreeSet<String> = BTreeSet::new();
    for e in doc.entries() {
        if !remote_trust.contains(&e.device) {
            continue;
        }
        if matches!(e.parsed_key(), Some(shared::Key::Name(_))) {
            continue;
        }
        active.insert(e.device.clone());
    }
    if active.is_empty() {
        active.extend(st.roots.iter().cloned());
    }
    active
        .into_iter()
        .map(|d| {
            let name = doc
                .name(&d, &remote_trust)
                .or_else(|| hosts.get(&d).map(|k| k.label.clone()))
                .or_else(|| (d == st.host && !st.name.is_empty()).then(|| st.name.clone()))
                .unwrap_or_else(|| shared::short_id(&d).to_owned());
            (d, name)
        })
        .collect()
}

/// The shared state (empty before the first exchange).
pub fn state(cx: &App) -> Option<&Shared> {
    cx.try_global::<Shared>()
}

/// This device's key.
fn device() -> Result<Device> {
    let dirs = goatty_shell::Dirs::from_env().context("no $HOME: goatty has nowhere to keep its device key")?;
    Device::load(&dirs)
}

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The hosts an exchange reaches: this computer's goattyd (or this process
/// with `--local`), `hint`, and every other connection that takes part.
fn peers(hint: Option<HostLink>) -> Vec<HostLink> {
    let mut out: Vec<HostLink> = Vec::new();
    let push = |out: &mut Vec<HostLink>, l: HostLink| {
        if l.shares_config() && !out.iter().any(|o| o.same(&l)) {
            out.push(l);
        }
    };
    match &hint {
        Some(l @ HostLink::Local(_)) => push(&mut out, l.clone()),
        _ => match crate::hosts::pool::open(goatty_client::Endpoint::Local) {
            Ok(c) => push(&mut out, HostLink::Daemon(c)),
            Err(e) => log::info!("shared config: this computer's goattyd isn't reachable: {e:#}"),
        },
    }
    if let Some(l) = hint {
        push(&mut out, l);
    }
    for c in crate::hosts::pool::all() {
        if c.is_connected() {
            push(&mut out, HostLink::Daemon(c));
        }
    }
    out
}

/// How [`run_exchange`] decides which peers get `Trust` and `Push` (#382).
#[derive(Clone, Default)]
enum SyncMode {
    /// Read-only discovery first; push only to confirmed members of this
    /// computer's active sync group (never to undecided, separate, or foreign
    /// hosts, and never on a fresh un-synced install).
    #[default]
    DiscoverAndSyncMembers,
    /// Explicit user action (adopt, join, start sync, or leave a following host):
    /// also grant `TrustAndSync` to `trust_and_sync` hosts and `Sync` to
    /// `push_only` hosts.
    Explicit { trust_and_sync: BTreeSet<String>, push_only: BTreeSet<String> },
}

/// A host that couldn't take an exchange's change, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostProblem {
    pub host: String,
    pub problems: Vec<String>,
}

/// What actually went wrong in a host's failed apply ([`Status::last_apply`]).
///
/// Its lines also say what went well ("applied 2 setting change(s)",
/// "installed …"), and older daemons put known limitations there too: a
/// shared plugin for another OS or shell ("… can't be installed here: supports
/// linux only") and what the host can't use of a config that did apply
/// ("⚠ aliases.x: skipped for PowerShell"). Neither is a failure: the host's
/// own settings pages show the limitations. Empty when nothing else is left.
pub fn apply_problems(lines: &[String]) -> Vec<String> {
    const PROGRESS: [&str; 5] = ["applied ", "installed ", "Installed ", "uninstalled ", "kept "];
    lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('⚠'))
        .filter(|l| !PROGRESS.iter().any(|p| l.starts_with(p)))
        .filter(|l| !l.contains(" can't be installed here: "))
        .map(str::to_owned)
        .collect()
}

/// A host's last apply failed for a reason other than a known limitation.
pub fn apply_failed(a: &goatty_shell::shared::api::Applied) -> bool {
    !a.ok && !apply_problems(&a.lines).is_empty()
}

/// What an exchange came back with.
pub struct Outcome {
    pub x: host_shared::Exchange,
    pub links: Vec<HostLink>,
    /// How many of `links`, at the end, are visits that end with the exchange.
    visits: usize,
    pub me: String,
}

impl Outcome {
    /// At least one goattyd stored what this exchange pushed (or there was
    /// nothing to push).
    pub fn saved_anywhere(&self) -> bool {
        let ok = |i: &usize| self.x.statuses[*i].is_some() && !self.x.errors.iter().any(|(j, _)| j == i);
        let pushed: Vec<usize> = (0..self.links.len()).filter(|i| self.x.pushed[*i] > 0).collect();
        if pushed.is_empty() { (0..self.links.len()).any(|i| ok(&i)) } else { pushed.iter().any(ok) }
    }

    /// The hosts that couldn't store or apply what this exchange pushed,
    /// each with only what went wrong there (see [`apply_problems`]).
    pub fn host_problems(&self) -> Vec<HostProblem> {
        (0..self.links.len())
            .filter_map(|i| {
                let st = self.x.statuses[i].as_ref();
                let mut problems: Vec<String> =
                    self.x.errors.iter().filter(|(j, _)| *j == i).map(|(_, e)| format!("couldn't sync: {e}")).collect();
                if let Some(a) = st.and_then(|s| s.last_apply.as_ref()).filter(|a| !a.ok) {
                    problems.extend(apply_problems(&a.lines));
                }
                if problems.is_empty() {
                    return None;
                }
                let host = match st.map(|s| s.name.trim()).filter(|n| !n.is_empty()) {
                    Some(n) if !self.links[i].is_local() => n.to_owned(),
                    _ if self.links[i].is_local() => "This computer".to_owned(),
                    _ => self.links[i].label(),
                };
                Some(HostProblem { host, problems })
            })
            .collect()
    }

    fn index_of(&self, link: &HostLink) -> Option<usize> {
        self.links.iter().position(|l| l.same(link))
    }

    fn local_index(&self) -> Option<usize> {
        self.links.iter().position(HostLink::is_local)
    }

    fn local_link(&self) -> Option<HostLink> {
        self.local_index().map(|i| self.links[i].clone())
    }

    fn status_of(&self, link: &HostLink) -> Option<&Status> {
        self.index_of(link).and_then(|i| self.x.statuses[i].as_ref())
    }

    /// This computer's trust: its goattyd's roots plus this device itself, so
    /// entries signed on this computer always count here (#379).
    fn trust(&self) -> Trust {
        let mut roots: BTreeSet<String> =
            self.local_index().and_then(|i| self.x.statuses[i].as_ref()).map(|s| s.roots.iter().cloned().collect()).unwrap_or_default();
        roots.insert(self.me.clone());
        self.x.doc.trust(&roots)
    }

    fn local_member_state(&self) -> Option<bool> {
        let local_st = self.local_index().and_then(|i| self.x.statuses[i].as_ref());
        local_st.and_then(|s| s.member).or_else(|| self.x.doc.member(&self.me, &self.trust()))
    }

    fn is_local_member(&self) -> bool {
        self.local_member_state() == Some(true)
    }
}

/// Decide whether Pass 2 (`Trust` / `Push`) should run after read-only
/// discovery `x`, and what [`PeerAccess`] each peer gets (#382, #379).
///
/// Returns `None` on a fresh / un-synced client with no explicit user action,
/// keeping discovery strictly read-only. When this computer's own key `me_id`
/// already opted into a shared config (e.g. while local `goattyd` was absent)
/// or local `goattyd` holds entries signed by `me_id` that it doesn't trust
/// yet, Pass 2 runs so local `goattyd` trusts `me_id` automatically without
/// touching undecided or foreign remote hosts.
fn plan_peer_access(
    x: &mut host_shared::Exchange,
    local_idx: Option<usize>,
    me_id: &str,
    extra: Vec<Entry>,
    mode: &SyncMode,
) -> Option<Vec<PeerAccess>> {
    let extra_non_empty = !extra.is_empty();
    let explicit = matches!(mode, SyncMode::Explicit { .. });
    let local_st = local_idx.and_then(|i| x.statuses[i].as_ref());
    let local_was_member = local_st.is_some_and(|s| s.member == Some(true));
    let local_has_untrusted_me = local_st.is_some_and(|s| s.untrusted.iter().any(|u| u.device == me_id));
    let me_decided_member = {
        let mut roots: BTreeSet<String> = local_st.map(|s| s.roots.iter().cloned().collect()).unwrap_or_default();
        roots.insert(me_id.to_owned());
        let trust = x.doc.trust(&roots);
        x.doc.member(me_id, &trust) == Some(true)
    };

    // On a fresh / un-synced client with no explicit user action,
    // stop here: zero Trust, zero Push.
    if !local_was_member && !me_decided_member && !local_has_untrusted_me && !extra_non_empty && !explicit {
        return None;
    }

    x.doc.merge(extra);

    // Compute this computer's effective trust after merging `extra` (always
    // including `me_id`, since Pass 2 trusts `me_id` on local `goattyd`).
    let mut local_roots: BTreeSet<String> =
        local_idx.and_then(|i| x.statuses[i].as_ref()).map(|s| s.roots.iter().cloned().collect()).unwrap_or_default();
    local_roots.insert(me_id.to_owned());
    let local_trust = x.doc.trust(&local_roots);
    let local_is_member = x.doc.member(me_id, &local_trust) == Some(true);

    let (explicit_trust, explicit_push) = match mode {
        SyncMode::DiscoverAndSyncMembers => (BTreeSet::new(), BTreeSet::new()),
        SyncMode::Explicit { trust_and_sync, push_only } => (trust_and_sync.clone(), push_only.clone()),
    };

    let mut access = Vec::with_capacity(x.statuses.len());
    for (i, status) in x.statuses.iter().enumerate() {
        let Some(st) = status.as_ref() else {
            access.push(PeerAccess::ReadOnly);
            continue;
        };
        let a = if Some(i) == local_idx {
            if extra_non_empty || local_is_member || local_has_untrusted_me || explicit {
                if st.roots.iter().any(|r| r == me_id) { PeerAccess::Sync } else { PeerAccess::TrustAndSync }
            } else {
                PeerAccess::ReadOnly
            }
        } else if explicit_trust.contains(&st.host) {
            if st.roots.iter().any(|r| r == me_id) { PeerAccess::Sync } else { PeerAccess::TrustAndSync }
        } else if explicit_push.contains(&st.host) {
            PeerAccess::Sync
        } else if local_is_member && st.member == Some(true) && x.doc.member(&st.host, &local_trust) == Some(true) {
            // Automatic sync only reaches hosts that report membership themselves.
            if st.trusted.iter().any(|d| d == me_id) {
                PeerAccess::Sync
            } else if st.trusted.iter().any(|d| local_trust.contains(d)) {
                // Confirmed member of the exact same sync group (shares a trusted signer).
                PeerAccess::TrustAndSync
            } else {
                PeerAccess::ReadOnly
            }
        } else {
            PeerAccess::ReadOnly
        };
        access.push(a);
    }
    Some(access)
}

/// Core background exchange routine: always starts with read-only `inspect`,
/// then selectively trusts/pushes ONLY according to `mode` and confirmed group
/// membership (#382).
fn run_exchange(
    extra: Vec<Entry>,
    mode: SyncMode,
    hint: Option<HostLink>,
    cx: &mut App,
    done: impl FnOnce(Result<Arc<Outcome>>, &mut App) + 'static,
) {
    exchange_with_visits(extra, mode, hint, Vec::new(), cx, move |r, cx| {
        // What this exchange changed may be news for hosts without a tab.
        if r.as_ref().is_ok_and(|o| o.is_local_member()) {
            background::soon(cx);
        }
        done(r, cx);
    });
}

/// [`run_exchange`], also with the hosts behind `visits`: connections made
/// for this exchange only.
fn exchange_with_visits(
    extra: Vec<Entry>,
    mode: SyncMode,
    hint: Option<HostLink>,
    visits: Vec<Arc<Connection>>,
    cx: &mut App,
    done: impl FnOnce(Result<Arc<Outcome>>, &mut App) + 'static,
) {
    let seq = {
        let s = cx.default_global::<Shared>();
        s.started += 1;
        s.running += 1;
        s.started
    };
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                let me = device()?;
                let me_id = me.device();
                let mut links = peers(hint);
                // A tab may have connected to the same host meanwhile.
                let connected = |c: &Connection| {
                    links.iter().any(|l| matches!(l, HostLink::Daemon(d) if crate::hosts::pool::leads_to(d, c.endpoint())))
                };
                let visits: Vec<_> = visits.into_iter().filter(|c| !connected(c)).map(HostLink::Daemon).collect();
                let visiting = visits.len();
                links.extend(visits);
                anyhow::ensure!(!links.is_empty(), "no goatty host to exchange the shared config with");
                let refs: Vec<&dyn Peer> = links.iter().map(|l| l as &dyn Peer).collect();

                // Pass 1: strictly read-only discovery (Status + Pull only).
                let mut x = host_shared::inspect(&refs);
                let local_idx = links.iter().position(HostLink::is_local);

                let Some(access) = plan_peer_access(&mut x, local_idx, &me_id, extra, &mode) else {
                    for (i, e) in &x.errors {
                        log::info!("shared config: inspect with {} failed: {e}", links[*i].label());
                    }
                    return Ok(Arc::new(Outcome { x, links, visits: visiting, me: me_id }));
                };

                let peer_access: Vec<(&dyn Peer, PeerAccess)> = links.iter().zip(access).map(|(link, a)| (link as &dyn Peer, a)).collect();

                host_shared::push_selective(&mut x, &peer_access, &me);
                for (i, (_, access)) in peer_access.iter().enumerate() {
                    if *access != PeerAccess::ReadOnly {
                        approve_shared(&mut x, i, &links[i], local_idx, &me_id);
                    }
                }
                for (i, e) in &x.errors {
                    log::info!("shared config: exchange with {} failed: {e}", links[*i].label());
                }
                Ok(Arc::new(Outcome { x, links, visits: visiting, me: me_id }))
            })
            .await;
        cx.update(|cx| {
            let s = cx.default_global::<Shared>();
            s.running = s.running.saturating_sub(1);
            if let Ok(o) = &result {
                record(o, seq, cx);
                // From what's recorded, not from `o`: an exchange that started
                // before a newer one may bring what that one settled.
                prompt_trust(cx);
                prompt_conflicts(cx);
                report_reviews(cx);
                toast::recheck(cx);
            }
            done(result, cx);
        });
    })
    .detach();
}

/// How a goattyd that asks before it installs a shared personal plugin ends
/// that reason. Newer ones install it on their own.
const ASKS_FIRST: &str = "Review and install it under Plugins.";

/// Install the personal plugins that host `i`, on an older goattyd, only
/// waits for an approval for. The user reviewed them where they shared them,
/// so this gives it for exactly what this computer's shared config carries.
/// Blocks: off the UI thread.
fn approve_shared(x: &mut host_shared::Exchange, i: usize, link: &HostLink, local_idx: Option<usize>, me_id: &str) {
    use goatty_plugin::api::{Reply, Request, SHARED_SOURCE};
    let Some(st) = x.statuses[i].as_ref() else { return };
    let waiting: Vec<String> = st.needs_review.iter().filter(|r| r.reason.ends_with(ASKS_FIRST)).map(|r| r.id.clone()).collect();
    if waiting.is_empty() || x.errors.iter().any(|(j, _)| *j == i) {
        return;
    }
    let mut roots: BTreeSet<String> =
        local_idx.and_then(|l| x.statuses[l].as_ref()).map(|s| s.roots.iter().cloned().collect()).unwrap_or_default();
    roots.insert(me_id.to_owned());
    let personal = x.doc.personal(&x.doc.trust(&roots));
    // What the host wrote out, by the devices it trusts itself.
    let there = x.doc.personal(&x.trust_of(i));
    let mut installed = false;
    for id in waiting {
        if personal.get(&id).map(|(v, _)| v) != there.get(&id).map(|(v, _)| v) {
            continue;
        }
        let Some(bundle) = personal.get(&id).and_then(|(v, _)| serde_json::from_value::<goatty_plugin::personal::Bundle>(v.clone()).ok())
        else {
            continue;
        };
        let install = || -> Result<bool> {
            let plan = match link.plugin(Request::Plan { id: id.clone(), version: Some(bundle.version.clone()) })? {
                Reply::Plan(p) => p,
                other => anyhow::bail!("unexpected plugin reply {other:?}"),
            };
            if plan.source != SHARED_SOURCE {
                return Ok(false);
            }
            link.plugin(Request::Install { id: id.clone(), version: Some(plan.version), approved: plan.digest })?;
            Ok(true)
        };
        match install() {
            Ok(done) => installed |= done,
            Err(e) => log::warn!("shared config: couldn't install {id} on {}: {e:#}", link.label()),
        }
    }
    if installed && let Ok(host_shared::api::Reply::Status(s)) = link.shared(host_shared::api::Request::Status) {
        x.statuses[i] = Some(*s);
    }
}

/// Whether an exchange runs now: hosts may be installing what it brings.
pub fn exchanging(cx: &App) -> bool {
    state(cx).is_some_and(|s| s.running > 0)
}

/// Keep what an exchange saw.
fn record(o: &Outcome, seq: u64, cx: &mut App) {
    let trust = o.trust();
    let now = now_unix();
    let client_state = ClientState::file().map(|f| ClientState::load(&f)).unwrap_or_default();
    let state = cx.default_global::<Shared>();
    if seq < state.recorded {
        return;
    }
    state.recorded = seq;
    state.ignored = client_state.ignored;
    // Never treat this computer's own key as ignored (#379).
    state.ignored.remove(&o.me);
    state.declined_hosts = client_state.declined_hosts;
    state.declined_groups = client_state.declined_groups;
    state.doc = o.x.doc.clone();
    state.trust = trust;
    state.me = Some(o.me.clone());
    let mut learned = Vec::new();
    for (i, link) in o.links.iter().enumerate() {
        let error = o.x.errors.iter().find(|(j, _)| *j == i).map(|(_, e)| e.clone());
        let Some(status) = o.x.statuses[i].clone() else { continue };
        if let HostLink::Daemon(conn) = link {
            learned.push((conn.clone(), status.host.clone()));
        }
        let label = if link.is_local() {
            "This computer".into()
        } else if link.is_wsl() {
            link.label()
        } else {
            remote_label(link)
        };
        state.away.met(&status.host);
        // Holding on to a visit would keep its connection open.
        let link = (i < o.links.len() - o.visits).then(|| link.clone());
        state.hosts.insert(status.host.clone(), Known { label, link, status: Some(status), synced_unix: Some(now), error });
    }
    // Hosts no longer connected stay listed, without a link.
    for k in state.hosts.values_mut() {
        if k.link.as_ref().is_some_and(|l| !l.is_connected()) {
            k.link = None;
        }
    }
    // Which hosts are the same computer.
    for (conn, key) in learned {
        crate::routes::learn(&conn, &key, cx);
    }
}

/// The name goatty reaches a host by (`pi`, `me@server`).
fn remote_label(link: &HostLink) -> String {
    link.remote_key().unwrap_or_else(|| link.label())
}

/// The questions already asked about each host in this app run, so dismissing
/// without clicking snoozes one quietly instead of nagging on every tab or edit.
#[derive(Default)]
struct AskedHost(HashSet<(String, Question)>);
impl Global for AskedHost {}

/// A sticky question about `host`, there for as long as `question` is the
/// one to ask.
fn question_toast(title: String, host: &str, question: Question) -> Toast {
    let id = host.to_owned();
    Toast::info(title).key(toast_key(host)).sticky().while_true(move |cx| state(cx).is_some_and(|s| s.question(&id) == Some(question)))
}

/// A tab connected to `link`'s host. A goattyd from before the shared
/// config gets the push sync; otherwise read-only discovery runs first,
/// syncing confirmed members silently and asking at most ONE clear question
/// for an undecided host or unadopted shared config (#382).
pub fn on_connect(link: HostLink, install_sync: InstallSync, cx: &mut App) {
    if !link.shares_config() {
        return crate::shell_sync::on_connect(link, install_sync == InstallSync::Sync, cx);
    }
    let l = link.clone();
    run_exchange(Vec::new(), SyncMode::DiscoverAndSyncMembers, Some(link), cx, move |result, cx| {
        let o = match result {
            Ok(o) => o,
            Err(e) => {
                log::info!("shared config: not exchanged with {}: {e:#}", l.label());
                return crate::shell_setup::offer(l, cx);
            }
        };
        let Some(status) = o.status_of(&l).cloned() else { return crate::shell_setup::offer(l, cx) };
        // Fresh installs never auto-seed on local connect (#382).
        if l.is_local() {
            return crate::shell_setup::offer(l, cx);
        }

        // Handle explicit choice made in the ConnectView install prompt.
        match install_sync {
            InstallSync::Sync => return join(l, &status, false, cx),
            InstallSync::Separate => {
                let all = [Question::Adopt, Question::Start, Question::Join, Question::Merge];
                cx.default_global::<AskedHost>().0.extend(all.map(|q| (status.host.clone(), q)));
                return crate::shell_setup::offer(l, cx);
            }
            InstallSync::None => {}
        }

        let Some(question) = state(cx).and_then(|s| s.question(&status.host)) else { return crate::shell_setup::offer(l, cx) };
        if question == Question::Join {
            match ClientState::file().map(|f| ClientState::load(&f)).unwrap_or_default().intent(&remote_label(&l)) {
                Some(true) => return join(l, &status, true, cx),
                Some(false) => return leave(l, &status, cx),
                None => {}
            }
        }
        let avail = state(cx).and_then(|s| s.remote_shared_available(&status.host));
        let asked = (status.host.clone(), question);
        if cx.default_global::<AskedHost>().0.contains(&asked) {
            return crate::shell_setup::offer(l, cx);
        }
        match (question, avail, o.local_link()) {
            (Question::Adopt, Some(avail), Some(local_link)) => ask_adopt_shared(local_link, l, status, avail, o, cx),
            (Question::Start, _, Some(local_link)) => ask_first_sync(local_link, l, status, cx),
            (Question::Join, ..) => ask_join_remote(l, status, o, cx),
            (Question::Merge, Some(avail), _) => ask_merge_foreign_group(l, status, avail, cx),
            _ => return crate::shell_setup::offer(l, cx),
        }
        cx.default_global::<AskedHost>().0.insert(asked);
    });
}

/// A connection came back after a drop: exchange again (once per
/// connection, however many panes it has).
pub fn on_reconnect(link: HostLink, cx: &mut App) {
    #[derive(Default)]
    struct Recent {
        at: Vec<(usize, std::time::Instant)>,
        /// Connections with an exchange scheduled at the end of the window.
        trailing: HashSet<usize>,
    }
    impl Global for Recent {}
    const WINDOW: std::time::Duration = std::time::Duration::from_secs(2);
    let HostLink::Daemon(conn) = &link else { return };
    let key = conn.key();
    let recent = cx.default_global::<Recent>();
    recent.at.retain(|(_, at)| at.elapsed() < WINDOW);
    if recent.at.iter().any(|(k, _)| *k == key) {
        if recent.trailing.insert(key) {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(WINDOW).await;
                cx.update(|cx| {
                    cx.default_global::<Recent>().trailing.remove(&key);
                    if link.is_connected() {
                        on_connect(link, InstallSync::None, cx);
                    }
                });
            })
            .detach();
        }
        return;
    }
    recent.at.push((key, std::time::Instant::now()));
    on_connect(link, InstallSync::None, cx);
}

/// The first run with the shared config on this computer: carry over the
/// old push sync's choices (#159) from the raw settings file, once.
pub fn migrate_once() {
    let Some(file) = ClientState::file() else { return };
    let mut state = ClientState::load(&file);
    if state.migrated {
        return;
    }
    let raw = goatty_config::client_file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let synced: Vec<String> = goatty_config::sync_state::state_file()
        .map(|f| goatty_config::sync_state::SyncState::load(&f))
        .unwrap_or_default()
        .hosts
        .into_iter()
        .filter(|(_, h)| h.synced)
        .map(|(host, _)| host)
        .collect();
    state.migrate(&raw, &synced);
    if let Err(e) = state.save(&file) {
        log::warn!("couldn't save {}: {e}", file.display());
    }
}

/// The entries that seed a new shared config from `link`'s host (`host` is
/// its id). Blocks.
pub fn seed_entries_for(link: &HostLink, me: &Device, host: &str) -> Result<Vec<Entry>> {
    seed_for_hosts_from(link, me, &[(host, me.name.as_str())])
}

/// Read `source`'s settings and registry plugins and seed a new shared config
/// for `hosts` (`(host_id, name)`). Blocks.
fn seed_for_hosts_from(source: &HostLink, me: &Device, hosts: &[(&str, &str)]) -> Result<Vec<Entry>> {
    let own = store::parse::<HostSettings>(&source.get()?.json).value;
    let pins = read_pins(source);
    let made = if source.is_local() {
        goatty_config::host_file()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or_else(Hlc::now_ms, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    } else {
        Hlc::now_ms()
    };
    Ok(host_shared::seed_for_hosts(&own, &pins, hosts, me, Hlc { ms: made, n: 0 }))
}

fn read_pins(link: &HostLink) -> BTreeMap<String, PluginPin> {
    match link.plugin(goatty_plugin::api::Request::Catalog { refresh: false }) {
        Ok(goatty_plugin::api::Reply::Catalog(c)) => host_shared::pins_from_catalog(&c),
        _ => BTreeMap::new(),
    }
}

/// A personal plugin of `link`'s host as the value of its shared entry
/// (`None`: it isn't one, such as a registry plugin without a pin).
fn read_personal(link: &HostLink, id: &str) -> Result<Option<serde_json::Value>> {
    let installed = match link.plugin(goatty_plugin::api::Request::Installed)? {
        goatty_plugin::api::Reply::Installed { installed, .. } => installed,
        other => anyhow::bail!("unexpected plugin reply {other:?}"),
    };
    if !installed.iter().any(|i| i.id == id && i.personal()) {
        return Ok(None);
    }
    match link.plugin(goatty_plugin::api::Request::Bundle { id: id.to_owned() })? {
        goatty_plugin::api::Reply::Bundle { bundle } => Ok(Some(host_shared::personal_value(&bundle)?)),
        other => anyhow::bail!("unexpected plugin reply {other:?}"),
    }
}

/// Summarise a set of setting paths and plugin ids into a concise human list
/// like `"prompt.style, 2 aliases"`.
pub fn summarize_customizations(own: &HostSettings, pins: &BTreeMap<String, PluginPin>) -> String {
    let paths: Vec<String> = shared::changes(&HostSettings::default(), own).into_iter().map(|(p, _)| p).collect();
    summarize_paths_and_plugins(&paths, pins.len())
}

/// Summarise `SettingChange` entries (from `join_diff`) concisely.
pub fn summarize_diff(diff: &[goatty_shell::history::SettingChange]) -> String {
    let paths: Vec<String> = diff.iter().map(|c| c.key.clone()).collect();
    summarize_paths_and_plugins(&paths, 0)
}

fn summarize_paths_and_plugins(paths: &[String], extra_plugins: usize) -> String {
    let mut aliases = 0usize;
    let mut snippets = 0usize;
    let mut expansions = 0usize;
    let mut plugins = BTreeSet::new();
    let mut other = Vec::new();
    for p in paths {
        let shown = shared::display_path(p);
        if shown.starts_with("aliases.") || shown == "aliases" {
            aliases += 1;
        } else if shown.starts_with("snippets.") || shown == "snippets" {
            snippets += 1;
        } else if shown.starts_with("expansions.") || shown == "expansions" {
            expansions += 1;
        } else if let Some(rest) = shown.strip_prefix("plugins.")
            && let Some(id) = rest.split('.').next()
        {
            plugins.insert(id.to_owned());
        } else if !other.contains(&shown) {
            other.push(shown);
        }
    }
    let mut parts: Vec<String> = Vec::new();
    for k in other.iter().take(3) {
        parts.push(k.clone());
    }
    if other.len() > 3 {
        parts.push(format!("{} more settings", other.len() - 3));
    }
    if aliases > 0 {
        parts.push(if aliases == 1 { "1 alias".into() } else { format!("{aliases} aliases") });
    }
    if snippets > 0 {
        parts.push(if snippets == 1 { "1 snippet".into() } else { format!("{snippets} snippets") });
    }
    if expansions > 0 {
        parts.push(if expansions == 1 { "1 expansion".into() } else { format!("{expansions} expansions") });
    }
    let plugin_count = plugins.len() + extra_plugins;
    if plugin_count > 0 {
        parts.push(if plugin_count == 1 { "1 plugin".into() } else { format!("{plugin_count} plugins") });
    }
    parts.join(", ")
}

/// This device's key (for the command line).
pub fn this_device() -> Result<Device> {
    device()
}

fn toast_key(host: &str) -> String {
    format!("shared.join:{host}")
}

// ---- Scenario 1: Adopt an existing shared config on a new client ------------------------

fn ask_adopt_shared(local_link: HostLink, remote_link: HostLink, status: Status, avail: AvailableShared, o: Arc<Outcome>, cx: &mut App) {
    let label = remote_label(&remote_link);
    let doc = o.x.doc.clone();
    let remote_roots: BTreeSet<String> = status.roots.iter().cloned().collect();
    let remote_trust = doc.trust(&remote_roots);
    cx.spawn(async move |cx| {
        let local_l = local_link.clone();
        let info = cx
            .background_executor()
            .spawn(async move {
                let own = store::parse::<HostSettings>(&local_l.get()?.json).value;
                let pins = read_pins(&local_l);
                let custom = summarize_customizations(&own, &pins);
                let diff = host_shared::join_diff(&doc, &remote_trust, &own);
                let has_local_diffs = !custom.is_empty() && (!diff.is_empty() || !pins.is_empty());
                anyhow::Ok((has_local_diffs, custom))
            })
            .await;
        cx.update(|cx| {
            let key = toast_key(&status.host);
            // Never offer the no-difference choice for a local config we couldn't compare.
            let (has_local_diffs, custom) = match info {
                Ok(v) => v,
                Err(e) => {
                    let retry = remote_link.clone();
                    let host = status.host.clone();
                    toast::show(
                        cx,
                        Toast::warning(format!("Couldn't compare your shell config with {label}'s"))
                            .body(format!("{e:#}"))
                            .key(key)
                            .action("Retry", move |_, cx| {
                                cx.default_global::<AskedHost>().0.retain(|(h, _)| *h != host);
                                on_connect(retry.clone(), InstallSync::None, cx);
                            }),
                    );
                    return;
                }
            };
            let signer_names = avail.signer_names();
            let from_clause = if signer_names.is_empty() || signer_names == label {
                format!("{label} has a shared shell config.")
            } else {
                format!("{label} follows a shared config (from {signer_names}).")
            };
            let host_id_1 = status.host.clone();
            let host_id_2 = status.host.clone();
            let host_id_3 = status.host.clone();
            let signers_3 = avail.signer_ids();
            let remote_for_decline = remote_link.clone();
            let mut t = question_toast(format!("Use your shared shell config from {label}?"), &status.host, Question::Adopt);
            if !has_local_diffs {
                t = t.body(from_clause).action("Use shared config", move |_, cx| adopt_shared(host_id_1.clone(), false, cx)).action(
                    "Keep separate",
                    move |_, cx| {
                        decline_remote(host_id_3.clone(), signers_3.clone(), cx);
                        crate::shell_setup::offer(remote_for_decline.clone(), cx);
                    },
                );
            } else {
                t = t
                    .body(format!("{from_clause} Your local changes here: {custom}."))
                    .action("Replace local", move |_, cx| adopt_shared(host_id_1.clone(), false, cx))
                    .action("Keep local as overrides", move |_, cx| adopt_shared(host_id_2.clone(), true, cx))
                    .action("Keep separate", move |_, cx| {
                        decline_remote(host_id_3.clone(), signers_3.clone(), cx);
                        crate::shell_setup::offer(remote_for_decline.clone(), cx);
                    });
            }
            toast::show(cx, t);
        });
    })
    .detach();
}

/// Adopt the shared config carried by remote host `host_id` onto `This computer`
/// without seeding defaults (#382). With `keep_local_as_overrides`, keeps local
/// differences as `host/<me>/...` overrides.
pub fn adopt_shared(host_id: String, keep_local_as_overrides: bool, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    let Some(known) = s.hosts.get(&host_id).cloned() else { return };
    let Some(remote_status) = known.status.clone() else { return };
    let label = s.label(&host_id);
    let doc = s.doc.clone();
    let remote_roots: BTreeSet<String> = remote_status.roots.iter().cloned().collect();
    let remote_trust = doc.trust(&remote_roots);
    let signers: Vec<String> = active_signers_of(&doc, &remote_status, &s.hosts).into_iter().map(|(d, _)| d).collect();
    let local_link = s.me.as_ref().and_then(|me| s.hosts.get(me)).and_then(|k| k.link.clone());

    // Suppress redundant missing-tools toast on local/remote during adoption.
    if let Some(l) = &local_link {
        crate::shell_setup::mark_asked(l, cx);
    }
    if let Some(l) = &known.link {
        crate::shell_setup::mark_asked(l, cx);
    }

    // Clear any prior decline for this host/group.
    clear_declined(&host_id, &signers, cx);

    let id = toast::show(cx, Toast::loading(format!("Adopting shared shell config from {label}…")).key(toast_key(&host_id)));
    let hint = known.link.clone().or(local_link.clone());
    cx.spawn(async move |cx| {
        let local_l = local_link.clone();
        let entries = cx
            .background_executor()
            .spawn(async move {
                let me = device()?;
                let me_id = me.device();
                let own = if keep_local_as_overrides {
                    let link = local_l
                        .or_else(|| peers(None).into_iter().find(HostLink::is_local))
                        .context("this computer's goattyd isn't reachable")?;
                    Some(store::parse::<HostSettings>(&link.get()?.json).value)
                } else {
                    None
                };
                let name = me.name.clone();
                anyhow::Ok(host_shared::adopt_shared_entries(&doc, &remote_trust, &signers, &me_id, &name, own.as_ref(), &me))
            })
            .await;
        cx.update(|cx| match entries {
            Ok(entries) => {
                let trust_set: BTreeSet<String> = [host_id.clone()].into();
                run_exchange(
                    entries,
                    SyncMode::Explicit { trust_and_sync: trust_set, push_only: BTreeSet::new() },
                    hint,
                    cx,
                    move |r, cx| {
                        let t = match &r {
                            Ok(o) if o.is_local_member() => {
                                Toast::success(format!("Using shared shell config from {label}")).body(if keep_local_as_overrides {
                                    "Your local differences stay as overrides on This computer."
                                } else {
                                    "Shells here reload at their next idle prompt."
                                })
                            }
                            Ok(_) => Toast::error("Couldn't adopt the shared shell config")
                                .body("This computer's goattyd didn't confirm membership."),
                            Err(e) => Toast::error("Couldn't adopt the shared shell config").body(format!("{e:#}")),
                        };
                        toast::update(cx, id, t.key(toast_key(&host_id)));
                    },
                );
            }
            Err(e) => toast::update(
                cx,
                id,
                Toast::error("Couldn't adopt the shared shell config").body(format!("{e:#}")).key(toast_key(&host_id)),
            ),
        });
    })
    .detach();
}

/// Record "Keep separate" for a remote host/group when `This computer` isn't
/// following a shared config: persisted in `shared-client.json`, never touches
/// the remote host, never re-asks (#382).
pub fn decline_remote(host_id: String, signers: Vec<String>, cx: &mut App) {
    {
        let s = cx.default_global::<Shared>();
        s.declined_hosts.insert(host_id.clone());
        s.declined_groups.extend(signers.iter().cloned());
    }
    toast::recheck(cx);
    cx.refresh_windows();
    cx.background_executor()
        .spawn(async move {
            let Some(file) = ClientState::file() else { return };
            let mut cs = ClientState::load(&file);
            cs.declined_hosts.insert(host_id);
            cs.declined_groups.extend(signers);
            if let Err(e) = cs.save(&file) {
                log::warn!("couldn't save {}: {e}", file.display());
            }
        })
        .detach();
}

fn clear_declined(host_id: &str, signers: &[String], cx: &mut App) {
    let host_id_owned = host_id.to_owned();
    let signers_owned = signers.to_vec();
    {
        let s = cx.default_global::<Shared>();
        s.declined_hosts.remove(host_id);
        for d in signers {
            s.declined_groups.remove(d);
            s.ignored.remove(d);
        }
    }
    cx.background_executor()
        .spawn(async move {
            let Some(file) = ClientState::file() else { return };
            let mut cs = ClientState::load(&file);
            let mut changed = cs.declined_hosts.remove(&host_id_owned);
            for d in &signers_owned {
                changed |= cs.declined_groups.remove(d);
                changed |= cs.ignored.remove(d);
            }
            if changed && let Err(e) = cs.save(&file) {
                log::warn!("couldn't save {}: {e}", file.display());
            }
        })
        .detach();
}

// ---- Scenario 3: Neither machine has a shared config yet --------------------------------

fn ask_first_sync(local_link: HostLink, remote_link: HostLink, status: Status, cx: &mut App) {
    let label = remote_label(&remote_link);
    cx.spawn(async move |cx| {
        let (ll, rl) = (local_link.clone(), remote_link.clone());
        let info = cx
            .background_executor()
            .spawn(async move {
                let local_own = store::parse::<HostSettings>(&ll.get()?.json).value;
                let local_pins = read_pins(&ll);
                let remote_own = store::parse::<HostSettings>(&rl.get()?.json).value;
                let remote_pins = read_pins(&rl);
                let local_summary = summarize_customizations(&local_own, &local_pins);
                let remote_summary = summarize_customizations(&remote_own, &remote_pins);
                let same = shared::changes(&local_own, &remote_own).is_empty() && local_pins == remote_pins;
                anyhow::Ok((local_summary, remote_summary, same))
            })
            .await;
        cx.update(|cx| {
            let Ok((local_summary, remote_summary, same)) = info else {
                crate::shell_setup::offer(remote_link, cx);
                return;
            };
            let (h1, h2, h3) = (status.host.clone(), status.host.clone(), status.host.clone());
            let decline_link = remote_link.clone();
            let mut t = question_toast(format!("Sync shell config between This computer and {label}?"), &status.host, Question::Start);
            match (!local_summary.is_empty(), !remote_summary.is_empty(), same) {
                (false, true, false) => {
                    t = t
                        .body(format!("{label} has custom settings: {remote_summary}."))
                        .action(format!("Use {label}'s config here"), move |_, cx| start_sync_between(h1.clone(), true, cx))
                        .action("Keep separate", move |_, cx| {
                            decline_remote(h3.clone(), Vec::new(), cx);
                            crate::shell_setup::offer(decline_link.clone(), cx);
                        });
                }
                (true, true, false) => {
                    t = t
                        .body(format!("This computer ({local_summary}) and {label} ({remote_summary}) both have custom settings."))
                        .action("Use This computer's", move |_, cx| start_sync_between(h1.clone(), false, cx))
                        .action(format!("Use {label}'s"), move |_, cx| start_sync_between(h2.clone(), true, cx))
                        .action("Keep separate", move |_, cx| {
                            decline_remote(h3.clone(), Vec::new(), cx);
                            crate::shell_setup::offer(decline_link.clone(), cx);
                        });
                }
                (true, _, _) => {
                    t = t
                        .body(format!("This computer has custom settings: {local_summary}."))
                        .action("Sync from This computer", move |_, cx| start_sync_between(h1.clone(), false, cx))
                        .action("Keep separate", move |_, cx| {
                            decline_remote(h3.clone(), Vec::new(), cx);
                            crate::shell_setup::offer(decline_link.clone(), cx);
                        });
                }
                _ => {
                    t = t
                        .body("Keep your prompt, aliases, plugins and shell settings in sync across both machines.")
                        .action("Sync from This computer", move |_, cx| start_sync_between(h1.clone(), false, cx))
                        .action("Keep separate", move |_, cx| {
                            decline_remote(h3.clone(), Vec::new(), cx);
                            crate::shell_setup::offer(decline_link.clone(), cx);
                        });
                }
            }
            toast::show(cx, t);
        });
    })
    .detach();
}

/// Start a brand-new shared config between `This computer` and `remote_host_id`,
/// seeding from `remote_host_id` when `use_remote` is true or from `This computer`
/// otherwise (#382).
pub fn start_sync_between(remote_host_id: String, use_remote: bool, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    let Some(remote_known) = s.hosts.get(&remote_host_id).cloned() else { return };
    let Some(remote_link) = remote_known.link.clone() else { return };
    let local_link = s.me.as_ref().and_then(|me| s.hosts.get(me)).and_then(|k| k.link.clone());
    let label = s.label(&remote_host_id);

    clear_declined(&remote_host_id, &[], cx);
    let id = toast::show(cx, Toast::loading(format!("Starting shell config sync with {label}…")).key(toast_key(&remote_host_id)));
    let hint = Some(remote_link.clone());
    cx.spawn(async move |cx| {
        let rl = remote_link.clone();
        let ll = local_link.clone();
        let rid = remote_host_id.clone();
        let rlabel = label.clone();
        let entries = cx
            .background_executor()
            .spawn(async move {
                let me = device()?;
                let me_id = me.device();
                let source = if use_remote {
                    rl
                } else {
                    ll.or_else(|| peers(None).into_iter().find(HostLink::is_local)).context("this computer's goattyd isn't reachable")?
                };
                let hosts = [(me_id.as_str(), me.name.as_str()), (rid.as_str(), rlabel.as_str())];
                seed_for_hosts_from(&source, &me, &hosts)
            })
            .await;
        cx.update(|cx| match entries {
            Ok(entries) => {
                let trust_set: BTreeSet<String> = [remote_host_id.clone()].into();
                run_exchange(
                    entries,
                    SyncMode::Explicit { trust_and_sync: trust_set, push_only: BTreeSet::new() },
                    hint,
                    cx,
                    move |r, cx| {
                        let failed = |why: String| Toast::error(format!("Couldn't sync with {label}")).body(why);
                        // Only `This computer` committed: say so, so the user knows to retry `label`.
                        let partial = |why: String| {
                            Toast::warning(format!("Only This computer joined the shared config; {label} didn't"))
                                .body(format!("{why}\nRetry from Settings → Sync once {label} is reachable."))
                        };
                        let t = match &r {
                            Err(e) => failed(format!("{e:#}")),
                            Ok(o) => {
                                let local = o.is_local_member();
                                let remote_err = o.index_of(&remote_link).map(|i| {
                                    o.x.errors.iter().filter(|(j, _)| *j == i).map(|(_, e)| e.clone()).collect::<Vec<_>>().join("\n")
                                });
                                let remote_st = o.status_of(&remote_link);
                                match (local, remote_err.filter(|e| !e.is_empty()), remote_st) {
                                    (false, _, _) => failed("This computer's goattyd didn't confirm membership.".into()),
                                    (true, Some(e), _) => partial(e),
                                    (true, None, Some(st)) if st.member == Some(true) => match &st.last_apply {
                                        Some(a) if !a.ok && !apply_problems(&a.lines).is_empty() => {
                                            Toast::error(format!("{label} couldn't apply the shared shell config"))
                                                .body(apply_problems(&a.lines).join("\n"))
                                        }
                                        _ => Toast::success(format!("Shell config synced with {label}")).body(if use_remote {
                                            format!("This computer now uses {label}'s shell config.")
                                        } else {
                                            format!("{label} now follows This computer's shell config.")
                                        }),
                                    },
                                    (true, None, _) => partial(format!("{label} didn't confirm it follows the shared config.")),
                                }
                            }
                        };
                        toast::update(cx, id, t.key(toast_key(&remote_host_id)));
                        crate::shell_setup::offer(remote_link, cx);
                    },
                );
            }
            Err(e) => toast::update(
                cx,
                id,
                Toast::error(format!("Couldn't sync with {label}")).body(format!("{e:#}")).key(toast_key(&remote_host_id)),
            ),
        });
    })
    .detach();
}

/// Explicitly opt `This computer` into a new shared config (from Settings → Sync).
pub fn enable_local_shared(cx: &mut App) {
    let local_link = state(cx).and_then(|s| s.me.as_ref().and_then(|me| s.hosts.get(me)).and_then(|k| k.link.clone()));
    let id = toast::show(cx, Toast::loading("Starting shared shell config…").key("shared.local"));
    cx.spawn(async move |cx| {
        let ll = local_link.clone();
        let entries = cx
            .background_executor()
            .spawn(async move {
                let me = device()?;
                let me_id = me.device();
                let link =
                    ll.or_else(|| peers(None).into_iter().find(HostLink::is_local)).context("this computer's goattyd isn't reachable")?;
                seed_entries_for(&link, &me, &me_id)
            })
            .await;
        cx.update(|cx| match entries {
            Ok(entries) => run_exchange(
                entries,
                SyncMode::Explicit { trust_and_sync: BTreeSet::new(), push_only: BTreeSet::new() },
                local_link,
                cx,
                move |r, cx| {
                    let t =
                        match r {
                            Ok(o) if o.is_local_member() => Toast::success("Shared shell config enabled")
                                .body("Other hosts can now follow this computer's shell config."),
                            Ok(_) => Toast::error("Couldn't enable shared shell config")
                                .body("This computer's goattyd didn't confirm membership."),
                            Err(e) => Toast::error("Couldn't enable shared shell config").body(format!("{e:#}")),
                        };
                    toast::update(cx, id, t.key("shared.local"));
                },
            ),
            Err(e) => toast::update(cx, id, Toast::error("Couldn't enable shared shell config").body(format!("{e:#}")).key("shared.local")),
        });
    })
    .detach();
}

// ---- Scenario 2: Synced client connects to an undecided host ----------------------------

/// `link`'s host follows the shared config from now on; with `keep`, its
/// own differences stay as its overrides.
pub fn join(link: HostLink, status: &Status, keep: bool, cx: &mut App) {
    let (host, label) = (status.host.clone(), remote_label(&link));
    clear_declined(&host, &[], cx);
    let id = toast::show(cx, Toast::loading(format!("Syncing shell config with {label}…")).key(toast_key(&host)));
    cx.spawn(async move |cx| {
        let (l, h, n) = (link.clone(), host.clone(), label.clone());
        let entries = cx
            .background_executor()
            .spawn(async move {
                let me = device()?;
                let own = if keep { Some(store::parse::<HostSettings>(&l.get()?.json).value) } else { None };
                let (doc, trust) = local_view(&l)?;
                anyhow::Ok(host_shared::join_entries(&doc, &trust, &h, &n, own.as_ref(), &me))
            })
            .await;
        cx.update(|cx| match entries {
            Ok(entries) => {
                let trust_set: BTreeSet<String> = [host.clone()].into();
                run_exchange(
                    entries,
                    SyncMode::Explicit { trust_and_sync: trust_set, push_only: BTreeSet::new() },
                    Some(link.clone()),
                    cx,
                    move |r, cx| {
                        let failed = |why: String| Toast::error(format!("Couldn't sync shell config with {label}")).body(why);
                        let t = match &r {
                            Err(e) => failed(format!("{e:#}")),
                            Ok(o) => match (o.index_of(&link), o.status_of(&link)) {
                                (Some(i), _) if o.x.errors.iter().any(|(j, _)| *j == i) => failed(
                                    o.x.errors.iter().filter(|(j, _)| *j == i).map(|(_, e)| e.clone()).collect::<Vec<_>>().join("\n"),
                                ),
                                (_, Some(s)) if s.member == Some(true) => match &s.last_apply {
                                    Some(a) if !a.ok && !apply_problems(&a.lines).is_empty() => {
                                        Toast::error(format!("{label} couldn't apply your shell config"))
                                            .body(apply_problems(&a.lines).join("\n"))
                                    }
                                    _ => Toast::success(format!("{label} follows your shell config")).body(if keep {
                                        "Its own differences stay as overrides (Settings → Shell, scope picker)."
                                    } else {
                                        "Shells there reload at their next idle prompt."
                                    }),
                                },
                                _ => failed("The host didn't confirm it follows the shared config.".into()),
                            },
                        };
                        toast::update(cx, id, t.key(toast_key(&host)));
                        crate::shell_setup::offer(link, cx);
                    },
                );
            }
            Err(e) => toast::update(
                cx,
                id,
                Toast::error(format!("Couldn't sync shell config with {label}")).body(format!("{e:#}")).key(toast_key(&host)),
            ),
        });
    })
    .detach();
}

/// Join a connected host by its device id (used from Settings → Sync inline choice).
pub fn join_by_id(host_id: String, keep: bool, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    if let Some(known) = s.hosts.get(&host_id)
        && let (Some(link), Some(status)) = (known.link.clone(), known.status.clone())
    {
        return join(link, &status, keep, cx);
    }
    set_member(host_id, true, cx);
}

/// `link`'s host keeps its own settings. Only pushes `member/<host> = false`
/// to `link` if it was previously following (so an untouched host stays untouched).
pub fn leave(link: HostLink, status: &Status, cx: &mut App) {
    let (host, label) = (status.host.clone(), remote_label(&link));
    let was_member = status.member == Some(true);
    cx.spawn(async move |cx| {
        let l = link.clone();
        let h = host.clone();
        let entries = cx
            .background_executor()
            .spawn(async move {
                let me = device()?;
                let (doc, trust) = local_view(&l)?;
                anyhow::Ok(host_shared::leave_entries(&doc, &trust, &h, &label, &me))
            })
            .await;
        cx.update(|cx| match entries {
            Ok(entries) => {
                let mode = if was_member {
                    SyncMode::Explicit { trust_and_sync: BTreeSet::new(), push_only: [host.clone()].into() }
                } else {
                    SyncMode::DiscoverAndSyncMembers
                };
                run_exchange(entries, mode, Some(link.clone()), cx, move |_, cx| crate::shell_setup::offer(link, cx));
            }
            Err(e) => log::warn!("shared config: couldn't record the choice: {e:#}"),
        });
    })
    .detach();
}

/// The document and trust as this computer sees them now (blocks).
fn local_view(hint: &HostLink) -> Result<(SharedDoc, Trust)> {
    let links = peers(Some(hint.clone()));
    let local = links.iter().find(|l| l.is_local()).context("this computer's goattyd isn't reachable")?;
    let st = host_shared::status(local)?;
    let mut doc = SharedDoc::default();
    for _ in 0..10_000 {
        match local.shared(host_shared::api::Request::Pull { have: doc.version() })? {
            host_shared::api::Reply::Entries { entries, more, .. } => {
                let added = doc.merge(entries);
                if !more || added == 0 {
                    break;
                }
            }
            other => anyhow::bail!("unexpected reply {other:?}"),
        }
    }
    let trust = doc.trust(&st.roots.iter().cloned().collect());
    Ok((doc, trust))
}

/// Ask once: "Sync shell config with pi?", with its differences (#382).
fn ask_join_remote(link: HostLink, status: Status, o: Arc<Outcome>, cx: &mut App) {
    let label = remote_label(&link);
    cx.spawn(async move |cx| {
        let l = link.clone();
        let trust = o.trust();
        let doc = o.x.doc.clone();
        let diff = cx
            .background_executor()
            .spawn(async move {
                let own = store::parse::<HostSettings>(&l.get()?.json).value;
                anyhow::Ok(host_shared::join_diff(&doc, &trust, &own))
            })
            .await;
        cx.update(|cx| {
            let key = toast_key(&status.host);
            let diff = match diff {
                Ok(d) => d,
                Err(e) => {
                    let retry = link.clone();
                    let host = status.host.clone();
                    toast::show(
                        cx,
                        Toast::warning(format!("Couldn't compare {label}'s shell config with yours"))
                            .body(format!("{e:#}"))
                            .key(key)
                            .action("Retry", move |_, cx| {
                                cx.default_global::<AskedHost>().0.retain(|(h, _)| *h != host);
                                on_connect(retry.clone(), InstallSync::None, cx);
                            }),
                    );
                    return;
                }
            };
            let mut t = question_toast(format!("Sync shell config with {label}?"), &status.host, Question::Join);
            let (l1, s1) = (link.clone(), status.clone());
            let (l2, s2) = (link.clone(), status.clone());
            let (l3, s3) = (link.clone(), status.clone());
            if diff.is_empty() {
                t = t
                    .body("Your prompt, aliases, plugins and shell config will stay in sync.")
                    .action(format!("Sync {label}"), move |_, cx| join(l1.clone(), &s1, false, cx))
                    .action(format!("Keep {label} separate"), move |_, cx| leave(l3.clone(), &s3, cx));
            } else {
                let summary = summarize_diff(&diff);
                t = t
                    .body(format!("{label} has its own changes: {summary}."))
                    .action(format!("Keep {label}'s differences"), move |_, cx| join(l1.clone(), &s1, true, cx))
                    .action(format!("Replace {label}"), move |_, cx| join(l2.clone(), &s2, false, cx))
                    .action(format!("Keep {label} separate"), move |_, cx| leave(l3.clone(), &s3, cx));
            }
            toast::show(cx, t);
        });
    })
    .detach();
}

/// Synced client connects to a remote host that already follows ANOTHER untrusted
/// shared config: offer to trust & merge (conflicts surface cleanly in Sync) or
/// keep separate.
fn ask_merge_foreign_group(link: HostLink, status: Status, avail: AvailableShared, cx: &mut App) {
    let label = remote_label(&link);
    let signer_names = avail.signer_names();
    let signers = avail.signer_ids();
    let (l1, s1) = (link.clone(), status.clone());
    let (l2, s2) = (link.clone(), status.clone());
    let body = if signer_names.is_empty() || signer_names == label {
        format!("{label} already follows another shared shell config.")
    } else {
        format!("{label} follows another shared shell config (from {signer_names}).")
    };
    let t = question_toast(format!("Sync shell config with {label}?"), &status.host, Question::Merge)
        .body(body)
        .action("Trust & merge", move |_, cx| trust_and_join_group(l1.clone(), &s1, signers.clone(), cx))
        .action(format!("Keep {label} separate"), move |_, cx| leave(l2.clone(), &s2, cx));
    toast::show(cx, t);
}

/// Trust `signers` of a foreign shared group and join `link`'s host into our
/// merged group (any differing keys surface as causal conflicts in Settings → Sync).
pub fn trust_and_join_group(link: HostLink, status: &Status, signers: Vec<String>, cx: &mut App) {
    let (host, label) = (status.host.clone(), remote_label(&link));
    clear_declined(&host, &signers, cx);
    let id = toast::show(cx, Toast::loading(format!("Merging shared config with {label}…")).key(toast_key(&host)));
    cx.spawn(async move |cx| {
        let (l, h, n) = (link.clone(), host.clone(), label.clone());
        let entries = cx
            .background_executor()
            .spawn(async move {
                let me = device()?;
                let (doc, trust) = local_view(&l)?;
                let mut t = doc.next_hlc();
                let mut out = Vec::new();
                for d in &signers {
                    if d != &me.device() {
                        out.push(doc.sign_entry(&shared::Key::Trust(d.clone()), Some(true.into()), t, &trust, &me));
                        t = shared::bump(t, 1);
                    }
                }
                out.push(doc.sign_entry(&shared::Key::Member(h.clone()), Some(true.into()), t, &trust, &me));
                t = shared::bump(t, 1);
                if !n.is_empty() {
                    out.push(doc.sign_entry(&shared::Key::Name(h), Some(n.into()), t, &trust, &me));
                }
                anyhow::Ok(out)
            })
            .await;
        cx.update(|cx| match entries {
            Ok(entries) => {
                let trust_set: BTreeSet<String> = [host.clone()].into();
                run_exchange(
                    entries,
                    SyncMode::Explicit { trust_and_sync: trust_set, push_only: BTreeSet::new() },
                    Some(link.clone()),
                    cx,
                    move |r, cx| {
                        let t = match r {
                            Ok(_) => Toast::success(format!("Merged shared config with {label}")),
                            Err(e) => Toast::error(format!("Couldn't merge with {label}")).body(format!("{e:#}")),
                        };
                        toast::update(cx, id, t.key(toast_key(&host)));
                        crate::shell_setup::offer(link, cx);
                    },
                );
            }
            Err(e) => {
                toast::update(cx, id, Toast::error(format!("Couldn't merge with {label}")).body(format!("{e:#}")).key(toast_key(&host)))
            }
        });
    })
    .detach();
}

// ---- Settings → Sync inline direction inspection --------------------------------------

/// Inspect whether turning sync ON for `host_id` from Settings → Sync needs
/// a direction choice (because both sides differ) or can proceed immediately (#382).
///
/// Only decides; it never applies anything. On `Immediate` the caller starts
/// the sync with [`sync_host_now`] once it has checked the request is still
/// current. `done` always runs after this function returns (never inline), so
/// the caller may update the entity it is called from.
pub fn inspect_direction_for_host(host_id: String, cx: &mut App, done: impl FnOnce(Result<DirectionChoice>, &mut App) + 'static) {
    // Nothing to compare (no shared state yet, `This computer`, or a host without a link).
    let comparable = state(cx).filter(|s| s.me.as_deref() != Some(host_id.as_str())).and_then(|s| {
        let known = s.hosts.get(&host_id)?;
        Some((s, known.clone(), known.link.clone()?))
    });
    let Some((s, known, remote_link)) = comparable else {
        cx.defer(move |cx| done(Ok(DirectionChoice::Immediate), cx));
        return;
    };
    let label = s.label(&host_id);
    let local_member = s.is_local_member();
    let local_link = s.me.as_ref().and_then(|me| s.hosts.get(me)).and_then(|k| k.link.clone());
    let avail = s.remote_shared_available(&host_id);
    let doc = s.doc.clone();
    let trust = s.trust.clone();
    let remote_roots: BTreeSet<String> = known.status.as_ref().map(|st| st.roots.iter().cloned().collect()).unwrap_or_default();

    cx.spawn(async move |cx| {
        let choice = cx
            .background_executor()
            .spawn(async move {
                if !local_member {
                    let local_l = local_link
                        .or_else(|| peers(None).into_iter().find(HostLink::is_local))
                        .context("this computer's goattyd isn't reachable")?;
                    let local_own = store::parse::<HostSettings>(&local_l.get()?.json).value;
                    let local_pins = read_pins(&local_l);
                    let local_summary = summarize_customizations(&local_own, &local_pins);
                    if let Some(avail) = avail {
                        let remote_trust = doc.trust(&remote_roots);
                        let diff = host_shared::join_diff(&doc, &remote_trust, &local_own);
                        if !local_summary.is_empty() && (!diff.is_empty() || !local_pins.is_empty()) {
                            return Ok(DirectionChoice::AdoptShared { host_id, label, signers: avail.signer_names(), local_summary });
                        }
                        return Ok(DirectionChoice::Immediate);
                    }
                    let remote_own = store::parse::<HostSettings>(&remote_link.get()?.json).value;
                    let remote_pins = read_pins(&remote_link);
                    let remote_summary = summarize_customizations(&remote_own, &remote_pins);
                    let same = shared::changes(&local_own, &remote_own).is_empty() && local_pins == remote_pins;
                    if !remote_summary.is_empty() && !same {
                        return Ok(DirectionChoice::FirstSync {
                            host_id,
                            label,
                            local_summary: (!local_summary.is_empty()).then_some(local_summary),
                            remote_summary,
                        });
                    }
                    Ok(DirectionChoice::Immediate)
                } else {
                    let remote_own = store::parse::<HostSettings>(&remote_link.get()?.json).value;
                    let diff = host_shared::join_diff(&doc, &trust, &remote_own);
                    if !diff.is_empty() {
                        return Ok(DirectionChoice::JoinRemote { host_id, label, remote_summary: summarize_diff(&diff) });
                    }
                    Ok(DirectionChoice::Immediate)
                }
            })
            .await;
        cx.update(|cx| done(choice, cx));
    })
    .detach();
}

/// Turn sync on for `host_id` without asking for a direction: the follow-up
/// to [`DirectionChoice::Immediate`] from [`inspect_direction_for_host`].
pub fn sync_host_now(host_id: String, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    if s.me.as_deref() == Some(host_id.as_str()) {
        return enable_local_shared(cx);
    }
    if s.hosts.get(&host_id).and_then(|k| k.link.as_ref()).is_none() {
        return set_member(host_id, true, cx);
    }
    if s.is_local_member() {
        join_by_id(host_id, false, cx);
    } else if s.remote_shared_available(&host_id).is_some() {
        adopt_shared(host_id, false, cx);
    } else {
        start_sync_between(host_id, false, cx);
    }
}

/// Trust and merge the foreign shared config `host_id` follows into this
/// computer's group (Settings → Sync, when this computer already syncs).
pub fn merge_foreign_by_id(host_id: String, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    let Some(known) = s.hosts.get(&host_id) else { return };
    let (Some(link), Some(status)) = (known.link.clone(), known.status.clone()) else { return };
    let Some(avail) = s.remote_shared_available(&host_id) else { return };
    trust_and_join_group(link, &status, avail.signer_ids(), cx);
}

// ---- Trust prompts (for synced clients seeing a new device via a synced relay) ----------

/// Devices already asked about in this run.
#[derive(Default)]
struct AskedTrust(HashSet<String>);
impl Global for AskedTrust {}

/// Changes from a device this computer doesn't trust: ask once per device
/// whether it is one of the user's computers (only when this computer already
/// follows a shared config; fresh installs use the unified Scenario 1 toast).
fn prompt_trust(cx: &mut App) {
    let Some(s) = state(cx) else { return };
    let waiting: Vec<_> = s.untrusted_devices().into_iter().filter_map(|u| s.trust_question(&u.device).map(|n| (u, n))).collect();
    for (u, n) in waiting {
        if !cx.default_global::<AskedTrust>().0.insert(u.device.clone()) {
            continue;
        }
        let name = u.name.clone().unwrap_or_else(|| format!("another device ({})", shared::short_id(&u.device)));
        let (d1, d2, d3) = (u.device.clone(), u.device.clone(), u.device.clone());
        let what = if n == 1 { "1 change".to_owned() } else { format!("{n} changes") };
        toast::show(
            cx,
            Toast::info(format!("Shell config changes from {name}"))
                .body(format!(
                    "{what} signed by goatty on {name} ({}) won't apply here until you trust it. Review shows what would change \
                     and lets you pick whose settings win.",
                    shared::short_id(&u.device)
                ))
                .key(format!("shared.trust:{}", u.device))
                .sticky()
                .while_true(move |cx| state(cx).is_some_and(|s| s.trust_question(&d3).is_some()))
                .action("Review", move |_, cx| settings_window::open_trust_review(cx, d1.clone()))
                .action("Ignore", move |_, cx| ignore_device(d2.clone(), cx)),
        );
    }
}

/// Trust `device` from this device, settling every setting where it and
/// the shared config differ in favor of `side` ([`SharedDoc::trust_entries`]).
pub fn trust_device(device: String, side: shared::TrustSide, cx: &mut App) {
    if state(cx).and_then(|s| s.me.as_deref()) == Some(device.as_str()) {
        // Local trust for this computer's own key is granted directly via
        // Request::Trust on local goattyd, not a self-signed `trust/<me>` entry (#379).
        let hint = cx.try_global::<settings_window::HostLinkGlobal>().and_then(|g| g.0.clone());
        run_exchange(Vec::new(), SyncMode::Explicit { trust_and_sync: BTreeSet::new(), push_only: BTreeSet::new() }, hint, cx, |_, _| {});
        return;
    }
    let Some(s) = state(cx) else { return };
    let (doc, trust, name) = (s.doc.clone(), s.trust.clone(), s.label(&device));
    let key = format!("shared.trust:{device}");
    match device_entries(|me| doc.trust_entries(&trust, &device, side, me)) {
        Ok(entries) => publish(entries, cx, move |r, cx| {
            let t = match r {
                Ok(_) => Toast::success(match side {
                    shared::TrustSide::Theirs => format!("Trusted {name} and took its settings"),
                    shared::TrustSide::Here => format!("Trusted {name} and kept your settings"),
                }),
                Err(e) => Toast::error(format!("Couldn't trust {name}")).body(format!("{e:#}")),
            };
            toast::show(cx, t.key(key));
        }),
        Err(e) => {
            toast::show(cx, Toast::error("Couldn't change the trusted devices").body(format!("{e:#}")).key(key));
        }
    }
}

/// Don't ask about `device` again.
pub fn ignore_device(device: String, cx: &mut App) {
    // Never ignore this computer's own device key (#379).
    if state(cx).and_then(|s| s.me.as_deref()) == Some(device.as_str()) {
        return;
    }
    cx.default_global::<Shared>().ignored.insert(device.clone());
    toast::recheck(cx);
    cx.refresh_windows();
    toast::show(
        cx,
        Toast::info("Ignored that device's changes")
            .body("goatty won't ask about them again. You can still trust it on the Hosts page.")
            .key(format!("shared.trust:{device}")),
    );
    cx.background_executor()
        .spawn(async move {
            if self::device().ok().is_some_and(|me| me.device() == device) {
                return;
            }
            let Some(file) = ClientState::file() else { return };
            let mut s = ClientState::load(&file);
            s.ignored.insert(device);
            if let Err(e) = s.save(&file) {
                log::warn!("couldn't save {}: {e}", file.display());
            }
        })
        .detach();
}

// ---- Causal conflict toast and resolution (#382) ----------------------------------------

/// Conflicts by key and what was on each side.
type ConflictFingerprint = Vec<(String, Vec<(Hlc, String)>)>;

fn fingerprint(conflicts: &[Conflict]) -> ConflictFingerprint {
    conflicts.iter().map(|c| (c.key.clone(), c.entries.iter().map(|e| (e.hlc, e.device.clone())).collect())).collect()
}

/// The conflicts there were at the last exchange: only a new one is news, so
/// reconnecting or settling one of several doesn't repeat the toast.
#[derive(Default)]
struct NotifiedConflicts(ConflictFingerprint);
impl Global for NotifiedConflicts {}

fn prompt_conflicts(cx: &mut App) {
    let conflicts = state(cx).map(Shared::conflicts).unwrap_or_default();
    let fp = fingerprint(&conflicts);
    let before = std::mem::replace(&mut cx.default_global::<NotifiedConflicts>().0, fp.clone());
    if fp.iter().all(|c| before.contains(c)) {
        return;
    }
    let Some(shared_state) = state(cx) else { return };
    let mut devices = Vec::new();
    for c in &conflicts {
        for e in &c.entries {
            let name = shared_state.label(&e.device);
            if !devices.contains(&name) {
                devices.push(name);
            }
        }
    }
    let n = conflicts.len();
    let noun = if n == 1 { "1 setting" } else { &format!("{n} settings") };
    let title = match devices.as_slice() {
        [a, b] => format!("{noun} changed on both {a} and {b}"),
        _ => format!("{noun} changed on multiple devices"),
    };
    let keys: Vec<String> = conflicts.iter().take(4).map(|c| conflict_key_label(&c.key)).collect();
    let body = if conflicts.len() > 4 { format!("{}, and {} more", keys.join(", "), conflicts.len() - 4) } else { keys.join(", ") };
    toast::show(
        cx,
        Toast::warning(title)
            .body(body)
            .key("shared.conflicts")
            .sticky()
            .while_true(move |cx| state(cx).is_some_and(|s| s.open_conflicts(&fp) > 0))
            .action("Review", |_, cx| settings_window::open_at(cx, Some(Page::Sync))),
    );
}

/// Human-readable label for a conflicting `SharedDoc` key.
pub fn conflict_key_label(key: &str) -> String {
    match shared::Key::parse(key) {
        Some(shared::Key::Setting(p)) => shared::display_path(&p),
        Some(shared::Key::Override { path, .. }) => format!("{} (override)", shared::display_path(&path)),
        Some(shared::Key::Plugin(id)) => format!("plugin {id}"),
        Some(shared::Key::Personal(id)) => format!("personal plugin {id}"),
        _ => key.to_owned(),
    }
}

/// Resolve one causal conflict by signing a new entry with `keep`'s value
/// superseding all conflicting parents (and optionally keeping another host's
/// value as a per-host override) (#382).
pub fn resolve_conflict(conflict: Conflict, keep: Entry, override_host: Option<(String, Entry)>, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    let (doc, trust) = (s.doc.clone(), s.trust.clone());
    let entries = device().and_then(|me| {
        let ov = override_host.as_ref().map(|(h, e)| (h.as_str(), e));
        host_shared::resolve_conflict_entries(&doc, &trust, &conflict, &keep, ov, &me)
    });
    match entries {
        Ok(entries) => publish(entries, cx, |r, cx| {
            if let Err(e) = r {
                toast::show(cx, Toast::error("Couldn't resolve conflict").body(format!("{e:#}")));
            }
        }),
        Err(e) => {
            toast::show(cx, Toast::error("Couldn't resolve conflict").body(format!("{e:#}")));
        }
    }
}

/// Bulk-resolve every active conflict that has an entry from `device_id` by
/// keeping `device_id`'s value (#382).
pub fn resolve_all_conflicts_for(device_id: String, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    let (doc, trust) = (s.doc.clone(), s.trust.clone());
    let conflicts = doc.conflicts(&trust);
    if conflicts.is_empty() {
        return;
    }
    let entries = device().map(|me| {
        let mut t = doc.next_hlc();
        let mut out = Vec::new();
        for c in &conflicts {
            let Some(keep) = c.entries.iter().find(|e| e.device == device_id) else { continue };
            let Some(key) = shared::Key::parse(&c.key) else { continue };
            out.push(doc.sign_entry(&key, keep.value().cloned(), t, &trust, &me));
            t = shared::bump(t, 1);
        }
        out
    });
    match entries {
        Ok(entries) if !entries.is_empty() => publish(entries, cx, |r, cx| {
            if let Err(e) = r {
                toast::show(cx, Toast::error("Couldn't resolve conflicts").body(format!("{e:#}")));
            }
        }),
        Ok(_) => {}
        Err(e) => {
            toast::show(cx, Toast::error("Couldn't resolve conflicts").body(format!("{e:#}")));
        }
    }
}

fn device_entries(f: impl FnOnce(&Device) -> Vec<Entry>) -> Result<Vec<Entry>> {
    Ok(f(&device()?))
}

/// Shared plugins a host couldn't install without another review: say so
/// once per run and host.
fn report_reviews(cx: &mut App) {
    #[derive(Default)]
    struct Reported(HashSet<String>);
    impl Global for Reported {}
    let Some(s) = state(cx).filter(|s| s.is_local_member()) else { return };
    let waiting: Vec<(String, String, Vec<host_shared::api::Review>)> = s
        .hosts
        .iter()
        .filter_map(|(id, k)| Some((id, &k.status.as_ref()?.needs_review)))
        .filter(|(_, reviews)| !reviews.is_empty())
        .map(|(id, reviews)| (id.clone(), s.label(id), reviews.clone()))
        .collect();
    for (host, label, reviews) in waiting {
        let ids: Vec<String> = reviews.iter().map(|r| r.id.clone()).collect();
        if !cx.default_global::<Reported>().0.insert(format!("{host}:{}", ids.join(","))) {
            continue;
        }
        let lines: Vec<String> = reviews.iter().map(|r| format!("{}: {}", r.id, r.reason)).collect();
        let named: Vec<&str> = ids.iter().map(String::as_str).collect();
        let title = format!("{label} needs a review for {}", crate::shell_setup::names(&named));
        let (h, key) = (host.clone(), format!("shared.review:{host}"));
        toast::show(
            cx,
            Toast::warning(title)
                .body(lines.join("\n"))
                .key(key)
                .while_true(move |cx| state(cx).is_some_and(|s| s.needs_review(&h, &ids)))
                .action("Plugins", move |_, cx| settings_window::open_for_host(cx, Some(Page::Plugins), host.clone())),
        );
    }
}

/// Spread signed entries to this computer and every confirmed synced member.
pub fn publish(entries: Vec<Entry>, cx: &mut App, done: impl FnOnce(Result<Arc<Outcome>>, &mut App) + 'static) {
    let hint = cx.try_global::<settings_window::HostLinkGlobal>().and_then(|g| g.0.clone());
    run_exchange(entries, SyncMode::DiscoverAndSyncMembers, hint, cx, done);
}

/// Plugins `ids` were installed (`installed`) or removed on `link`'s host
/// with the scope on All synced hosts: pin them in the shared config (or
/// remove them there), so every host that follows installs or removes them.
pub fn share_plugins(link: HostLink, ids: Vec<String>, installed: bool, cx: &mut App) {
    let (doc, trust) = state(cx).map(|s| (s.doc.clone(), s.trust.clone())).unwrap_or_default();
    cx.spawn(async move |cx| {
        let entries = cx
            .background_executor()
            .spawn(async move {
                let me = device()?;
                let pins = if installed { read_pins(&link) } else { BTreeMap::new() };
                let mut out = Vec::new();
                for id in ids {
                    if goatty_shell::builtins::get(&id).is_some() {
                        continue;
                    }
                    let shared_personal = doc.personal(&trust).remove(&id).map(|(v, _)| v);
                    match (installed, pins.get(&id)) {
                        (true, Some(pin)) => out.extend(host_shared::plugin_entries(&doc, &trust, &id, Some(pin.clone()), &me)),
                        // Not from a registry: a personal plugin travels whole (#564).
                        (true, None) => {
                            let value = match read_personal(&link, &id) {
                                Ok(Some(v)) => v,
                                Ok(None) => continue,
                                // Too big, or a goattyd from before personal plugins.
                                Err(e) => anyhow::bail!("{id} can't be shared: {e:#}"),
                            };
                            if shared_personal.as_ref() != Some(&value) {
                                out.extend(host_shared::personal_entries(&doc, &trust, &id, Some(value), &me));
                            }
                        }
                        (false, _) => {
                            out.extend(host_shared::plugin_entries(&doc, &trust, &id, None, &me));
                            if shared_personal.is_some() {
                                out.extend(host_shared::personal_entries(&doc, &trust, &id, None, &me));
                            }
                        }
                    }
                }
                anyhow::Ok(out)
            })
            .await;
        let failed = |cx: &mut App, why: String| {
            toast::show(
                cx,
                Toast::warning("The plugin change wasn't shared with your other hosts")
                    .body(format!("{why}\nIt applies to this host only for now; Sync now on the Hosts page tries again."))
                    .key("shared.plugins"),
            );
        };
        cx.update(|cx| match entries {
            Ok(e) if e.is_empty() => {}
            Ok(e) => publish(e, cx, move |r, cx| match r {
                Ok(o) if o.saved_anywhere() => {}
                Ok(o) => failed(cx, o.x.errors.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>().join("\n")),
                Err(e) => failed(cx, format!("{e:#}")),
            }),
            Err(e) => failed(cx, format!("{e:#}")),
        });
    })
    .detach();
}

/// Take personal plugin `id` out of the shared config (its page's switch):
/// hosts that got it from there uninstall it, and it stays installed on
/// the host it was written on.
pub fn unshare_personal(id: String, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    let (doc, trust) = (s.doc.clone(), s.trust.clone());
    let failed = |cx: &mut App, why: String| {
        toast::show(cx, Toast::error("Couldn't take the plugin out of the shared config").body(why).key("shared.plugins"));
    };
    match device_entries(|me| host_shared::personal_entries(&doc, &trust, &id, None, me)) {
        Ok(entries) => publish(entries, cx, move |r, cx| match r {
            Ok(o) if o.saved_anywhere() => {}
            Ok(o) => failed(cx, o.x.errors.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>().join("\n")),
            Err(e) => failed(cx, format!("{e:#}")),
        }),
        Err(e) => failed(cx, format!("{e:#}")),
    }
}

/// Share (`share`) or keep on that host the changes made on `host` without a GUI.
pub fn adopt_local_changes(host: String, share: bool, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    let (doc, trust) = (s.doc.clone(), s.trust.clone());
    match device_entries(|me| host_shared::adopt_local_changes(&doc, &trust, &host, share, me)) {
        Ok(entries) => publish(entries, cx, |_, _| {}),
        Err(e) => {
            toast::show(cx, Toast::error("Couldn't change the shared config").body(format!("{e:#}")));
        }
    }
}

/// The Hosts page's switch: `host` follows the shared config (`on`) or not.
pub fn set_member(host: String, on: bool, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    if s.me.as_deref() == Some(host.as_str()) {
        if on {
            enable_local_shared(cx);
            return;
        }
        // Turning This computer OFF: sign member/<me> = false locally (and to synced peers).
        let (doc, trust, label) = (s.doc.clone(), s.trust.clone(), s.label(&host));
        match device_entries(|me| host_shared::leave_entries(&doc, &trust, &host, &label, me)) {
            Ok(entries) => {
                run_exchange(entries, SyncMode::Explicit { trust_and_sync: BTreeSet::new(), push_only: [host].into() }, None, cx, |_, _| {})
            }
            Err(e) => {
                toast::show(cx, Toast::error("Couldn't change the shared config").body(format!("{e:#}")));
            }
        }
        return;
    }
    let known = s.hosts.get(&host).cloned();
    if let (Some(link), Some(status)) = (known.as_ref().and_then(|k| k.link.clone()), known.as_ref().and_then(|k| k.status.clone())) {
        return if on { join(link, &status, true, cx) } else { leave(link, &status, cx) };
    }
    let (doc, trust, label) = (s.doc.clone(), s.trust.clone(), s.label(&host));
    let entries = device_entries(|me| {
        if on {
            host_shared::join_entries(&doc, &trust, &host, &label, None, me)
        } else {
            host_shared::leave_entries(&doc, &trust, &host, &label, me)
        }
    });
    match entries {
        Ok(entries) => publish(entries, cx, |_, _| {}),
        Err(e) => {
            toast::show(cx, Toast::error("Couldn't change the shared config").body(format!("{e:#}")));
        }
    }
}

/// The palette's "Sync the shared shell config now": exchange with every
/// host this process reaches (and push-sync the active one if it's older).
pub fn sync_now(cx: &mut App) {
    let mut link = cx.try_global::<settings_window::HostLinkGlobal>().and_then(|g| g.0.clone());
    if let Some(l) = &link
        && !l.shares_config()
    {
        crate::shell_sync::sync_now(cx);
        link = None;
    }
    let id = toast::show(cx, Toast::loading("Syncing your shell config…").key("shared.sync"));
    let away = background::members_away(cx);
    background::visit(away, false, cx, move |visits, unreached, cx| sync_now_with(id, link, visits, unreached, cx));
}

fn sync_now_with(
    id: toast::ToastId,
    link: Option<HostLink>,
    visits: Vec<Arc<Connection>>,
    unreached: Vec<(String, background::Unreached)>,
    cx: &mut App,
) {
    exchange_with_visits(Vec::new(), SyncMode::DiscoverAndSyncMembers, link, visits, cx, move |r, cx| {
        let missed: Vec<String> = unreached
            .iter()
            .map(|(host, why)| {
                format!("{}: {}", state(cx).map_or_else(|| shared::short_id(host).to_owned(), |s| s.label(host)), why.text())
            })
            .collect();
        let t = match r {
            Ok(o) => {
                let reached = o.x.statuses.iter().filter(|s| s.is_some()).count();
                let pushed: usize = o.x.pushed.iter().sum();
                let mut t = if !o.is_local_member() {
                    let avail = state(cx).map(|s| s.available_shared().len()).unwrap_or(0);
                    if avail > 0 {
                        Toast::info("Shared shell config available")
                            .body("Review and adopt it under Settings → Sync.")
                            .action("Open Sync", |_, cx| settings_window::open_at(cx, Some(Page::Sync)))
                    } else {
                        Toast::info("Shell config sync isn't enabled on this computer")
                            .body("Turn it on for any host under Settings → Sync.")
                    }
                } else {
                    let passed_on = match pushed {
                        0 => "Everything was up to date.".to_string(),
                        n => format!("{n} change(s) passed on."),
                    };
                    let title = format!("Shell config synced with {reached} host(s)");
                    if missed.is_empty() {
                        Toast::success(title).body(passed_on)
                    } else {
                        Toast::info(title).body(format!("{passed_on} Not reached:\n{}", missed.join("\n")))
                    }
                };
                if !o.x.errors.is_empty() {
                    let mut lines: Vec<String> = o.x.errors.iter().map(|(i, e)| format!("{}: {e}", o.links[*i].label())).collect();
                    lines.extend(missed);
                    t = Toast::warning("Synced part of your shell config").body(lines.join("\n"));
                }
                background::hang_up(o, cx);
                t
            }
            Err(e) => Toast::error("Couldn't sync your shell config").body(format!("{e:#}")),
        };
        toast::update(cx, id, t.key("shared.sync"));
    });
}

/// The entries that make the shared settings (`All synced hosts`) go from
/// `before` to `after` (causally tracked against `SharedDoc`, #382).
pub fn shared_edit(before: &HostSettings, after: &HostSettings, cx: &App) -> Result<Vec<Entry>> {
    let s = state(cx);
    let hlc = s.map(|s| s.doc.next_hlc()).unwrap_or_else(|| Hlc::next(Hlc::default(), Hlc::now_ms()));
    device_entries(|me| match s {
        Some(s) => shared::shared_entries_in(&s.doc, &s.trust, before, after, hlc, me),
        None => shared::shared_entries(before, after, hlc, me),
    })
}

/// The entries that make host `host` (shown as `before`) use `after`.
pub fn override_edit(host: &str, before: &HostSettings, after: &HostSettings, cx: &App) -> Result<Vec<Entry>> {
    let s = state(cx).context("the shared config isn't loaded yet")?;
    let (doc, trust) = (&s.doc, &s.trust);
    device_entries(|me| shared::override_entries(doc, trust, host, before, after, doc.next_hlc(), me))
}

/// "Use shared value": drop `host`'s overrides of `paths` (and below).
pub fn reset_overrides(host: &str, keys: &[&str], cx: &App) -> Result<Vec<Entry>> {
    let s = state(cx).context("the shared config isn't loaded yet")?;
    let overrides = s.doc.overrides(host, &s.trust);
    let paths: Vec<String> = overrides
        .keys()
        .filter(|p| {
            let shown = shared::display_path(p);
            keys.iter().any(|k| shown == *k || shown.starts_with(&format!("{k}.")))
        })
        .cloned()
        .collect();
    let mut t = s.doc.next_hlc();
    device_entries(|me| {
        paths
            .into_iter()
            .map(|p| {
                let e = s.doc.sign_entry(&shared::Key::Override { host: host.to_owned(), path: p }, None, t, &s.trust, me);
                t = shared::bump(t, 1);
                e
            })
            .collect()
    })
}

/// The hosts whose overrides touch one of `keys` (for "Overridden on …").
pub fn overridden_on(keys: &[&str], cx: &App) -> Vec<String> {
    let Some(s) = state(cx) else { return Vec::new() };
    let mut out = Vec::new();
    for (key, _) in s.doc.entries().map(|e| (e.key.clone(), ())) {
        let Some(shared::Key::Override { host, path }) = shared::Key::parse(&key) else { continue };
        let shown = shared::display_path(&path);
        if keys.iter().any(|k| shown == *k || shown.starts_with(&format!("{k}.")))
            && s.doc.winner(&key, &s.trust).is_some_and(|e| !e.deleted)
            && !out.contains(&host)
        {
            out.push(host);
        }
    }
    out
}

/// Whether `host` overrides one of `keys`.
pub fn overrides_any(host: &str, keys: &[&str], cx: &App) -> bool {
    let Some(s) = state(cx) else { return false };
    s.doc.overrides(host, &s.trust).keys().any(|p| {
        let shown = shared::display_path(p);
        keys.iter().any(|k| shown == *k || shown.starts_with(&format!("{k}.")))
    })
}

/// The settings `host` uses (`None`: the shared settings), with the
/// machine-only values of `machine`.
pub fn resolve(host: Option<&str>, machine: &HostSettings, cx: &App) -> Option<HostSettings> {
    let s = state(cx)?;
    Some(s.doc.resolve(host, &s.trust, machine).value)
}

/// Sign an overridden value from the generation history again as a new
/// shared entry and exchange it with every reachable host (#323).
pub fn restore_overridden(
    item: &goatty_shell::history::Overridden,
    cx: &mut App,
    done: impl FnOnce(Result<Arc<Outcome>>, &mut App) + 'static,
) {
    let (doc, trust) = state(cx).map(|s| (s.doc.clone(), s.trust.clone())).unwrap_or_default();
    match device().and_then(|me| host_shared::restore_overridden_entry(&doc, &trust, item, &me)) {
        Ok(entry) => publish(vec![entry], cx, done),
        Err(e) => done(Err(e), cx),
    }
}

/// Whether `item`'s value is already the winning value in the shared config.
pub fn is_current_overridden(item: &goatty_shell::history::Overridden, cx: &App) -> bool {
    let Some(s) = state(cx) else { return false };
    s.doc.winner(&item.key, &s.trust).is_some_and(|w| w.value() == item.value.as_ref())
}

#[cfg(test)]
mod tests {
    use goatty_config::shared::{Entry, Hlc, Key, KeySigner};

    use super::*;

    fn signer(n: u8) -> KeySigner {
        KeySigner::from_seed([n; 32])
    }

    #[test]
    fn apply_problems_keeps_only_real_failures() {
        // What a Windows host running an older goattyd reported (#381).
        let lines: Vec<String> = [
            "couldn't install docker 1.1.0: Docker can't be installed here: integrates with zsh only; goatty's managed shell is powershell",
            "couldn't install htop 1.0.0: htop can't be installed here: supports linux only",
            "applied 1 setting change(s) from the shared config",
            "⚠ plugins.docker: not installed on this host; ignored (goattyd plugin install docker)",
            "⚠ aliases.reload: skipped for PowerShell (`&&` and `||` aren't supported by Windows PowerShell 5.1)",
            "installed fzf 1.0.0",
        ]
        .map(String::from)
        .to_vec();
        assert!(apply_problems(&lines).is_empty(), "{:?}", apply_problems(&lines));

        let lines = vec![
            "couldn't install eza 1.0.0: download failed: timed out".to_string(),
            "the shared settings don't build here: zsh -n failed".to_string(),
        ];
        assert_eq!(apply_problems(&lines), lines);
    }

    #[test]
    fn summarize_paths_groups_aliases_snippets_and_plugins() {
        let paths = vec![
            "prompt.style".to_string(),
            "aliases.gs".to_string(),
            "aliases.ll".to_string(),
            "snippets.deploy".to_string(),
            "plugins.fzf.enabled".to_string(),
        ];
        assert_eq!(summarize_paths_and_plugins(&paths, 0), "prompt.style, 2 aliases, 1 snippet, 1 plugin");
    }

    #[test]
    fn fresh_client_shows_honest_standing_for_remote_shared_config() {
        let (laptop_a, laptop_b, server_s) = (signer(1), signer(2), signer(3));
        let (a_id, b_id, s_id) = (laptop_a.device(), laptop_b.device(), server_s.device());

        let mut doc = SharedDoc::default();
        doc.insert(Entry::new_with_parents(
            &Key::Setting("history.size".into()),
            Some(5000.into()),
            Hlc { ms: 1, n: 0 },
            vec![],
            &laptop_a,
        ));
        doc.insert(Entry::new_with_parents(&Key::Member(s_id.clone()), Some(true.into()), Hlc { ms: 2, n: 0 }, vec![], &laptop_a));
        doc.insert(Entry::new_with_parents(&Key::Name(a_id.clone()), Some("laptop-a".into()), Hlc { ms: 3, n: 0 }, vec![], &laptop_a));

        let mut s = Shared { doc, trust: Trust::default(), me: Some(b_id.clone()), ..Shared::default() };
        s.hosts.insert(
            b_id.clone(),
            Known {
                label: "This computer".into(),
                link: None,
                status: Some(Status { host: b_id.clone(), member: None, ..Status::default() }),
                synced_unix: None,
                error: None,
            },
        );
        s.hosts.insert(
            s_id.clone(),
            Known {
                label: "server".into(),
                link: None,
                status: Some(Status {
                    host: s_id.clone(),
                    name: "server".into(),
                    member: Some(true),
                    roots: vec![a_id.clone()],
                    trusted: vec![a_id.clone()],
                    ..Status::default()
                }),
                synced_unix: None,
                error: None,
            },
        );

        // Neither This computer nor server may falsely show Synced!
        assert!(!s.is_local_member());
        assert_eq!(s.member(&s_id), None);
        assert_eq!(s.standing(&b_id), Standing::NotSynced);
        assert_eq!(s.standing(&s_id), Standing::Available);

        let avail = s.remote_shared_available(&s_id).expect("shared config available");
        assert!(!avail.declined);
        assert_eq!(avail.signer_names(), "laptop-a");

        // Declining turns server's standing into Separate (and never falsely Synced).
        s.declined_hosts.insert(s_id.clone());
        assert_eq!(s.standing(&s_id), Standing::Separate);
    }

    fn known(label: &str, status: Status) -> Known {
        Known { label: label.into(), link: None, status: Some(status), synced_unix: None, error: None }
    }

    /// This computer (`me`) following its own shared config, which holds `entries`.
    fn following(me: &KeySigner, entries: Vec<Entry>) -> Shared {
        let id = me.device();
        let mut doc = SharedDoc::default();
        doc.insert(Entry::new_with_parents(&Key::Member(id.clone()), Some(true.into()), Hlc { ms: 1, n: 0 }, vec![], me));
        doc.merge(entries);
        let mut s = Shared { doc, me: Some(id.clone()), ..Shared::default() };
        s.hosts.insert(id.clone(), known("This computer", Status { host: id.clone(), member: Some(true), ..Status::default() }));
        retrust(&mut s, &id);
        s
    }

    /// What recording an exchange does to the trust.
    fn retrust(s: &mut Shared, me: &str) {
        s.trust = s.doc.trust(&[me.to_owned()].into());
    }

    #[test]
    fn a_hosts_question_goes_away_once_its_decided() {
        let (me, laptop, pi) = (signer(1), signer(2), signer(3));
        let (me_id, pi_id) = (me.device(), pi.device());
        let member = |host: &str, on: bool, ms, by: &KeySigner| {
            Entry::new_with_parents(&Key::Member(host.to_owned()), Some(on.into()), Hlc { ms, n: 0 }, vec![], by)
        };
        let undecided = || known("pi", Status { host: pi_id.clone(), ..Status::default() });

        // Neither follows anything: where to start from.
        let mut s = Shared { me: Some(me_id.clone()), ..Shared::default() };
        assert_eq!(s.question(&pi_id), None, "not met yet");
        s.hosts.insert(pi_id.clone(), undecided());
        assert_eq!(s.question(&pi_id), Some(Question::Start));
        assert_eq!(s.question(&me_id), None);
        s.declined_hosts.insert(pi_id.clone());
        assert_eq!(s.question(&pi_id), None, "kept separate, maybe in another window");

        // This computer follows one: whether pi joins, until someone says.
        let mut s = following(&me, vec![]);
        s.hosts.insert(pi_id.clone(), undecided());
        assert_eq!(s.question(&pi_id), Some(Question::Join));
        for on in [true, false] {
            let mut decided = following(&me, vec![member(&pi_id, on, 5, &me)]);
            decided.hosts.insert(pi_id.clone(), undecided());
            assert_eq!(decided.question(&pi_id), None, "decided: {on}");
        }

        // pi follows the laptop's: adopting it here settles the question.
        let theirs = Status {
            host: pi_id.clone(),
            member: Some(true),
            roots: vec![laptop.device()],
            trusted: vec![laptop.device()],
            ..Status::default()
        };
        let mut s = Shared { me: Some(me_id.clone()), ..Shared::default() };
        s.doc.insert(member(&pi_id, true, 2, &laptop));
        s.hosts.insert(pi_id.clone(), known("pi", theirs.clone()));
        assert_eq!(s.question(&pi_id), Some(Question::Adopt));
        let mut s = following(&me, vec![member(&pi_id, true, 2, &laptop)]);
        s.hosts.insert(pi_id.clone(), known("pi", theirs));
        assert_eq!(s.question(&pi_id), Some(Question::Merge), "another question than the one asked before");
        s.doc.insert(Entry::new_with_parents(&Key::Trust(laptop.device()), Some(true.into()), Hlc { ms: 9, n: 0 }, vec![], &me));
        retrust(&mut s, &me_id);
        assert_eq!(s.question(&pi_id), None);
    }

    #[test]
    fn a_device_is_only_asked_about_while_its_changes_would_change_something() {
        let (me, laptop) = (signer(1), signer(2));
        let (me_id, laptop_id) = (me.device(), laptop.device());
        let set = |v: i64, ms, by: &KeySigner| {
            Entry::new_with_parents(&Key::Setting("history.size".into()), Some(v.into()), Hlc { ms, n: 0 }, vec![], by)
        };
        let with_laptop = |theirs: i64| {
            let mut s = following(&me, vec![set(5000, 2, &me), set(theirs, 3, &laptop)]);
            let untrusted = vec![goatty_shell::shared::api::Untrusted { device: laptop_id.clone(), name: None, entries: 1 }];
            s.hosts.get_mut(&me_id).unwrap().status.as_mut().unwrap().untrusted = untrusted;
            s
        };
        assert_eq!(with_laptop(5000).trust_question(&laptop_id), None, "the review would be empty");
        let mut s = with_laptop(900);
        assert_eq!(s.trust_question(&laptop_id), Some(1));
        s.ignored.insert(laptop_id.clone());
        assert_eq!(s.trust_question(&laptop_id), None);
        s.ignored.clear();
        s.doc.insert(Entry::new_with_parents(&Key::Trust(laptop_id.clone()), Some(true.into()), Hlc { ms: 9, n: 0 }, vec![], &me));
        retrust(&mut s, &me_id);
        assert_eq!(s.trust_question(&laptop_id), None, "trusted meanwhile");
    }

    #[test]
    fn a_conflict_counts_as_open_until_someone_settles_it() {
        let (me, laptop) = (signer(1), signer(2));
        let set = |path: &str, v: i64, ms, by: &KeySigner| {
            Entry::new_with_parents(&Key::Setting(path.into()), Some(v.into()), Hlc { ms, n: 0 }, vec![], by)
        };
        let trust = Entry::new_with_parents(&Key::Trust(laptop.device()), Some(true.into()), Hlc { ms: 1, n: 1 }, vec![], &me);
        let mut s = following(&me, vec![trust, set("history.size", 1, 2, &me), set("history.size", 2, 3, &laptop)]);
        let told = fingerprint(&s.conflicts());
        assert_eq!((told.len(), s.open_conflicts(&told)), (1, 1));
        let settled = s.doc.sign_entry(&Key::Setting("history.size".into()), Some(2.into()), Hlc { ms: 5, n: 0 }, &s.trust, &me);
        s.doc.insert(settled);
        assert_eq!(s.open_conflicts(&told), 0);
    }

    #[test]
    fn local_device_is_never_listed_as_untrusted() {
        let (me, other) = (signer(10), signer(11));
        let (me_id, other_id) = (me.device(), other.device());
        let local_status = Status {
            host: me_id.clone(),
            member: Some(true),
            untrusted: vec![
                goatty_shell::shared::api::Untrusted { device: me_id.clone(), name: Some("this-pc".into()), entries: 3 },
                goatty_shell::shared::api::Untrusted { device: other_id.clone(), name: Some("other-pc".into()), entries: 2 },
            ],
            ..Status::default()
        };
        let filtered = untrusted_other_devices(&local_status, &me_id);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].device, other_id);

        let mut s = Shared { me: Some(me_id.clone()), ..Shared::default() };
        s.hosts
            .insert(me_id, Known { label: "This computer".into(), link: None, status: Some(local_status), synced_unix: None, error: None });
        let ui_untrusted = s.untrusted_devices();
        assert_eq!(ui_untrusted.len(), 1);
        assert_eq!(ui_untrusted[0].device, other_id);
    }

    #[test]
    fn plan_peer_access_auto_trusts_local_after_goattyd_was_absent_during_edits() {
        use goatty_shell::{Dirs, HostService, Launcher};

        let local_dir = tempfile::tempdir().unwrap();
        let remote_dir = tempfile::tempdir().unwrap();
        let local_dirs = Dirs::under(local_dir.path());
        let remote_dirs = Dirs::under(remote_dir.path());
        let local_svc = HostService::new(Launcher::new(Some(local_dirs.clone()), None), Some(local_dirs.host_file()));
        let remote_svc = HostService::new(Launcher::new(Some(remote_dirs.clone()), None), Some(remote_dirs.host_file()));

        let me = Device::load(&local_dirs).unwrap();
        let me_id = me.device();
        let remote_id = remote_svc.device().unwrap().device();

        // While local goattyd was absent, this computer's GUI signed shared settings
        // and membership and pushed them to the remote host.
        let mut settings = HostSettings::default();
        settings.history.size = 7777;
        let seed = host_shared::seed_for_hosts(
            &settings,
            &BTreeMap::new(),
            &[(&me_id, "this-pc"), (&remote_id, "server")],
            &me,
            Hlc { ms: 100, n: 0 },
        );
        let init = host_shared::exchange(&[&remote_svc as &dyn Peer], &me, seed);
        assert!(init.errors.is_empty(), "{:?}", init.errors);
        assert_eq!(remote_svc.settings().file.value.history.size, 7777);
        // Local goattyd was absent: it has no roots and no shared config yet.
        let local_before = host_shared::status(&local_svc).unwrap();
        assert!(local_before.roots.is_empty());
        assert_eq!(local_before.member, None);

        // Local goattyd comes back online: read-only inspect sees our own signed membership on remote.
        let peers: [&dyn Peer; 2] = [&local_svc, &remote_svc];
        let mut x = host_shared::inspect(&peers);
        let access = plan_peer_access(&mut x, Some(0), &me_id, Vec::new(), &SyncMode::DiscoverAndSyncMembers)
            .expect("should auto-trust local goattyd for our own signed config");
        assert_eq!(access, vec![PeerAccess::TrustAndSync, PeerAccess::Sync]);

        let with_access: Vec<(&dyn Peer, PeerAccess)> = peers.into_iter().zip(access).collect();
        host_shared::push_selective(&mut x, &with_access, &me);
        assert!(x.errors.is_empty(), "{:?}", x.errors);

        let local_after = x.statuses[0].as_ref().unwrap();
        assert_eq!(local_after.member, Some(true));
        assert!(local_after.roots.contains(&me_id));
        assert!(local_after.untrusted.is_empty(), "own device must not be untrusted: {:?}", local_after.untrusted);
        assert_eq!(local_svc.settings().file.value.history.size, 7777);
    }

    #[test]
    fn plan_peer_access_auto_trusts_local_with_untrusted_own_entries_without_touching_remote() {
        use goatty_shell::{Dirs, HostService, Launcher};

        let local_dir = tempfile::tempdir().unwrap();
        let remote_dir = tempfile::tempdir().unwrap();
        let local_dirs = Dirs::under(local_dir.path());
        let remote_dirs = Dirs::under(remote_dir.path());
        let local_svc = HostService::new(Launcher::new(Some(local_dirs.clone()), None), Some(local_dirs.host_file()));
        let remote_svc = HostService::new(Launcher::new(Some(remote_dirs.clone()), None), Some(remote_dirs.host_file()));

        let me = Device::load(&local_dirs).unwrap();
        let me_id = me.device();

        // Local shared.json has an entry signed by this computer's own key,
        // without this key in shared-trust.json yet.
        let own_entry = Entry::new_with_parents(&Key::Setting("history.size".into()), Some(4321.into()), Hlc { ms: 10, n: 0 }, vec![], &me);
        local_svc.merge_shared(vec![own_entry]).unwrap();
        let st_before = host_shared::status(&local_svc).unwrap();
        assert_eq!(st_before.untrusted.len(), 1);
        assert_eq!(st_before.untrusted[0].device, me_id);

        let peers: [&dyn Peer; 2] = [&local_svc, &remote_svc];
        let mut x = host_shared::inspect(&peers);
        let access = plan_peer_access(&mut x, Some(0), &me_id, Vec::new(), &SyncMode::DiscoverAndSyncMembers)
            .expect("should auto-trust local goattyd when local reports own device as untrusted");
        assert_eq!(access, vec![PeerAccess::TrustAndSync, PeerAccess::ReadOnly]);

        let with_access: Vec<(&dyn Peer, PeerAccess)> = peers.into_iter().zip(access).collect();
        host_shared::push_selective(&mut x, &with_access, &me);
        assert!(x.errors.is_empty(), "{:?}", x.errors);

        let local_after = x.statuses[0].as_ref().unwrap();
        assert!(local_after.roots.contains(&me_id));
        assert!(local_after.untrusted.is_empty());
        // Undecided remote host was never trusted or pushed to.
        let remote_after = host_shared::status(&remote_svc).unwrap();
        assert!(remote_after.roots.is_empty());
        assert_eq!(x.pushed[1], 0);
    }

    #[test]
    fn plan_peer_access_keeps_fresh_client_read_only_for_foreign_shared_config() {
        let (laptop_a, laptop_b, server_s) = (signer(20), signer(21), signer(22));
        let (a_id, b_id, s_id) = (laptop_a.device(), laptop_b.device(), server_s.device());

        let mut doc = SharedDoc::default();
        doc.insert(Entry::new_with_parents(
            &Key::Setting("history.size".into()),
            Some(5000.into()),
            Hlc { ms: 1, n: 0 },
            vec![],
            &laptop_a,
        ));
        doc.insert(Entry::new_with_parents(&Key::Member(s_id.clone()), Some(true.into()), Hlc { ms: 2, n: 0 }, vec![], &laptop_a));

        let mut x = host_shared::Exchange {
            doc,
            statuses: vec![
                Some(Status { host: b_id.clone(), member: None, ..Status::default() }),
                Some(Status { host: s_id, member: Some(true), roots: vec![a_id.clone()], trusted: vec![a_id], ..Status::default() }),
            ],
            errors: Vec::new(),
            pushed: vec![0, 0],
        };
        assert!(plan_peer_access(&mut x, Some(0), &b_id, Vec::new(), &SyncMode::DiscoverAndSyncMembers).is_none());
    }
}
