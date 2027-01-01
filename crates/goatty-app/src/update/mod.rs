//! goatty's own updates (#438).
//!
//! A few minutes after start and then twice a day, the app reads the latest
//! release's `SHA256SUMS` ([`release`]). When it's newer than this goatty,
//! what happens depends on how goatty was installed ([`install::detect`]) and
//! on `updates.mode`:
//!
//! * goatty installed itself and installing interrupts nothing (Linux
//!   archive, macOS app): with `install` it installs in the background and
//!   offers **Restart**; with `notify` it offers **Install**.
//! * The Windows installer quits goatty and ends the sessions, so goatty
//!   always asks (**Install and restart**).
//! * A package manager owns goatty: a toast says how to update with it.
//! * Builds from source never look.
//!
//! `updates.channel = pre_release` also takes release candidates (#489).
//! Leaving that channel while on a pre-release asks whether to go back to
//! the latest full release now or keep this one until the next release
//! ([`left_pre_releases`]).
//!
//! goatty may be replaced while it runs, by the package manager it told the
//! user about, `goatty update` or another goatty ([`install::replaced_by`]).
//! Then the thing to do is restart, and goatty says that instead of telling
//! about the release. Once a release was told, the file is watched, so the
//! notification turns into **Restart** by itself.
//!
//! Each release is told once per run of the app. "goatty: Check for updates"
//! in the palette, the About page and `goatty update` look right away, also
//! with `updates.mode = off`.

pub mod install;
pub mod release;

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use goatty_config::{UpdateChannel, UpdateMode};
use gpui::{App, AsyncApp, Global};
use semver::Version;

use self::install::{Install, Installed};
use self::release::Release;
use crate::settings::AppSettings;
use crate::toast::{self, Toast};

/// Look this often.
const CHECK_EVERY: Duration = Duration::from_secs(12 * 3600);
/// How often the timer looks whether a check is due.
const TICK: Duration = Duration::from_secs(3600);
/// Leave the first minutes after start to connecting and the first prompt.
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(3 * 60);
/// How often to look whether the release told about was installed meanwhile.
const WATCH_EVERY: Duration = Duration::from_secs(10);
const TOAST_KEY: &str = "app.update";

#[derive(Default)]
struct State {
    ready: bool,
    last_check: Option<Instant>,
    /// A check or an install is running.
    busy: bool,
    /// Installed since this goatty started, by it or by others: the next
    /// start of goatty runs it.
    installed: Option<Version>,
    /// Waiting for the release told about to be installed ([`watch`]).
    watching: bool,
    /// Releases already told about.
    told: HashSet<Version>,
}

impl Global for State {}

/// What the About page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Idle,
    Busy,
    /// Installed: restart goatty to use it.
    Installed(Version),
}

pub fn status(cx: &App) -> Status {
    match cx.try_global::<State>() {
        Some(State { installed: Some(v), .. }) => Status::Installed(v.clone()),
        Some(State { busy: true, .. }) => Status::Busy,
        _ => Status::Idle,
    }
}

pub fn init(cx: &mut App) {
    cx.set_global(State::default());
    cx.spawn(async move |cx: &mut AsyncApp| {
        // The Windows installer from the last update reports through a file.
        let failed = cx
            .background_executor()
            .spawn(async {
                install::remember_own_exe();
                install::detected();
                install::take_msi_failure()
            })
            .await;
        if let Some((code, log)) = failed {
            cx.update(|cx| {
                toast::show(
                    cx,
                    Toast::error("goatty's update didn't install")
                        .body(format!("The Windows installer stopped with code {code}. Its log is {}", log.display()))
                        .key(TOAST_KEY),
                )
            });
        }
        cx.background_executor().timer(FIRST_CHECK_AFTER).await;
        cx.update(|cx| {
            cx.global_mut::<State>().ready = true;
            scheduled_check(cx);
        });
        loop {
            cx.background_executor().timer(TICK).await;
            cx.update(scheduled_check);
        }
    })
    .detach();
}

fn mode(cx: &App) -> UpdateMode {
    cx.global::<AppSettings>().client.updates.mode
}

fn channel(cx: &App) -> UpdateChannel {
    cx.global::<AppSettings>().client.updates.channel
}

fn scheduled_check(cx: &mut App) {
    let state = cx.global::<State>();
    if !state.ready || state.busy || state.installed.is_some() || state.last_check.is_some_and(|t| t.elapsed() < CHECK_EVERY) {
        return;
    }
    if mode(cx) == UpdateMode::Off {
        return;
    }
    check(cx, false);
}

