//! Shared shell config changes for hosts without a tab.
//!
//! Daemons never talk to each other, so a change reaches a host only through
//! a client connected to it. So that it doesn't wait for the next tab there,
//! goatty visits the hosts that follow the shared config: it connects,
//! exchanges like with any other host, and hangs up.
//!
//! [`soon`] does that by itself, shortly after an exchange, for hosts that
//! lack something or weren't met since goatty started, and again every
//! [`RETRY`] while one can't be reached. Nobody asked for these visits, so
//! they never prompt, never start goattyd (that could bring back sessions
//! after a reboot), and leave a host alone once it turned out to need the
//! user ([`Unreached::is_final`]) until goatty meets it another way.
//! `ssh.background_sync` turns them off. [`sync_host`] is the user asking for
//! one host: ssh may prompt, and goattyd is started like for a tab.
//!
//! WSL distributions aren't visited: that would boot them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goatty_client::{Connection, Endpoint, RemoteProblem};
use goatty_config::SshSettings;
use gpui::App;

use super::{Outcome, Shared, SyncMode, exchange_with_visits, state};
use crate::hosts::pool;
use crate::routes;
use crate::settings::AppSettings;
use crate::toast::{self, Toast};

/// How long after an exchange the visits start: edits come in bursts.
const SETTLE: Duration = Duration::from_secs(3);
/// How long until hosts that couldn't be reached are tried again.
const RETRY: Duration = Duration::from_secs(10 * 60);
/// A host that just failed isn't tried again by the next tab or edit.
const COOL_DOWN: Duration = Duration::from_secs(60);
/// How long a visit nobody asked for may take to connect.
const CONNECT: Duration = Duration::from_secs(25);

/// Why a visit didn't get to a host's goattyd.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreached {
    /// goatty doesn't know a way to it from this computer.
    NoWay,
    /// Only the user can log in, or accept its key.
    NeedsLogin,
    NotRunning,
    /// No goattyd there, or one too old or too new.
    NeedsInstall,
    /// It answered, but takes no changes from this computer.
    Refused,
    Offline(String),
}

impl Unreached {
    fn of(e: &anyhow::Error) -> Self {
        if goatty_client::remote::is_not_running(e) {
            Unreached::NotRunning
        } else if e.downcast_ref::<RemoteProblem>().is_some() {
            Unreached::NeedsInstall
        } else if goatty_client::needs_user_input(e) {
            Unreached::NeedsLogin
        } else {
            Unreached::Offline(format!("{e:#}"))
        }
    }

    /// Trying again without the user won't help.
    fn is_final(&self) -> bool {
        matches!(self, Unreached::NeedsLogin | Unreached::NeedsInstall | Unreached::Refused)
    }

    pub fn text(&self) -> &'static str {
        match self {
            Unreached::NoWay => "open a tab there to sync",
            Unreached::NeedsLogin => "needs you to log in",
            Unreached::NotRunning => "goattyd isn't running there",
            Unreached::NeedsInstall => "goattyd is missing or needs an update there",
            Unreached::Refused => "doesn't take changes from this computer",
            Unreached::Offline(_) => "can't be reached now",
        }
    }
}

/// What this process knows about its visits.
#[derive(Default)]
pub(super) struct Away {
    /// Background visits run now.
    running: bool,
    /// Something changed meanwhile: go again.
    again: bool,
    /// The newest timer; older ones do nothing.
    timer: u64,
    /// Hosts being visited.
    visiting: BTreeSet<String>,
    unreached: BTreeMap<String, (Unreached, Instant)>,
}

impl Away {
    /// An exchange met `id`.
    pub(super) fn met(&mut self, id: &str) {
        self.unreached.remove(id);
    }

    fn missed(&mut self, id: String, why: Unreached) {
        self.unreached.insert(id, (why, Instant::now()));
    }
}

impl Shared {
    /// Whether goatty is visiting `id` now.
    pub fn visiting(&self, id: &str) -> bool {
        self.away.visiting.contains(id)
    }

