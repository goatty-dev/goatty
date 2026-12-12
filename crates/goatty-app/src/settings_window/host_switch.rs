//! Which host the settings window configures (#452). It follows the active
//! tab's host when it opens; the "Host" menu in the header (and Configure on
//! the Hosts page) switches to another one: this computer, a host that has
//! tabs open, or a WSL distribution of this computer. A distribution needs
//! no tab: goatty reaches it without asking anything, starts its goattyd if
//! none runs (kept running by the keeper, like for a tab), and updates an
//! older one first, as a tab's connect does. Its settings are its own, like
//! any host's: the settings window edits its `host.json` through its
//! goattyd, and shells there reload after an apply.
//!
//! Opening the settings from a terminal window (the shortcut, a menu)
//! follows that window's active tab again.

use std::rc::Rc;

use goatty_client::Endpoint;
use gpui::{AnyElement, App, Context, IntoElement, ParentElement, Styled, div, px};

use super::kit::{MenuFooter, opt};
use super::{HostLink, Page, SettingsWindow};
use crate::hosts::{self, HostRef};
use crate::toast::{self, Toast};
use crate::ui::style::{Ui, text};

/// A host the window can switch to.
#[derive(Debug, Clone)]
pub(super) struct HostChoice {
    /// Stable within a run: [`key_of`].
    pub key: String,
    pub label: String,
    pub desc: String,
    pub endpoint: Endpoint,
}

/// What identifies a host among the choices.
fn key_of(endpoint: &Endpoint) -> String {
    match endpoint {
        Endpoint::Local => "local".into(),
        Endpoint::Wsl(t) if t.remote_daemon.is_none() => format!("wsl:{}", t.host),
        other => other.cache_key(),
    }
}

/// The key of the host `link` reaches (`None`: `--local`, no goattyd).
fn link_key(link: &HostLink) -> Option<String> {
    match link {
        HostLink::Daemon(c) => Some(key_of(c.endpoint())),
        HostLink::Local(_) => None,
    }
}

/// The hosts to offer: this computer, every host with a live connection
/// (tabs on it), and this computer's WSL distributions. Nothing with
/// `--local`, where the window has no goattyd to reach others through.
pub(super) fn choices(link: Option<&HostLink>, distros: &[goatty_client::wsl::Distro]) -> Vec<HostChoice> {
    if matches!(link, Some(HostLink::Local(_))) {
        return Vec::new();
    }
    let mut out = vec![HostChoice {
        key: "local".into(),
        label: "This computer".into(),
        desc: "Its own goattyd and shell".into(),
        endpoint: Endpoint::Local,
    }];
    let mut push = |c: HostChoice| {
        if !out.iter().any(|o| o.key == c.key) {
            out.push(c);
        }
    };
    for conn in hosts::pool::all() {
        let endpoint = conn.endpoint().clone();
        if endpoint.is_local() {
            continue;
        }
        let link = HostLink::Daemon(conn.clone());
        let desc = if conn.is_connected() { "Connected" } else { "Reconnecting…" };
        push(HostChoice { key: key_of(&endpoint), label: link.label(), desc: desc.into(), endpoint });
    }
    for d in distros {
        let endpoint = HostRef::Wsl(d.name.clone()).endpoint();
        let desc = if d.version == 1 { "WSL 1 distribution" } else { "WSL distribution" };
        push(HostChoice { key: key_of(&endpoint), label: crate::wsl::label(&d.name), desc: desc.into(), endpoint });
    }
    out
}

impl SettingsWindow {
    /// The choices for this window, from the WSL list read last.
    fn host_choices(&self, cx: &App) -> Vec<HostChoice> {
        choices(self.link.as_ref(), &crate::wsl::current(cx))
    }