/// Look for a new release now (the palette, the About page).
pub fn check_now(cx: &mut App) {
    if let Some(v) = cx.global::<State>().installed.clone() {
        toast::show(cx, installed_toast(&v));
        return;
    }
    if cx.global::<State>().busy {
        return;
    }
    check(cx, true);
}

/// `manual`: the user asked, so say what happened either way.
fn check(cx: &mut App, manual: bool) {
    let state = cx.global_mut::<State>();
    state.busy = true;
    state.last_check = Some(Instant::now());
    cx.refresh_windows();
    let loading = manual.then(|| toast::show(cx, Toast::loading("Checking for updates…").key(TOAST_KEY)));
    let channel = channel(cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let found = cx
            .background_executor()
            .spawn(async move {
                let install = install::detected().clone();
                if install == Install::Dev {
                    return Ok((install, None));
                }
                let cache = install::work_dir()?;
                let release = Release::newest(&goatty_plugin::fetch::Curl { cache }, channel)?;
                anyhow::Ok((install, Some((release, install::replaced_by()))))
            })
            .await;
        cx.update(|cx| {
            cx.global_mut::<State>().busy = false;
            cx.refresh_windows();
            let done = |cx: &mut App, t: Toast| match loading {
                Some(id) => toast::update(cx, id, t),
                None => {
                    toast::show(cx, t);
                }
            };
            match found {
                Err(e) => {
                    log::info!("update check: {e:#}");
                    if manual {
                        done(cx, Toast::error("Couldn't check for updates").body(format!("{e:#}")).key(TOAST_KEY));
                    }
                }
                Ok((_, None)) => {
                    if manual {
                        done(cx, Toast::info("This goatty is built from source").body("Update it with git and cargo.").key(TOAST_KEY));
                    }
                }
                // Restarting comes first, also with a newer one out by now.
                Ok((_, Some((_, Some(v))))) => {
                    cx.global_mut::<State>().installed = Some(v.clone());
                    done(cx, installed_toast(&v));
                }
                Ok((install, Some((release, _)))) => {
                    if !release.is_newer() {
                        if manual {
                            done(
                                cx,
                                Toast::success("goatty is up to date")
                                    .body(format!("{} is the latest release.", release::current()))
                                    .key(TOAST_KEY),
                            );
                        }
                        return;
                    }
                    let new = cx.global_mut::<State>().told.insert(release.version.clone());
                    if !manual && !new {
                        return;
                    }
                    if install.can_install() && !install.ends_sessions() && mode(cx) == UpdateMode::Install && !manual {
                        start_install(cx, install, release, false);
                    } else {
                        done(cx, release_toast(&install, &release, channel));
                        watch(cx);
                    }
                }
            }
        });
    })
    .detach();
}

/// A notification says what to install: look whether it was, until then.
/// The notification makes way for "goatty 0.5.0 is installed".
fn watch(cx: &mut App) {
    let state = cx.global_mut::<State>();
    if std::mem::replace(&mut state.watching, true) {
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor().timer(WATCH_EVERY).await;
            let found = cx.background_executor().spawn(async { install::replaced_by() }).await;
            let over = cx.update(|cx| {
                let state = cx.global_mut::<State>();
                // Installing it here reports by itself.
                if state.installed.is_none()
                    && !state.busy
                    && let Some(v) = found
                {
                    log::info!("goatty {v} was installed over this one");
                    state.installed = Some(v.clone());
                    toast::show(cx, installed_toast(&v));
                    toast::recheck(cx);
                    cx.refresh_windows();
                }
                let state = cx.global_mut::<State>();
                state.watching = state.installed.is_none();
                !state.watching
            });
            if over {
                return;
            }
        }
    })
    .detach();
}

/// Whether nothing was installed over this goatty yet.
fn nothing_installed(cx: &App) -> bool {
    cx.try_global::<State>().is_none_or(|s| s.installed.is_none())
}

/// The channel went from pre-releases back to stable (the About page). On a
/// pre-release, ask whether to go back to the latest full release now or
/// keep this goatty until the next release is out (the stable channel
/// takes it then by itself).
pub fn left_pre_releases(cx: &mut App) {
    if release::current().pre.is_empty() || cx.global::<State>().busy || !nothing_installed(cx) {
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let found = cx
            .background_executor()
            .spawn(async {
                let install = install::detected().clone();
                if install == Install::Dev {
                    return Ok(None);
                }
                let release = Release::latest(&goatty_plugin::fetch::Curl { cache: install::work_dir()? })?;
                anyhow::Ok(Some((install, release)))
            })
            .await;
        cx.update(|cx| match found {
            Ok(None) => {}
            // A full release that is newer is out: the usual update.
            Ok(Some((_, release))) if release.is_newer() => check_now(cx),
            Ok(Some((install, release))) => {
                toast::show(cx, back_to_release_toast(&install, &release));
                watch(cx);
            }
            Err(e) => {
                toast::show(cx, Toast::error("Couldn't look up the latest release").body(format!("{e:#}")).key(TOAST_KEY));
            }
        });
    })
    .detach();
}

