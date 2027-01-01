//! Setting up a host's shell from the GUI (#40): installing goatty's
//! built-in tools with progress, and offering that when a tab connects to
//! a host that's missing them. The work happens on the host
//! (`goatty_shell::setup`, through its goattyd or in-process with
//! `--local`); the welcome window and the Troubleshooting page use the same
//! pieces.
//!
//! The offer is a sticky toast, once per host per run, unless the user
//! chose "Don't ask again" (the host's `goatty-setup --dismiss` marker).
//! A host without zsh, which goatty's shell runs on, gets a toast that says
//! how to install it first, under the same rules.
//! Showing it also tells the host, so the hint in new shells stays quiet.
//! Both go away when the host has what was missing (installed on the
//! Troubleshooting page, in another window, with `goatty-setup`).
//!
//! Only missing tools are offered. goatty's own copies that are older than
//! the versions this goatty pins (after goatty or a host's goattyd was
//! updated) are updated without asking, like goattyd itself: the user
//! chose those tools already, and only a failure shows a toast.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use goatty_shell::requirement::Requirement;
use goatty_shell::setup::{self, Status, Tool};
use gpui::{App, AsyncApp, Global};

use crate::settings_window::{self, HostLink, Page};
use crate::toast::{self, Toast};

/// One tool's install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Waiting,
    Running,
    Done,
    Failed(String),
}

/// Installing a few tools, one at a time.
#[derive(Debug, Clone)]
pub struct Progress {
    /// (id, name, state)
    pub tools: Vec<(String, String, Step)>,
    /// All done (and shells asked to reload).
    pub finished: bool,
}

impl Progress {
    pub fn new<'a>(tools: impl IntoIterator<Item = &'a Tool>) -> Self {
        Self { tools: tools.into_iter().map(|t| (t.id.clone(), t.name.clone(), Step::Waiting)).collect(), finished: false }
    }

    pub fn done(&self) -> usize {
        self.tools.iter().filter(|t| t.2 == Step::Done).count()
    }

    pub fn failures(&self) -> Vec<String> {
        self.tools.iter().filter_map(|(_, _, s)| if let Step::Failed(e) = s { Some(e.clone()) } else { None }).collect()
    }

    /// The tool being installed now, as (position from 1, name).
    pub fn current(&self) -> Option<(usize, &str)> {
        self.tools.iter().position(|t| t.2 == Step::Running).map(|i| (i + 1, self.tools[i].1.as_str()))
    }

    /// "Installing fzf… (2 of 3)".
    pub fn status_line(&self) -> String {
        match self.current() {
            Some((i, name)) => format!("Installing {name}… ({i} of {})", self.tools.len()),
            None => "Installing…".into(),
        }
    }

    /// "Installing fzf (2/3)…".
    pub fn compact_status(&self) -> String {
        match self.current() {
            Some((i, name)) => format!("Installing {name} ({i}/{})…", self.tools.len()),
            None => "Finishing install…".into(),
        }
    }
}