    /// Why the last visit to `id` failed.
    pub fn unreached(&self, id: &str) -> Option<&Unreached> {
        self.away.unreached.get(id).map(|(why, _)| why)
    }

    /// The other hosts that follow and have no connection.
    fn members_away(&self) -> Vec<String> {
        self.members().into_iter().filter(|id| !self.online(id)).collect()
    }

    /// A visit could bring `id` something: goatty hasn't met it in this run,
    /// or it lacks changes. (A host that doesn't say it follows gets none.)
    fn lacks_changes(&self, id: &str) -> bool {
        let Some(k) = self.hosts.get(id) else { return true };
        let Some(st) = &k.status else { return true };
        st.member == Some(true) && (k.error.is_some() || !self.doc.newer_than(&st.have).is_empty())
    }

    /// The hosts a background visit goes to at some point.
    fn waiting(&self) -> Vec<String> {
        let mut ids = self.members_away();
        ids.retain(|id| self.lacks_changes(id) && !self.unreached(id).is_some_and(Unreached::is_final));
        ids
    }

    /// The [`waiting`](Self::waiting) ones to visit now.
    fn due(&self) -> Vec<String> {
        let mut ids = self.waiting();
        ids.retain(|id| self.away.unreached.get(id).is_none_or(|(_, at)| at.elapsed() >= COOL_DOWN));
        ids
    }
}

pub(super) fn members_away(cx: &App) -> Vec<String> {
    state(cx).map(Shared::members_away).unwrap_or_default()
}

fn enabled(cx: &App) -> bool {
    cx.try_global::<AppSettings>().is_some_and(|s| s.client.ssh.background_sync)
}

/// Visit the hosts that wait for changes, in a moment.
pub fn soon(cx: &mut App) {
    schedule(SETTLE, cx);
}

fn schedule(after: Duration, cx: &mut App) {
    if !enabled(cx) || state(cx).is_none_or(|s| s.waiting().is_empty()) {
        return;
    }
    let away = &mut cx.default_global::<Shared>().away;
    away.timer += 1;
    let timer = away.timer;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(after).await;
        cx.update(|cx| {
            if state(cx).is_some_and(|s| s.away.timer == timer) {
                run(cx);
            }
        });
    })
    .detach();
}

fn run(cx: &mut App) {
    if !enabled(cx) {
        return;
    }
    let away = &mut cx.default_global::<Shared>().away;
    if away.running {
        away.again = true;
        return;
    }
    let due = state(cx).map(Shared::due).unwrap_or_default();
    if due.is_empty() {
        return schedule(RETRY, cx);
    }
    log::debug!("shared config: visiting {} host(s)", due.len());
    cx.default_global::<Shared>().away.running = true;
    visit(due, false, cx, |visits, _, cx| {
        if visits.is_empty() {
            return finish(cx);
        }
        exchange_with_visits(Vec::new(), SyncMode::DiscoverAndSyncMembers, None, visits, cx, |r, cx| {
            match r {
                Ok(o) => {
                    note_refusals(&o, cx);
                    hang_up(o, cx);
                }
                Err(e) => log::info!("shared config: visits failed: {e:#}"),
            }
            finish(cx);
        });
    });
}

fn finish(cx: &mut App) {
    let away = &mut cx.default_global::<Shared>().away;
    away.running = false;
    let again = std::mem::take(&mut away.again);
    schedule(if again { SETTLE } else { RETRY }, cx);
}

/// Hosts that answered and still lack what this exchange had: they belong to
/// another group by now, so going again won't change it.
fn note_refusals(o: &Outcome, cx: &mut App) {
    for i in o.links.len() - o.visits..o.links.len() {
        let Some(st) = &o.x.statuses[i] else { continue };
        if !o.x.doc.newer_than(&st.have).is_empty() && !o.x.errors.iter().any(|(j, _)| *j == i) {
            cx.default_global::<Shared>().away.missed(st.host.clone(), Unreached::Refused);
        }
    }
}

