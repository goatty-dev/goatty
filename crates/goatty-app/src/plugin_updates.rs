//! "2 plugin updates" (#95): a toast when the active tab's host has newer
//! versions of its installed plugins.
//!
//! goattyd fetches its registries in the background (once they're a day
//! old); the app asks the active tab's host (`Request::Updates`) when the
//! active host changes and every few hours, at most every [`CHECK_EVERY`]
//! per host. It asks once the host has synced: a host that follows the
//! shared config gets the versions pinned there on its own, so those aren't
//! news, and one newer than the pin is told for one of the synced hosts
//! only. Each update is told once per run of the app. "Show" opens
//! the Plugins page's Updates list (one click per update, or Update all;
//! one that asks for new permissions or changes shell code opens its
//! review first). Nothing is installed from the toast itself. The toast asks
//! the host again while it waits (its time only runs in the active window):
//! once the updates are in, from the page, `goattyd plugin update` or the
//! shared config, it goes away.
//! `plugins.notify_updates` turns it off.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use goatty_config::shared::PluginPin;
use goatty_plugin::api::{Reply, Request, Update};
use gpui::{App, AsyncApp, Global};

use crate::settings::AppSettings;
use crate::settings_window::{self, HostLink, HostLinkGlobal};
use crate::shared_sync;
use crate::toast::{self, Toast};

/// Ask one host at most this often.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// How often the timer looks whether a check is due.
const TICK: Duration = Duration::from_secs(30 * 60);
/// Leave the first minute after start to connecting and the first prompt.
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(60);

/// Time for a new connection to start its exchange of the shared config.
const SETTLE: Duration = Duration::from_secs(5);
/// How often to look whether that exchange is over, and how many times.
const SETTLE_POLL: Duration = Duration::from_secs(2);
const SETTLE_POLLS: usize = 150;

/// [`State::told`]'s host for a plugin all synced hosts share.
const SYNCED: &str = "synced";

#[derive(Default)]
struct State {
    /// Gate checks until `FIRST_CHECK_AFTER` elapses so startup isn't slowed.
    ready: bool,
    /// Host key → when it was last asked.
    checked: HashMap<String, Instant>,
    /// (host key, plugin, version) already told about.
    told: HashSet<(String, String, String)>,
}

impl Global for State {}

fn host_key(link: &HostLink) -> String {
    link.remote_key().unwrap_or_else(|| "local".into())
}

pub fn init(cx: &mut App) {
    cx.observe_global::<HostLinkGlobal>(check).detach();
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(FIRST_CHECK_AFTER).await;
        cx.update(|cx| {
            cx.default_global::<State>().ready = true;
            check(cx);
        });
        loop {
            cx.background_executor().timer(TICK).await;
            cx.update(check);
        }
    })
    .detach();
}

/// Ask the active tab's host for updates, if that's due.
fn check(cx: &mut App) {
    if !cx.default_global::<State>().ready {
        return;
    }
    if !cx.global::<AppSettings>().file.value.plugins.notify_updates {
        return;
    }
    let Some(link) = cx.try_global::<HostLinkGlobal>().and_then(|g| g.0.clone()) else { return };
    if !link.is_connected() {
        return;
    }
    let key = host_key(&link);
    let state = cx.default_global::<State>();
    if state.checked.get(&key).is_some_and(|t| t.elapsed() < CHECK_EVERY) {
        return;
    }
    state.checked.insert(key.clone(), Instant::now());
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(SETTLE).await;
        let mut polls = 0;
        while cx.update(|cx| shared_sync::exchanging(cx)) {
            polls += 1;
            if polls > SETTLE_POLLS {
                break;
            }
            cx.background_executor().timer(SETTLE_POLL).await;
        }
        if polls > SETTLE_POLLS || !link.is_connected() {
            // Not settled: the next check asks.
            cx.update(|cx| cx.default_global::<State>().checked.remove(&key));
            return;
        }
        let l = link.clone();
        let reply = cx.background_executor().spawn(async move { l.plugin(Request::Updates) }).await;
        let updates = match reply {
            Ok(Reply::Updates { updates }) => updates,
            Ok(_) => return,
            // A goattyd from before #95, or no connection: try again later.
            Err(e) => {
                log::info!("plugin updates: couldn't ask {}: {e:#}", link.label());
                return;
            }
        };
        cx.update(|cx| {
            // Turned off while the host was asked.
            if !cx.global::<AppSettings>().file.value.plugins.notify_updates {
                return;
            }
            let pins = synced_pins(&link, cx);
            let state = cx.default_global::<State>();
            let new: Vec<Update> = not_synced(updates, &pins)
                .into_iter()
                .filter(|u| {
                    let host = if pins.contains_key(&u.id) { SYNCED.to_owned() } else { key.clone() };
                    state.told.insert((host, u.id.clone(), u.version.clone()))
                })
                .collect();
            if !new.is_empty() {
                toast::show(cx, updates_toast(&new, &link));
            }
        });
    })
    .detach();
}