/// "Go back to goatty 0.4.3?" from a pre-release.
fn back_to_release_toast(install: &Install, release: &Release) -> Toast {
    let current = release::current();
    let v = &release.version;
    let t = Toast::info(format!("Go back to goatty {v}?")).key(TOAST_KEY).duration(Duration::from_secs(60)).while_true(nothing_installed);
    let keep = format!("Keep {current}");
    match install {
        // The Windows installer refuses an older version over a newer one.
        Install::Msi => {
            let url = release.notes_url();
            t.body(format!(
                "You have the pre-release {current}. Windows can't install an older goatty over a newer one: to go back now, uninstall goatty and install {v} from its release page. Otherwise goatty keeps {current} until the next release is out."
            ))
            .action("Release page", move |_, cx| crate::links::open_external_url(&url, cx))
            .action(keep, |_, _| {})
        }
        _ if install.can_install() => {
            let (i, r) = (install.clone(), release.clone());
            t.body(format!(
                "You have the pre-release {current}. Go back to {v}, the latest release, now, or keep {current} until the next release is out. Your sessions keep running."
            ))
            .action(format!("Go back to {v}"), move |_, cx| start_install(cx, i.clone(), r.clone(), true))
            .action(keep, |_, _| {})
        }
        // goatty-prerelease-bin moves on to the next pre-release by itself.
        Install::Managed(m @ install::Manager::AurPrerelease) => with_copy(
            t.body(format!(
                "You have the pre-release {current} from goatty-prerelease-bin, which also installs the next pre-releases. To get full releases only, replace it with goatty-bin, for example: {}",
                m.command(UpdateChannel::Stable)
            ))
            .sticky(),
            m.copyable_command(UpdateChannel::Stable),
        ),
        Install::Managed(_) => t.body(format!(
            "You have the pre-release {current}. To go back now, install {v} with your package manager; otherwise goatty keeps {current} until the next release is out."
        )),
        _ => {
            let url = release.notes_url();
            t.body(format!(
                "You have the pre-release {current}. Download {v} from its release page to go back now, or keep {current} until the next release is out."
            ))
            .action("Download", move |_, cx| crate::links::open_external_url(&url, cx))
            .action(keep, |_, _| {})
        }
    }
}

/// `t` with a "Copy command" button for `command`, if there is one.
fn with_copy(t: Toast, command: Option<&'static str>) -> Toast {
    let Some(command) = command else { return t };
    t.action("Copy command", move |_, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(command.to_string()));
        toast::show(cx, Toast::success("Copied command").body(command).key("app.update.copy"));
    })
}

/// "goatty 0.5.0 is out", with what to do about it, on `channel`.
fn release_toast(install: &Install, release: &Release, channel: UpdateChannel) -> Toast {
    let title = format!("goatty {} is out", release.version);
    let notes = release.notes_url();
    let whats_new = move |_: &mut gpui::Window, cx: &mut App| crate::links::open_external_url(&notes, cx);
    let current = release::current();
    let t = Toast::info(title).key(TOAST_KEY).duration(Duration::from_secs(30)).while_true(nothing_installed);
    match install {
        _ if install.can_install() => {
            let (label, body) = if install.ends_sessions() {
                (
                    "Install and restart",
                    format!(
                        "You have {current}. Installing quits goatty and ends the shells in your sessions; goatty starts again afterwards."
                    ),
                )
            } else {
                ("Install", format!("You have {current}. Your sessions keep running."))
            };
            let (i, r) = (install.clone(), release.clone());
            t.body(body).action(label, move |_, cx| start_install(cx, i.clone(), r.clone(), true)).action("What's new", whats_new)
        }
        // The update happens outside goatty: stay until dismissed, with the command to copy.
        Install::Managed(m) => with_copy(t.body(format!("You have {current}. {}.", m.how(channel))).sticky(), m.copyable_command(channel))
            .action("What's new", whats_new),
        _ => {
            let url = release.notes_url();
            t.body(format!("You have {current}. Download the new version from its release page."))
                .action("Download", move |_, cx| crate::links::open_external_url(&url, cx))
        }
    }
}