/// Let go of an exchange's visits off the UI thread: closing a connection
/// can wait for its host.
pub(super) fn hang_up(o: Arc<Outcome>, cx: &App) {
    cx.background_executor().spawn(async move { drop(o) }).detach();
}

/// Connect to `ids`, all at once, and hand over the connections and why the
/// others have none. `ask`: the user waits for it (see the module docs).
pub(super) fn visit(
    ids: Vec<String>,
    ask: bool,
    cx: &mut App,
    then: impl FnOnce(Vec<Arc<Connection>>, Vec<(String, Unreached)>, &mut App) + 'static,
) {
    if ids.is_empty() {
        return then(Vec::new(), Vec::new(), cx);
    }
    let ssh = cx.global::<AppSettings>().client.ssh.clone();
    cx.default_global::<Shared>().away.visiting.extend(ids.iter().cloned());
    cx.spawn(async move |cx| {
        let results = cx
            .background_executor()
            .spawn(async move {
                std::thread::scope(|s| {
                    let tries: Vec<_> = ids.iter().map(|id| s.spawn(|| connect(id, &ssh, ask))).collect();
                    let results = tries.into_iter().map(|t| t.join().unwrap_or_else(|_| Err(Unreached::Offline("it crashed".into()))));
                    ids.iter().cloned().zip(results).collect::<Vec<_>>()
                })
            })
            .await;
        cx.update(|cx| {
            let (mut visits, mut unreached) = (Vec::new(), Vec::new());
            let away = &mut cx.default_global::<Shared>().away;
            for (id, result) in results {
                away.visiting.remove(&id);
                match result {
                    Ok(conn) => visits.push(conn),
                    Err(why) => {
                        log::info!("shared config: no visit to {}: {why:?}", goatty_config::shared::short_id(&id));
                        away.missed(id.clone(), why.clone());
                        unreached.push((id, why));
                    }
                }
            }
            then(visits, unreached, cx);
        });
    })
    .detach();
}

/// Blocks.
fn connect(id: &str, ssh: &SshSettings, ask: bool) -> Result<Arc<Connection>, Unreached> {
    let host = routes::host_with_key(id, ssh).ok_or(Unreached::NoWay)?;
    let endpoint: Endpoint = host.endpoint();
    if let Some(conn) = pool::live(&endpoint).filter(|c| c.is_connected()) {
        return Ok(conn);
    }
    let (endpoint, routes) = routes::plan(endpoint);
    let conn = Connection::visit(endpoint, routes, crate::CLIENT, ask, CONNECT).map_err(|e| Unreached::of(&e))?;
    if conn.shares_config() { Ok(conn) } else { Err(Unreached::NeedsInstall) }
}

/// "Sync now" on a host's row in Settings → Sync.
pub fn sync_host(id: String, cx: &mut App) {
    let Some(s) = state(cx) else { return };
    if s.visiting(&id) {
        return;
    }
    let label = s.label(&id);
    let ids = if s.online(&id) { Vec::new() } else { vec![id.clone()] };
    let key = format!("shared.sync:{id}");
    let t = toast::show(cx, Toast::loading(format!("Syncing your shell config with {label}…")).key(key.clone()));
    visit(ids, true, cx, move |visits, unreached, cx| {
        let failed = move |why: String| Toast::error(format!("Couldn't sync with {label}")).body(why);
        if let Some((_, why)) = unreached.into_iter().next() {
            let why = match why {
                Unreached::Offline(e) => e,
                Unreached::NoWay => "goatty hasn't connected to it from this computer yet. Open a tab there once.".into(),
                Unreached::NeedsInstall => "goattyd is missing or needs an update there. Open a tab there to install it.".into(),
                why => format!("It {}.", why.text()),
            };
            return toast::update(cx, t, failed(why).key(key));
        }
        exchange_with_visits(Vec::new(), SyncMode::DiscoverAndSyncMembers, None, visits, cx, move |r, cx| {
            let result = match r {
                Ok(o) => {
                    note_refusals(&o, cx);
                    let i = o.x.statuses.iter().position(|s| s.as_ref().is_some_and(|s| s.host == id));
                    let problems = match i {
                        None => vec!["It didn't answer.".to_string()],
                        Some(i) => {
                            let st = o.x.statuses[i].as_ref();
                            let mut lines: Vec<String> = o.x.errors.iter().filter(|(j, _)| *j == i).map(|(_, e)| e.clone()).collect();
                            if let Some(a) = st.and_then(|s| s.last_apply.as_ref()).filter(|a| !a.ok) {
                                lines.extend(super::apply_problems(&a.lines));
                            }
                            if lines.is_empty() && st.is_some_and(|s| !o.x.doc.newer_than(&s.have).is_empty()) {
                                lines.push(format!("It {}.", Unreached::Refused.text()));
                            }
                            lines
                        }
                    };
                    hang_up(o, cx);
                    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
                }
                Err(e) => Err(format!("{e:#}")),
            };
            let done = match result {
                Ok(()) => {
                    let label = state(cx).map(|s| s.label(&id)).unwrap_or_default();
                    Toast::success(format!("{label} has your shell config"))
                }
                Err(why) => failed(why),
            };
            toast::update(cx, t, done.key(key));
        });
    });
}

