//! Keep the host's prompt colors in sync with the active terminal theme when
//! `prompt.colors.follow_theme` is on.
//!
//! Whenever the committed terminal theme changes — picking a theme in
//! Settings → Appearance, switching desktop dark/light mode, or an external
//! generator like `matugen` rewriting a theme file on disk — this updates the
//! host's prompt colors (via shared config when the host follows it, or
//! directly via [`HostLink`]), regenerates `starship.toml`, and reloads idle
//! running shells so the prompt immediately adopts the new palette.

use goatty_config::{HostSettings, ThemeColors, store};
use gpui::{App, Global};

use crate::settings::AppSettings;
use crate::settings_window::{self, HostLink, HostLinkGlobal};
use crate::shared_sync;

const PROMPT_COLOR_KEYS: &[&str] = &[
    "prompt.colors.follow_theme",
    "prompt.colors.accent",
    "prompt.colors.accent_text",
    "prompt.colors.segment",
    "prompt.colors.surface",
    "prompt.colors.segment_text",
    "prompt.colors.separator",
    "prompt.character.success_color",
    "prompt.modules.directory.color",
];

#[derive(Default)]
struct State {
    last_link: Option<HostLink>,
    last_colors: Option<ThemeColors>,
    generation: u64,
}

impl Global for State {}

/// Observe theme, host-link, and shared-config changes and keep prompt colors
/// following the active theme.
pub fn init(cx: &mut App) {
    cx.observe_global::<AppSettings>(sync).detach();
    cx.observe_global::<HostLinkGlobal>(sync).detach();
    cx.observe_global::<shared_sync::Shared>(sync).detach();
    sync(cx);
}

fn sync(cx: &mut App) {
    let colors = cx.global::<AppSettings>().committed_colors;
    let Some(link) = cx.try_global::<HostLinkGlobal>().and_then(|g| g.0.clone()) else {
        let state = cx.default_global::<State>();
        state.last_link = None;
        state.last_colors = None;
        return;
    };
    if !link.is_connected() {
        return;
    }

    // If the host supports shared config, wait for the initial shared-config
    // exchange to land so we publish through shared_sync rather than writing
    // directly over a synced host's file.
    if link.shares_config() && shared_sync::state(cx).is_none() {
        return;
    }

    let state = cx.default_global::<State>();
    if state.last_link.as_ref().is_some_and(|l| l.same(&link)) && state.last_colors == Some(colors) {
        return;
    }

    if link.shares_config()
        && let Some(shared) = shared_sync::state(cx)
        && let Some(host_id) = shared.id_of(&link)
        && shared.is_local_member()
        && shared.member(&host_id) == Some(true)
    {
        let state = cx.default_global::<State>();
        state.last_link = Some(link);
        state.last_colors = Some(colors);
        state.generation += 1;

        let overridden = shared_sync::overrides_any(&host_id, PROMPT_COLOR_KEYS, cx);
        let scope_host = overridden.then_some(host_id.as_str());
        let Some(before) = shared_sync::resolve(scope_host, &HostSettings::default(), cx) else {
            return;
        };
        let mut after = before.clone();
        if !after.prompt.sync_to_theme(&colors) {
            return;
        }
        let entries = if overridden {
            shared_sync::override_edit(&host_id, &before, &after, cx)
        } else {
            shared_sync::shared_edit(&before, &after, cx)
        };
        match entries {
            Ok(entries) if !entries.is_empty() => {
                log::info!("prompt theme sync: publishing updated prompt colors via shared config");
                shared_sync::publish(entries, cx, |res, cx| {
                    if let Err(e) = res {
                        log::warn!("prompt theme sync: couldn't publish shared prompt colors: {e:#}");
                    } else {
                        settings_window::refresh_host_if_clean(cx);
                    }
                });
            }
            Ok(_) => {}
            Err(e) => log::warn!("prompt theme sync: couldn't build shared edit: {e:#}"),
        }
        return;
    }

    let state = cx.default_global::<State>();
    state.last_link = Some(link.clone());
    state.last_colors = Some(colors);
    state.generation += 1;
    let generation = state.generation;

    cx.spawn(async move |cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                let snap = link.get()?;
                let loaded = store::parse::<HostSettings>(&snap.json);
                let mut next = loaded.value.clone();
                if !next.prompt.sync_to_theme(&colors) {
                    return anyhow::Ok(false);
                }
                let applied = link.set(store::to_json(&next, &loaded.unknown), true)?;
                if applied.applied
                    && !applied.diff.is_empty()
                    && let Err(e) = link.reload_shells()
                {
                    log::warn!("prompt theme sync: couldn't reload shells: {e:#}");
                }
                Ok(applied.applied)
            })
            .await;
        cx.update(|cx| match res {
            Ok(true) => {
                if cx.default_global::<State>().generation == generation {
                    settings_window::refresh_host_if_clean(cx);
                }
            }
            Ok(false) => {}
            Err(e) => log::warn!("prompt theme sync: couldn't sync prompt colors: {e:#}"),
        });
    })
    .detach();
}