fn installed_toast(v: &Version) -> Toast {
    let body = if cfg!(windows) { "Restart goatty to use it." } else { "Restart goatty to use it; your sessions keep running." };
    Toast::success(format!("goatty {v} is installed"))
        .body(body)
        .key(TOAST_KEY)
        .duration(Duration::from_secs(60))
        .action("Restart", |_, cx| restart(cx))
}

/// Download and install `release`. `shown`: the user asked, so show progress.
fn start_install(cx: &mut App, install: Install, release: Release, shown: bool) {
    let state = cx.global_mut::<State>();
    if state.busy {
        return;
    }
    state.busy = true;
    cx.refresh_windows();
    let version = release.version.clone();
    let title = format!("Installing goatty {version}…");
    let id = shown.then(|| toast::show(cx, Toast::loading(title.clone()).key(TOAST_KEY)));
    let bytes = Arc::new(AtomicU64::new(0));
    let (tx, rx) = flume::bounded(1);
    {
        let bytes = bytes.clone();
        let release = release.clone();
        let install = install.clone();
        std::thread::Builder::new()
            .name("goatty-update".into())
            .spawn(move || {
                let r = install::install(&install, &release, true, &mut |n| {
                    bytes.store(n, Ordering::Relaxed);
                    true
                });
                let _ = tx.send(r);
            })
            .ok();
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            match rx.try_recv() {
                Ok(r) => break r,
                Err(flume::TryRecvError::Disconnected) => break Err(anyhow::anyhow!("the update stopped")),
                Err(flume::TryRecvError::Empty) => {}
            }
            if let Some(id) = id {
                let mb = bytes.load(Ordering::Relaxed) as f64 / (1024. * 1024.);
                cx.update(|cx| toast::update(cx, id, Toast::loading(title.clone()).body(format!("Downloaded {mb:.1} MB")).key(TOAST_KEY)));
            }
        };
        cx.update(|cx| {
            cx.global_mut::<State>().busy = false;
            cx.refresh_windows();
            let t = match result {
                Ok(Installed::Ready) => {
                    cx.global_mut::<State>().installed = Some(version.clone());
                    installed_toast(&version)
                }
                Ok(Installed::AfterExit) => {
                    // The helper runs the installer once goatty has quit.
                    cx.quit();
                    return;
                }
                Err(e) => {
                    log::warn!("update to {version}: {e:#}");
                    let notes = release.notes_url();
                    Toast::error(format!("Couldn't install goatty {version}"))
                        .body(format!("{e:#}"))
                        .key(TOAST_KEY)
                        .action("Release page", move |_, cx| crate::links::open_external_url(&notes, cx))
                }
            };
            match id {
                Some(id) => toast::update(cx, id, t),
                None => {
                    toast::show(cx, t);
                }
            }
        });
    })
    .detach();
}

/// Quit and start goatty again: after an update, the new version. Sessions
/// live in goattyd, and the windows come back (`workspace.on_launch`).
pub fn restart(cx: &mut App) {
    match install::relaunch_after_exit() {
        Ok(()) => cx.quit(),
        Err(e) => {
            toast::show(cx, Toast::error("Couldn't restart goatty").body(format!("{e:#}")).key(TOAST_KEY));
        }
    }
}