    /// The header's "Host" menu, when there's another host to pick.
    pub(super) fn host_menu(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let choices = self.host_choices(cx);
        if choices.len() < 2 {
            return None;
        }
        let current = self.link.as_ref().and_then(link_key).unwrap_or_default();
        let mut options: Vec<_> = choices.into_iter().map(|c| opt(c.key, c.label).desc(c.desc)).collect();
        if !options.iter().any(|o| o.value == current) {
            // The active tab's host isn't one of them (a `--via` command):
            // it's still what's shown.
            options.insert(0, opt(current.clone(), self.host_label()));
        }
        let this = cx.entity().downgrade();
        let footer = MenuFooter {
            label: "Manage hosts…".into(),
            on_click: Rc::new(move |_, cx| {
                let _ = this.update(cx, |v, cx| v.go(Page::Hosts, cx));
            }),
        };
        let this = cx.entity().downgrade();
        let menu = self.select_with("settings-host", "Host", options, &current, Some(footer), cx, move |key: String, _, cx| {
            let _ = this.update(cx, |view, cx| view.switch_host(&key, cx));
        });
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().text_size(px(text::LABEL)).text_color(ui.muted).child("Host"))
                .child(menu)
                .into_any_element(),
        )
    }

    /// Configure the WSL distribution `distro` (the Hosts page).
    pub(super) fn configure_wsl(&mut self, distro: &str, cx: &mut Context<'_, Self>) {
        let key = key_of(&HostRef::Wsl(distro.to_string()).endpoint());
        if self.switch_host(&key, cx) {
            self.go(Page::Shell, cx);
        }
    }

    /// Switch to the host `key` names ([`choices`]), connecting off the UI
    /// thread. False when it can't now (unfinished changes for the current
    /// host, or no such host).
    pub(super) fn switch_host(&mut self, key: &str, cx: &mut Context<'_, Self>) -> bool {
        if self.link.as_ref().and_then(link_key).as_deref() == Some(key) {
            return true;
        }
        let Some(choice) = self.host_choices(cx).into_iter().find(|c| c.key == key) else { return false };
        if self.holds_host() {
            let t = Toast::warning(format!("Apply or discard the changes on {} first", self.host_label()))
                .body(format!("Then switch to {}.", choice.label))
                .key("settings.host");
            toast::show(cx, t);
            return false;
        }
        let HostChoice { label, endpoint, .. } = choice;
        // A host without a connection yet gets the same exchange as a new
        // tab on it (the shared config, missing tools).
        let fresh = hosts::pool::live(&endpoint).is_none();
        let wsl = match &endpoint {
            Endpoint::Wsl(t) => Some(t.host.clone()),
            _ => None,
        };
        let id = toast::show(cx, Toast::loading(format!("Connecting to {label}…")).key("settings.host"));
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { crate::connect::open_host(endpoint) }).await;
            let _ = this.update(cx, |view, cx| match res {
                Ok((conn, restarted)) => {
                    match restarted {
                        Some(r) => toast::update(cx, id, crate::connect::restart_toast(r).key("settings.host")),
                        None => toast::dismiss(cx, id),
                    }
                    let link = HostLink::Daemon(conn);
                    if fresh {
                        crate::shared_sync::on_connect(link.clone(), crate::shared_sync::InstallSync::None, cx);
                    }
                    view.use_link(Some(link), cx);
                }
                Err(e) => {
                    log::info!("settings: couldn't reach {label}: {e:#}");
                    let mut t = Toast::error(format!("Couldn't reach goattyd on {label}")).body(format!("{e:#}")).key("settings.host");
                    if let Some(distro) = wsl {
                        // A tab asks what to do (install, update, plain WSL).
                        t = t.action("Open a tab there", move |_, cx| crate::wsl::connect(cx, &distro));
                    }
                    toast::update(cx, id, t);
                }
            });
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goatty_client::wsl::Distro;

    #[test]
    fn offers_this_computer_and_every_distribution() {
        let distros =
            [Distro { name: "Ubuntu".into(), default: true, version: 2 }, Distro { name: "Old".into(), default: false, version: 1 }];
        let c = choices(None, &distros);
        let keys: Vec<_> = c.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys[0], "local");
        assert!(keys.contains(&"wsl:Ubuntu") && keys.contains(&"wsl:Old"), "{keys:?}");
        let ubuntu = c.iter().find(|c| c.key == "wsl:Ubuntu").unwrap();
        assert_eq!(ubuntu.label, "Ubuntu (WSL)");
        assert!(matches!(&ubuntu.endpoint, Endpoint::Wsl(t) if t.host == "Ubuntu"));
        assert_eq!(c.iter().find(|c| c.key == "wsl:Old").unwrap().desc, "WSL 1 distribution");
    }

    #[test]
    fn a_distributions_key_matches_its_connection() {
        assert_eq!(key_of(&Endpoint::wsl("Ubuntu", None)), key_of(&HostRef::Wsl("Ubuntu".into()).endpoint()));
        assert_ne!(key_of(&Endpoint::wsl("Ubuntu", Some("/opt/goattyd"))), "wsl:Ubuntu");
    }
}