#[cfg(test)]
mod tests {
    use goatty_config::shared::{Entry, Hlc, Key, KeySigner, Signer};
    use goatty_shell::shared::api::Status;

    use super::super::{Known, Standing};
    use super::*;

    /// This computer follows with `other`, which had everything up to `doc`
    /// when it was last met (`met`).
    fn two_members(met: bool) -> (Shared, KeySigner, String) {
        let (me, other) = (KeySigner::from_seed([1; 32]), KeySigner::from_seed([2; 32]));
        let mut s = Shared { me: Some(me.device()), ..Shared::default() };
        for (i, id) in [me.device(), other.device()].into_iter().enumerate() {
            s.doc.insert(Entry::new(&Key::Member(id), Some(true.into()), Hlc { ms: 1 + i as u64, n: 0 }, &me));
        }
        s.trust = s.doc.trust(&[me.device()].into());
        if met {
            let have = s.doc.version();
            let status = Status { host: other.device(), member: Some(true), have, ..Status::default() };
            s.hosts
                .insert(other.device(), Known { label: "pi".into(), link: None, status: Some(status), synced_unix: Some(1), error: None });
        }
        let id = other.device();
        (s, me, id)
    }

    #[test]
    fn a_host_without_a_tab_waits_only_for_what_it_lacks() {
        let (mut s, me, pi) = two_members(true);
        assert_eq!(s.standing(&pi), Standing::Synced);
        assert!(s.waiting().is_empty());

        s.doc.insert(Entry::new(&Key::Setting("history.size".into()), Some(5000.into()), Hlc { ms: 9, n: 0 }, &me));
        assert_eq!(s.standing(&pi), Standing::Waiting);
        assert_eq!(s.due(), std::slice::from_ref(&pi));

        // Not met since goatty started.
        let (s, _, pi) = two_members(false);
        assert_eq!(s.standing(&pi), Standing::Waiting);
        assert_eq!(s.due(), [pi]);
    }

    #[test]
    fn a_host_that_needs_the_user_is_left_alone_until_met() {
        let (mut s, _, pi) = two_members(false);
        s.away.missed(pi.clone(), Unreached::Offline("no route".into()));
        assert_eq!(s.waiting(), std::slice::from_ref(&pi), "tried again later");
        assert!(s.due().is_empty(), "but not right away");
        s.away.missed(pi.clone(), Unreached::NeedsLogin);
        assert!(s.waiting().is_empty());
        s.away.met(&pi);
        assert_eq!(s.due(), [pi]);
    }

    #[test]
    fn why_a_visit_failed() {
        let of = |s: &str| Unreached::of(&anyhow::anyhow!("{s}"));
        assert_eq!(of("me@box: Permission denied (publickey,password)."), Unreached::NeedsLogin);
        assert!(matches!(of("ssh: connect to host box port 22: No route to host"), Unreached::Offline(_)));
    }
}