/// `goatty update [--check] [--yes]`, on the `updates.channel` of the
/// client settings.
pub fn cli(check_only: bool, yes: bool) -> anyhow::Result<()> {
    let install = install::detected().clone();
    let current = release::current();
    goatty_config::say!("goatty {current} ({})", install.describe());
    let channel = goatty_config::load_client().value.updates.channel;
    let release = Release::newest(&goatty_plugin::fetch::Curl { cache: install::work_dir()? }, channel)?;
    if !release.is_newer() {
        goatty_config::say!("goatty is up to date: {} is the latest release.", release.version);
        return Ok(());
    }
    goatty_config::say!("goatty {} is out: {}", release.version, release.notes_url());
    if check_only {
        return Ok(());
    }
    match &install {
        Install::Dev => {
            goatty_config::say!("This goatty is built from source: update it with git and cargo.");
            return Ok(());
        }
        Install::Managed(m) => {
            println!("{}.", m.how(channel));
            return Ok(());
        }
        Install::Manual => {
            goatty_config::say!("goatty didn't install this copy: download the new version from the release page.");
            return Ok(());
        }
        _ => {}
    }
    if install.ends_sessions() && install::other_goatty_running() {
        anyhow::bail!(
            "goatty is running, and Windows can't replace a running goatty.exe: install from its window (palette: \"goatty: Check for updates\"), or quit it first"
        );
    }
    if install.ends_sessions()
        && !crate::commands::confirm("Installing stops goattyd, which ends the shells in your goatty sessions. Continue?", yes)?
    {
        goatty_config::say!("Nothing installed.");
        return Ok(());
    }
    let asset = install::asset_for(&install, &release)?;
    goatty_config::say!("Downloading {}…", asset.name);
    match install::install(&install, &release, false, &mut |_| true)? {
        Installed::Ready => {
            goatty_config::say!(
                "Installed goatty {}. The next start of goatty runs it and restarts goattyd, keeping your sessions.",
                release.version
            )
        }
        Installed::AfterExit => goatty_config::say!("The installer starts once this command has exited."),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(v: &str) -> Release {
        let sums = ["x86_64-linux.tar.gz", "aarch64-linux.tar.gz", "universal-macos.zip", "x86_64-windows.msi"]
            .iter()
            .map(|t| format!("{}  goatty-{v}-{t}\n", "a".repeat(64)))
            .collect::<String>();
        Release::parse(&sums).unwrap()
    }

    #[test]
    fn toasts_say_what_to_do() {
        let r = release("9.0.0");
        let stable = UpdateChannel::Stable;
        let t = release_toast(&Install::Archive, &r, stable);
        assert_eq!(t.title.as_ref(), "goatty 9.0.0 is out");
        assert!(t.body.as_ref().is_some_and(|b| b.contains("keep running")), "{:?}", t.body);
        let t = release_toast(&Install::Msi, &r, stable);
        assert!(t.body.as_ref().is_some_and(|b| b.contains("ends the shells")), "{:?}", t.body);
        let t = release_toast(&Install::Managed(install::Manager::Aur), &r, stable);
        assert!(t.body.as_ref().is_some_and(|b| b.contains("paru -Syu goatty-bin")), "{:?}", t.body);
        assert_eq!(t.actions[0].label.as_ref(), "Copy command");
        assert_eq!(t.visible_for(), None, "a package manager's update stays until dismissed");
        // A file to download first: nothing to copy as it is.
        let t = release_toast(&Install::Managed(install::Manager::Deb), &r, stable);
        assert!(t.actions.iter().all(|a| a.label.as_ref() != "Copy command"));
        let t = release_toast(&Install::Manual, &r, stable);
        assert!(t.body.as_ref().is_some_and(|b| b.contains("release page")), "{:?}", t.body);
    }

    #[test]
    fn going_back_from_a_pre_release_asks() {
        let r = release("0.0.1");
        let t = back_to_release_toast(&Install::Archive, &r);
        assert_eq!(t.title.as_ref(), "Go back to goatty 0.0.1?");
        assert!(t.body.as_ref().is_some_and(|b| b.contains("until the next release")), "{:?}", t.body);
        assert_eq!(t.actions[0].label.as_ref(), "Go back to 0.0.1");
        let t = back_to_release_toast(&Install::Msi, &r);
        assert!(t.body.as_ref().is_some_and(|b| b.contains("uninstall")), "{:?}", t.body);
        let t = back_to_release_toast(&Install::Managed(install::Manager::Aur), &r);
        assert!(t.body.as_ref().is_some_and(|b| b.contains("package manager")), "{:?}", t.body);
        let t = back_to_release_toast(&Install::Managed(install::Manager::AurPrerelease), &r);
        assert!(t.body.as_ref().is_some_and(|b| b.contains("paru -S goatty-bin")), "{:?}", t.body);
    }

    /// The AUR has a package per channel: pre-releases come only from goatty-prerelease-bin.
    #[test]
    fn the_aur_names_the_package_for_the_channel() {
        use install::Manager::{Aur, AurPrerelease};
        let rc = release("9.0.0-rc.1");
        let pre = UpdateChannel::PreRelease;
        let t = release_toast(&Install::Managed(Aur), &rc, pre);
        assert!(t.body.as_ref().is_some_and(|b| b.contains("paru -S goatty-prerelease-bin")), "{:?}", t.body);
        let t = release_toast(&Install::Managed(AurPrerelease), &rc, pre);
        assert!(t.body.as_ref().is_some_and(|b| b.contains("paru -Syu goatty-prerelease-bin")), "{:?}", t.body);
        // A full release on the pre-release channel: either package gets it.
        let t = release_toast(&Install::Managed(AurPrerelease), &release("9.0.0"), pre);
        assert!(t.body.as_ref().is_some_and(|b| b.contains("paru -Syu goatty-prerelease-bin")), "{:?}", t.body);
        let t = release_toast(&Install::Managed(AurPrerelease), &release("9.0.0"), UpdateChannel::Stable);
        assert!(t.body.as_ref().is_some_and(|b| b.contains("paru -S goatty-bin")), "{:?}", t.body);
    }
}