/// The plugin versions the shared config brings to `link`'s host (none when
/// it doesn't follow it).
fn synced_pins(link: &HostLink, cx: &App) -> BTreeMap<String, PluginPin> {
    let Some(s) = shared_sync::state(cx) else { return BTreeMap::new() };
    let follows = s.is_local_member() && s.id_of(link).is_some_and(|id| s.member(&id) == Some(true));
    if follows { s.doc.plugins(&s.trust) } else { BTreeMap::new() }
}

/// `updates` without the ones the host gets by syncing.
fn not_synced(updates: Vec<Update>, pins: &BTreeMap<String, PluginPin>) -> Vec<Update> {
    updates.into_iter().filter(|u| pins.get(&u.id).is_none_or(|p| goatty_shell::plugins::newer(&u.version, &p.version))).collect()
}

fn updates_toast(updates: &[Update], link: &HostLink) -> Toast {
    let label = link.label();
    let remote = link.remote_key().is_some();
    let (link, asked) = (link.clone(), link.clone());
    let told = updates.to_vec();
    let n = updates.len();
    let mut title = if n == 1 { format!("{} {} is out", updates[0].name, updates[0].version) } else { format!("{n} plugin updates") };
    if remote {
        title.push_str(&format!(" on {label}"));
    }
    let mut lines: Vec<String> = updates.iter().map(|u| format!("{}: {} → {}", u.name, u.installed, u.version)).collect();
    if updates.iter().any(|u| !u.new_permissions.is_empty()) {
        lines.push("Some ask for new permissions: you'll review those before they install.".into());
    }
    Toast::info(title)
        .body(lines.join("\n"))
        .key("plugins.updates")
        .duration(Duration::from_secs(20))
        .while_true(|cx| cx.try_global::<AppSettings>().is_none_or(|s| s.file.value.plugins.notify_updates))
        .checked_by(move || match asked.plugin(Request::Updates) {
            Ok(Reply::Updates { updates }) => any_left(&told, &updates),
            _ => true,
        })
        .action("Show", move |_, cx| settings_window::open_plugin_updates(cx, link.clone()))
}

/// Whether one of the updates `told` about is still one of the host's `updates`.
fn any_left(told: &[Update], updates: &[Update]) -> bool {
    told.iter().any(|t| updates.iter().any(|u| u.id == t.id && u.version == t.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_toast_holds_while_one_of_its_updates_waits() {
        let u = |id: &str, v: &str| Update {
            id: id.into(),
            name: id.into(),
            installed: "1.0.0".into(),
            version: v.into(),
            new_permissions: vec![],
        };
        let told = [u("eza", "1.1.0"), u("bat", "2.0.0")];
        assert!(any_left(&told, &[u("bat", "2.0.0")]));
        assert!(!any_left(&told, &[]), "all installed");
        assert!(!any_left(&told, &[u("fd", "1.0.0"), u("bat", "3.0.0")]), "others are told about by the next check");
    }

    #[test]
    fn updates_the_shared_config_brings_arent_news() {
        let u = |id: &str| Update {
            id: id.into(),
            name: id.into(),
            installed: "1.0.0".into(),
            version: "1.1.0".into(),
            new_permissions: vec![],
        };
        let pin = |v: &str| PluginPin { version: v.into(), registry: "official".into(), keys: vec![], builtin: true };
        let pins = BTreeMap::from([("eza".to_string(), pin("1.1.0")), ("bat".to_string(), pin("1.0.0"))]);
        let left: Vec<String> = not_synced(vec![u("eza"), u("bat"), u("fd")], &pins).into_iter().map(|u| u.id).collect();
        assert_eq!(left, ["bat", "fd"]);
    }

    #[test]
    fn one_update_is_named_and_new_permissions_are_called_out() {
        let u = |id: &str, perms| Update {
            id: id.into(),
            name: id.into(),
            installed: "1.0.0".into(),
            version: "1.1.0".into(),
            new_permissions: perms,
        };
        let link = HostLink::Local(std::sync::Arc::new(goatty_shell::HostService::new(goatty_shell::Launcher::new(None, None), None)));
        let t = updates_toast(&[u("eza", vec![])], &link);
        assert_eq!(t.title.as_ref(), "eza 1.1.0 is out");
        let t = updates_toast(&[u("eza", vec![]), u("zoxide", vec![goatty_plugin::Permission::ShellCode])], &link);
        assert_eq!(t.title.as_ref(), "2 plugin updates");
        assert!(t.body.as_ref().is_some_and(|b| b.contains("new permissions")), "{:?}", t.body);
    }
}