/// "Starship", "Starship and fzf", "Starship, fzf and fzf-tab",
/// "Starship, fzf and 2 more".
pub fn names(list: &[&str]) -> String {
    match list {
        [] => String::new(),
        [a] => (*a).to_owned(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

/// Install `progress.tools` on the host one by one, calling `report` after
/// each change, then ask the host's running shells to reload so they pick
/// the tools up right away (an idle prompt restarts at once).
pub async fn install(link: HostLink, mut progress: Progress, cx: &mut AsyncApp, report: impl Fn(&Progress, &mut App)) -> Progress {
    for i in 0..progress.tools.len() {
        progress.tools[i].2 = Step::Running;
        cx.update(|cx| report(&progress, cx));
        let (l, id) = (link.clone(), progress.tools[i].0.clone());
        let result = cx.background_executor().spawn(async move { l.shell(setup::Request::Install { tools: vec![id] }) }).await;
        progress.tools[i].2 = match result {
            Ok(setup::Reply::Installed(r)) if r.failed == 0 => Step::Done,
            Ok(setup::Reply::Installed(r)) => Step::Failed(r.lines.join(" ")),
            Ok(other) => Step::Failed(format!("unexpected reply from the host: {other:?}")),
            Err(e) => Step::Failed(format!("{e:#}")),
        };
    }
    if progress.done() > 0 {
        let l = link.clone();
        if let Err(e) = cx.background_executor().spawn(async move { l.reload_shells() }).await {
            log::warn!("installed shell tools, but couldn't reload the shells: {e:#}");
        }
    }
    progress.finished = true;
    cx.update(|cx| {
        report(&progress, cx);
        toast::recheck(cx);
    });
    progress
}

/// Hosts already asked in this run (by label).
#[derive(Default)]
struct Asked(HashSet<String>);

impl Global for Asked {}

/// Remember that `link`'s host was asked; `false` if it already was.
pub fn mark_asked(link: &HostLink, cx: &mut App) -> bool {
    cx.default_global::<Asked>().0.insert(link.label())
}

fn toast_key(link: &HostLink) -> String {
    format!("shell.setup:{}", link.label())
}

/// A tab connected to `link`'s host: if its shell misses goatty's default
/// tools, offer to install them. Once per host per run; never while the
/// welcome window is open (it asks itself), never after "Don't ask again".
/// Hosts whose goattyd is too old for this stay quiet.
pub fn offer(link: HostLink, cx: &mut App) {
    if crate::welcome::is_open(cx) || !mark_asked(&link, cx) {
        return;
    }
    cx.spawn(async move |cx| {
        let l = link.clone();
        let status = match cx.background_executor().spawn(async move { l.shell_status() }).await {
            Ok(s) => s,
            Err(e) => {
                log::info!("not offering the shell setup on {}: {e:#}", link.label());
                return;
            }
        };
        if let Some(r) = status.requirement.clone().filter(|r| r.required && !status.dismissed) {
            cx.update(|cx| show_requirement(link.clone(), r, cx));
        }
        if !status.should_offer() {
            return;
        }
        let updates: Vec<Tool> = status.updates().cloned().collect();
        if !updates.is_empty() {
            cx.update(|cx| update_quietly(link.clone(), updates, cx));
        }
        if status.offer().next().is_none() {
            return;
        }
        if !status.offered {
            let l = link.clone();
            cx.background_executor()
                .spawn(async move {
                    if let Err(e) = l.shell(setup::Request::Offered) {
                        log::warn!("couldn't tell the host the setup was offered: {e:#}");
                    }
                })
                .detach();
        }
        cx.update(|cx| show_offer(link, &status, cx));
    })
    .detach();
}

/// Bring goatty's outdated copies of `tools` to the pinned versions in the
/// background (and reload the host's shells). Quiet unless it fails.
fn update_quietly(link: HostLink, tools: Vec<Tool>, cx: &mut App) {
    let ids: Vec<&str> = tools.iter().map(|t| t.id.as_str()).collect();
    log::info!("updating goatty's shell tools on {}: {}", link.label(), ids.join(", "));
    cx.spawn(async move |cx| {
        let p = install(link.clone(), Progress::new(&tools), cx, |_, _| {}).await;
        cx.update(|cx| {
            if p.done() > 0 {
                refresh_if_active(&link, cx);
            }
            if p.failures().is_empty() {
                log::info!("updated goatty's shell tools on {}", link.label());
            } else {
                toast::show(cx, finish_install_toast(link, &tools, true, &p));
            }
        });
    })
    .detach();
}

/// The host lacks the shell goatty's features run on: how to install it.
fn show_requirement(link: HostLink, r: Requirement, cx: &mut App) {
    let title = if link.is_local() { r.title.clone() } else { format!("{} on {}", r.title, link.label()) };
    let body = match &r.command {
        Some(c) => format!("{} Install it with: {c}", r.why),
        None => r.why.clone(),
    };
    let (dismiss_link, asked) = (link.clone(), link.clone());
    let mut t = Toast::warning(title)
        .body(body)
        .key(format!("shell.requirement:{}", link.label()))
        .sticky()
        .checked_by(move || asked.shell_status().map_or(true, |s| !s.dismissed && s.requirement.is_some_and(|r| r.required)));
    if let Some(c) = r.command {
        t = t.action("Copy command", move |_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(c.clone()));
            toast::show(cx, Toast::success("Copied").body("Run it in a terminal, then open a new tab."));
        });
    }
    t = t.action("Not now", |_, _| {}).action("Don't ask again", move |_, cx| dismiss(dismiss_link.clone(), cx));
    toast::show(cx, t);
}

fn show_offer(link: HostLink, status: &Status, cx: &mut App) {
    let tools: Vec<Tool> = status.offer().cloned().collect();
    if tools.is_empty() {
        return;
    }
    let missing_names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    let bytes: u64 = tools.iter().map(|t| t.download).sum();
    let priv_note = if link.is_windows() { "no administrator rights needed" } else { "no sudo" };
    let title = if link.is_local() { "Finish setting up your shell".to_string() } else { format!("Set up the shell on {}", link.label()) };
    let verb = if tools.len() == 1 { "isn't" } else { "aren't" };
    let body = format!(
        "{} {verb} installed yet. goatty can add them: {}, {priv_note}, nothing outside goatty's folder.",
        names(&missing_names),
        setup::size(bytes)
    );
    let action = "Install";
    let (install_link, dismiss_link, asked) = (link.clone(), link.clone(), link.clone());
    let offered: Vec<String> = tools.iter().map(|t| t.id.clone()).collect();
    let t = Toast::info(title)
        .body(body)
        .key(toast_key(&link))
        .sticky()
        .checked_by(move || asked.shell_status().map_or(true, |s| still_missing(&s, &offered)))
        .action(action, move |_, cx| start_install(install_link.clone(), tools.clone(), cx))
        .action("Not now", |_, _| {})
        .action("Don't ask again", move |_, cx| dismiss(dismiss_link.clone(), cx));
    toast::show(cx, t);
}

/// Whether offering `tools` (ids) still makes sense on a host with `status`.
fn still_missing(status: &Status, tools: &[String]) -> bool {
    status.should_offer() && status.offer().any(|t| tools.contains(&t.id))
}

/// "Don't ask again": the host remembers (no offer, no shell hint).
pub fn dismiss(link: HostLink, cx: &mut App) {
    cx.spawn(async move |cx| {
        let l = link.clone();
        let result = cx.background_executor().spawn(async move { l.shell(setup::Request::Dismiss) }).await;
        cx.update(|cx| {
            let t = match result {
                Ok(_) => Toast::info("goatty won't ask again")
                    .body("Install or update tools any time from Settings → Troubleshooting, or with goatty-setup in a shell.")
                    .action("Troubleshooting", |_, cx| settings_window::open_at(cx, Some(Page::Troubleshooting))),
                Err(e) => Toast::error("Couldn't save that").body(format!("{e:#}")),
            };
            toast::show(cx, t.key(toast_key(&link)));
        });
    })
    .detach();
}

fn refresh_if_active(link: &HostLink, cx: &mut App) {
    if cx.try_global::<crate::settings_window::HostLinkGlobal>().and_then(|g| g.0.as_ref()).is_some_and(|g| g.same(link)) {
        crate::plugin_commands::refresh(cx);
        crate::snippets::refresh(cx);
    }
}

fn finish_install_toast(link: HostLink, tools: &[Tool], only_updates: bool, p: &Progress) -> Toast {
    let key = toast_key(&link);
    let failures = p.failures();
    let done: Vec<&str> = p.tools.iter().filter(|t| t.2 == Step::Done).map(|t| t.1.as_str()).collect();
    let past = if only_updates { "Updated" } else { "Installed" };
    let t = if failures.is_empty() {
        Toast::success(format!("{past} {}", names(&done)))
            .body("Your shells reload with them at their next idle prompt; new tabs have them right away.")
    } else {
        let retry: Vec<Tool> = tools.iter().filter(|t| p.tools.iter().any(|(id, _, s)| id == &t.id && *s != Step::Done)).cloned().collect();
        Toast::error(if done.is_empty() {
            if only_updates { "Couldn't update the tools".to_string() } else { "Couldn't install the tools".to_string() }
        } else {
            format!("{past} {}, but not everything", names(&done))
        })
        .body(failures.join("\n"))
        .action("Retry", move |_, cx| start_install(link.clone(), retry.clone(), cx))
    };
    t.key(key).action("Troubleshooting", |_, cx| settings_window::open_at(cx, Some(Page::Troubleshooting)))
}

struct ManagedInstall {
    link: HostLink,
    tools: Vec<Tool>,
    only_updates: bool,
    progress: Progress,
    toast: Option<toast::ToastId>,
    draining: bool,
}

/// Background shell-tool install that reports into onboarding and can hand off
/// progress to a workspace toast if onboarding closes mid-install.
#[derive(Clone)]
pub struct InstallTask {
    state: Rc<RefCell<ManagedInstall>>,
}

impl InstallTask {
    /// Start installing `tools` in the background, reporting progress to `on_update`.
    pub fn start_managed(link: HostLink, tools: Vec<Tool>, cx: &mut App, on_update: impl Fn(&Progress, &mut App) + 'static) -> Self {
        let only_updates = !tools.is_empty() && tools.iter().all(|t| t.outdated().is_some());
        let progress = Progress::new(&tools);
        let state = Rc::new(RefCell::new(ManagedInstall { link, tools, only_updates, progress, toast: None, draining: false }));
        let task = Self { state: state.clone() };
        cx.spawn(async move |cx| {
            loop {
                let next = cx.update(|cx| {
                    let next_idx = state.borrow().progress.tools.iter().position(|t| t.2 == Step::Waiting);
                    let (snap, toast, key, next) = {
                        let mut s = state.borrow_mut();
                        let next = match next_idx {
                            Some(idx) => {
                                s.progress.tools[idx].2 = Step::Running;
                                Some((idx, s.link.clone(), s.progress.tools[idx].0.clone()))
                            }
                            None => {
                                s.draining = true;
                                None
                            }
                        };
                        (s.progress.clone(), s.toast, toast_key(&s.link), next)
                    };
                    on_update(&snap, cx);
                    if let Some(tid) = toast {
                        toast::update(cx, tid, Toast::loading(snap.status_line()).key(key));
                    }
                    next
                });
                let Some((idx, link, id)) = next else { break };
                let result = cx.background_executor().spawn(async move { link.shell(setup::Request::Install { tools: vec![id] }) }).await;
                let step = match result {
                    Ok(setup::Reply::Installed(r)) if r.failed == 0 => Step::Done,
                    Ok(setup::Reply::Installed(r)) => Step::Failed(r.lines.join(" ")),
                    Ok(other) => Step::Failed(format!("unexpected reply from the host: {other:?}")),
                    Err(e) => Step::Failed(format!("{e:#}")),
                };
                state.borrow_mut().progress.tools[idx].2 = step;
            }
            let (link, any_done) = {
                let s = state.borrow();
                (s.link.clone(), s.progress.done() > 0)
            };
            if any_done && let Err(e) = cx.background_executor().spawn(async move { link.reload_shells() }).await {
                log::warn!("installed shell tools, but couldn't reload the shells: {e:#}");
            }
            cx.update(|cx| {
                let (link, tools, only_updates, snap, toast) = {
                    let mut s = state.borrow_mut();
                    s.progress.finished = true;
                    (s.link.clone(), s.tools.clone(), s.only_updates, s.progress.clone(), s.toast)
                };
                on_update(&snap, cx);
                if snap.done() > 0 {
                    refresh_if_active(&link, cx);
                }
                if let Some(tid) = toast {
                    toast::update(cx, tid, finish_install_toast(link, &tools, only_updates, &snap));
                }
                toast::recheck(cx);
            });
        })
        .detach();
        task
    }

    pub fn progress(&self) -> Progress {
        self.state.borrow().progress.clone()
    }

    /// Queue extra tools onto an active install before it finishes.
    /// Returns `false` if the task is already finalizing or finished.
    pub fn enqueue(&self, extra: Vec<Tool>, cx: &mut App) -> bool {
        let mut s = self.state.borrow_mut();
        if s.draining || s.progress.finished {
            return false;
        }
        for t in extra {
            if !s.progress.tools.iter().any(|(id, _, _)| id == &t.id) {
                if t.outdated().is_none() {
                    s.only_updates = false;
                }
                s.progress.tools.push((t.id.clone(), t.name.clone(), Step::Waiting));
                s.tools.push(t);
            }
        }
        if let Some(tid) = s.toast {
            toast::update(cx, tid, Toast::loading(s.progress.status_line()).key(toast_key(&s.link)));
        }
        true
    }

    /// Hand off ongoing install progress to a workspace toast.
    pub fn handoff_to_toast(&self, cx: &mut App) {
        let (link, status, finished, has_toast) = {
            let s = self.state.borrow();
            (s.link.clone(), s.progress.status_line(), s.progress.finished, s.toast.is_some())
        };
        if finished || has_toast {
            return;
        }
        let tid = toast::show(cx, Toast::loading(status).key(toast_key(&link)));
        self.state.borrow_mut().toast = Some(tid);
    }
}

/// Install `tools` with a toast showing the progress and the result.
pub fn start_install(link: HostLink, tools: Vec<Tool>, cx: &mut App) {
    let key = toast_key(&link);
    let only_updates = !tools.is_empty() && tools.iter().all(|t| t.outdated().is_some());
    let progress = Progress::new(&tools);
    let id = toast::show(cx, Toast::loading(progress.status_line()).key(key.clone()));
    cx.spawn(async move |cx| {
        let k = key.clone();
        let active_link = link.clone();
        let p = install(link.clone(), progress, cx, move |p, cx| {
            if !p.finished {
                toast::update(cx, id, Toast::loading(p.status_line()).key(k.clone()));
            }
        })
        .await;
        cx.update(|cx| {
            if p.done() > 0 {
                refresh_if_active(&active_link, cx);
            }
            toast::update(cx, id, finish_install_toast(link, &tools, only_updates, &p));
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_names_like_a_sentence() {
        assert_eq!(names(&[]), "");
        assert_eq!(names(&["Starship"]), "Starship");
        assert_eq!(names(&["Starship", "fzf"]), "Starship and fzf");
        assert_eq!(names(&["A", "B", "C"]), "A, B and C");
        assert_eq!(names(&["A", "B", "C", "D"]), "A, B and 2 more");
    }

    fn tool(id: &str) -> Tool {
        Tool {
            id: id.into(),
            name: id.to_uppercase(),
            summary: String::new(),
            enabled: true,
            default_install: true,
            location: setup::ToolLocation::Missing,
            download: 0,
            version: String::new(),
            unavailable: None,
            too_old: None,
        }
    }

    #[test]
    fn an_offer_holds_while_one_of_its_tools_is_missing() {
        let offered = ["a".to_string(), "b".to_string()];
        let mut s = Status { managed: true, tools: vec![tool("a"), tool("b"), tool("c")], ..Status::default() };
        assert!(still_missing(&s, &offered));
        s.tools[0].enabled = false;
        assert!(still_missing(&s, &offered), "b still is");
        s.tools.remove(1);
        assert!(!still_missing(&s, &offered), "only one it didn't offer");
        let dismissed = Status { managed: true, dismissed: true, tools: vec![tool("a")], ..Status::default() };
        assert!(!still_missing(&dismissed, &offered));
    }

    #[test]
    fn progress_reports_the_running_tool() {
        let (a, b) = (tool("a"), tool("b"));
        let mut p = Progress::new([&a, &b]);
        p.tools[0].2 = Step::Done;
        p.tools[1].2 = Step::Running;
        assert_eq!(p.status_line(), "Installing B… (2 of 2)");
        assert_eq!(p.compact_status(), "Installing B (2/2)…");
        p.tools[1].2 = Step::Failed("no network".into());
        assert_eq!((p.done(), p.failures()), (1, vec!["no network".to_string()]));
    }
}
