//! The Sync page: the shared shell config (#313, #382, #534). Top to
//! bottom: whether this computer syncs (one sentence, one action),
//! conflicts that need a choice, the hosts and whether they follow, and
//! what waits for you (devices to trust, changes made on a host without a
//! GUI). Which hosts a shell page edits is the "Applies to" picker in its
//! header (`scope.rs`).

use goatty_config::shared::{Key, TrustChange, TrustSide};
use gpui::{AnyElement, Context, FocusHandle, IntoElement, MouseButton, ParentElement, SharedString, Styled, Window, div, prelude::*, px};

use super::SettingsWindow;
use super::hosts::hash;
use super::kit::{self, row, section};
use crate::settings::AppSettings;
use crate::ui::controls::{ButtonKind, Tone, badge, button, button_with, toggle};
use crate::ui::dialog::{Dialog, Size as DialogSize};
use crate::ui::focus;
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, radius, text};

/// The Sync page's own state.
pub struct SyncPage {
    /// Inline direction prompt expanded under a host row when opting into sync (#382).
    pub pending_direction: Option<crate::shared_sync::DirectionChoice>,
    /// Host id currently being inspected for sync differences.
    pub checking_direction: Option<String>,
    /// Bumped by every inspection and by any choice that supersedes one
    /// (Keep separate, turning sync off): a completion whose token is stale
    /// neither shows its panel nor starts a sync.
    pub direction_seq: u64,
    /// The device whose changes are being reviewed before trusting it (the dialog is open).
    pub trust_review: Option<String>,
    pub(super) modal_focus: FocusHandle,
    /// Where focus goes back to when the dialog closes.
    opener: Option<FocusHandle>,
    pub(super) restore: Option<FocusHandle>,
}

impl SyncPage {
    pub fn new(cx: &mut Context<'_, SettingsWindow>) -> Self {
        Self {
            pending_direction: None,
            checking_direction: None,
            direction_seq: 0,
            trust_review: None,
            modal_focus: cx.focus_handle(),
            opener: None,
            restore: None,
        }
    }
}

/// The width of each value column in the trust dialog's table.
const TRUST_VALUE_W: f32 = 168.;

impl SettingsWindow {
    pub(super) fn sync_page(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let state = crate::shared_sync::state(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(28.))
            .child(self.sync_status(ui, cx))
            .children(state.and_then(|s| self.conflicts_section(ui, s, cx)))
            // Search's "Hosts that sync" lands here.
            .child(kit::focus_target(ui, HOSTS, div().child(self.shared_section(ui, cx))))
            .children(state.and_then(|s| self.waiting_section(ui, s, cx)))
            .into_any_element()
    }

    /// Whether this computer syncs, in one sentence, with one action.
    fn sync_status(&self, ui: Ui, cx: &Context<'_, Self>) -> kit::Section {
        use crate::shared_sync;
        let state = shared_sync::state(cx);
        let member = state.is_some_and(shared_sync::Shared::is_local_member);
        let sync_now = |label: &'static str| {
            button_with("shared-sync-now", Some(Icon::Refresh), label, ButtonKind::Normal, ui, |_, cx| shared_sync::sync_now(cx))
        };
        let r = if member {
            let me = state.and_then(|s| s.me.clone());
            let others = state.map_or(0, |s| s.members().into_iter().filter(|id| Some(id) != me.as_ref()).count());
            let title = match others {
                0 => "This computer syncs its shell setup; no other host follows yet".to_string(),
                1 => "This computer syncs its shell setup with 1 host".to_string(),
                n => format!("This computer syncs its shell setup with {n} hosts"),
            };
            row(ui, title).icon(Icon::ArrowLeftRight).desc(WHAT_SYNCS).control(sync_now("Sync all now"))
        } else {
            row(ui, "Not syncing yet")
                .icon(Icon::ArrowLeftRight)
                .desc(WHAT_SYNCS)
                .below(div().text_size(px(text::SMALL)).text_color(ui.muted).child(
                    "To start, turn on This computer below, then each host you want the same setup on. Check hosts looks for \
                     hosts that already share one.",
                ))
                .control(sync_now("Check hosts"))
        };
        let on = cx.global::<AppSettings>().file.value.ssh.background_sync;
        kit::group(ui).child(r).child(
            row(ui, BACKGROUND)
                .desc(if on {
                    "Changes also reach hosts you have no tab on, if goattyd runs there and they need no login from you"
                } else {
                    "Changes wait until you open a tab on a host or sync it here"
                })
                .control(toggle("shared-background-sync", on, ui, |_, cx| {
                    AppSettings::update(cx, |s| s.ssh.background_sync = !s.ssh.background_sync);
                    shared_sync::background::soon(cx);
                })),
        )
    }

    /// Conflicts that need a choice, when there are any.
    fn conflicts_section(&self, ui: Ui, state: &crate::shared_sync::Shared, cx: &Context<'_, Self>) -> Option<kit::Section> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let rows = self.conflict_rows(ui, state, now, cx);
        (!rows.is_empty()).then(|| section(ui, "Conflicts").children(rows))
    }

    /// Devices whose changes wait to be trusted, and changes made on a host
    /// itself (without a GUI) to share or keep there. `None`: nothing waits.
    fn waiting_section(&self, ui: Ui, state: &crate::shared_sync::Shared, cx: &Context<'_, Self>) -> Option<kit::Section> {
        use crate::shared_sync;
        if !state.is_local_member() {
            return None;
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        for id in state.listed() {
            let local = state.doc.local_changes(&id, &state.trust);
            if local.is_empty() {
                continue;
            }
            let label = state.label(&id);
            let paths: Vec<String> = local.iter().map(|p| goatty_config::shared::display_path(p)).collect();
            let (h1, h2) = (id.clone(), id.clone());
            rows.push(
                row(ui, format!("Changed on {label} itself"))
                    .icon(Icon::Server)
                    .desc(paths.join(", "))
                    .control(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(button_with(("shared-share", hash(&id)), None, "Share", ButtonKind::Normal, ui, move |_, cx| {
                                shared_sync::adopt_local_changes(h1.clone(), true, cx)
                            }))
                            .child(button_with(
                                ("shared-keep", hash(&id)),
                                None,
                                format!("Keep on {label} only"),
                                ButtonKind::Normal,
                                ui,
                                move |_, cx| shared_sync::adopt_local_changes(h2.clone(), false, cx),
                            )),
                    )
                    .into_any_element(),
            );
        }
        for u in state.untrusted_devices() {
            let name = u.name.clone().unwrap_or_else(|| goatty_config::shared::short_id(&u.device).to_owned());
            let (d1, d2) = (u.device.clone(), u.device.clone());
            let ignored = state.ignored.contains(&u.device);
            rows.push(
                row(ui, format!("Changes from {name}"))
                    .icon(Icon::TriangleAlert)
                    .desc(format!(
                        "{} change(s) signed by {} ({}) don't apply until you trust it; review shows what would change{}",
                        u.entries,
                        name,
                        goatty_config::shared::short_id(&u.device),
                        if ignored { " · ignored: goatty doesn't ask about it" } else { "" }
                    ))
                    .control(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(button_with(
                                ("shared-trust", hash(&u.device)),
                                None,
                                "Review…",
                                ButtonKind::Primary,
                                ui,
                                self.act_window(cx, move |v, window, cx| v.open_trust_review(d1.clone(), window, cx)),
                            ))
                            .children((!ignored).then(|| {
                                let trust_id = ("shared-trust", hash(&u.device));
                                button_with(
                                    ("shared-ignore", hash(&u.device)),
                                    None,
                                    "Ignore",
                                    ButtonKind::Normal,
                                    ui,
                                    self.act_window(cx, move |v, window, cx| {
                                        focus::hand_over(&v.focus, focus::Handover::Control(trust_id.into()), window, cx);
                                        shared_sync::ignore_device(d2.clone(), cx)
                                    }),
                                )
                            })),
                    )
                    .into_any_element(),
            );
        }
        (!rows.is_empty())
            .then(|| section(ui, "Waiting for you").desc("Changes that only count once you share or trust them").children(rows))
    }

    pub(super) fn trust_modal_open(&self) -> bool {
        self.sync.trust_review.is_some()
    }

    /// Ask before trusting `device`: what would change, and whose settings win.
    pub(super) fn open_trust_review(&mut self, device: String, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.sync.opener = window.focused(cx);
        window.focus(&self.sync.modal_focus, cx);
        self.sync.trust_review = Some(device);
        cx.notify();
    }

    pub(super) fn close_trust_review(&mut self, cx: &mut Context<'_, Self>) {
        if self.sync.trust_review.take().is_none() {
            return;
        }
        self.sync.restore = Some(self.sync.opener.take().unwrap_or_else(|| self.focus.clone()));
        cx.notify();
    }

    /// Trust the reviewed device with `side` winning, and close the dialog.
    fn confirm_trust(&mut self, side: TrustSide, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(device) = self.sync.trust_review.take() else { return };
        // The row that opened the dialog goes away once the device is trusted.
        self.sync.opener = None;
        focus::hand_over(&self.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
        crate::shared_sync::trust_device(device, side, cx);
        cx.notify();
    }

    /// The trust dialog for the device under review ([`trust_dialog`]).
    pub(super) fn trust_modal(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let device = self.sync.trust_review.as_ref()?;
        let state = crate::shared_sync::state(cx)?;
        let name = state.label(device);
        let preview = state.doc.trust_preview(&state.trust, device);
        let others: Vec<String> =
            preview.devices.iter().filter(|d| *d != device && state.me.as_ref() != Some(*d)).map(|d| state.label(d)).collect();
        let cancel = button("trust-cancel", "Cancel", ButtonKind::Ghost, ui, self.act(cx, |v, cx| v.close_trust_review(cx)));
        let mut actions = vec![cancel.into_any_element()];
        if preview.changes.is_empty() {
            actions.push(
                button(
                    "trust-confirm",
                    "Trust",
                    ButtonKind::Primary,
                    ui,
                    self.act_window(cx, |v, w, cx| v.confirm_trust(TrustSide::Theirs, w, cx)),
                )
                .into_any_element(),
            );
        } else {
            actions.push(
                button(
                    "trust-keep",
                    "Keep current settings",
                    ButtonKind::Normal,
                    ui,
                    self.act_window(cx, |v, w, cx| v.confirm_trust(TrustSide::Here, w, cx)),
                )
                .into_any_element(),
            );
            actions.push(
                button(
                    "trust-theirs",
                    format!("Use {name}'s settings"),
                    ButtonKind::Primary,
                    ui,
                    self.act_window(cx, |v, w, cx| v.confirm_trust(TrustSide::Theirs, w, cx)),
                )
                .into_any_element(),
            );
        }
        Some(
            kit::modal_dialog(ui, "trust-modal", trust_dialog(ui, &name, &others, &preview.changes, actions))
                .track_focus(&self.sync.modal_focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| v.close_trust_review(cx)))
                .into_any_element(),
        )
    }

    /// Start opting `host` into sync: inspects whether both sides differ and
    /// either syncs right away or expands an inline direction choice (#382).
    fn request_sync_host(&mut self, host: String, cx: &mut Context<'_, Self>) {
        self.sync.direction_seq += 1;
        let seq = self.sync.direction_seq;
        self.sync.checking_direction = Some(host.clone());
        self.sync.pending_direction = None;
        cx.notify();
        let this = cx.entity().downgrade();
        // `inspect_direction_for_host` only decides and never calls back inline, so
        // this update can't nest inside the `act` that started it.
        crate::shared_sync::inspect_direction_for_host(host.clone(), cx, move |res, cx| {
            let current = this
                .update(cx, |v, cx| {
                    if v.sync.direction_seq != seq {
                        return false;
                    }
                    v.sync.checking_direction = None;
                    v.sync.pending_direction = match &res {
                        Ok(crate::shared_sync::DirectionChoice::Immediate) | Err(_) => None,
                        Ok(choice) => Some(choice.clone()),
                    };
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            match res {
                Ok(crate::shared_sync::DirectionChoice::Immediate) => crate::shared_sync::sync_host_now(host, cx),
                Ok(_) => {}
                Err(e) => {
                    crate::toast::show(cx, crate::toast::Toast::error("Couldn't compare host settings").body(format!("{e:#}")));
                }
            }
        });
    }

    /// Drop any inspection in flight and its panel: the user chose something else.
    fn cancel_direction(&mut self) {
        self.sync.direction_seq += 1;
        self.sync.checking_direction = None;
        self.sync.pending_direction = None;
    }

    /// Conflict resolution rows for the Conflicts section (#382).
    fn conflict_rows(&self, ui: Ui, state: &crate::shared_sync::Shared, now: u64, cx: &Context<'_, Self>) -> Vec<AnyElement> {
        let conflicts = state.conflicts();
        if conflicts.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();

        // Collect distinct devices across conflicts for bulk "Keep all from X" buttons.
        let mut devices: Vec<(String, String)> = Vec::new();
        for c in &conflicts {
            for e in &c.entries {
                if !devices.iter().any(|(d, _)| d == &e.device) {
                    devices.push((e.device.clone(), state.label(&e.device)));
                }
            }
        }
        let bulk = (conflicts.len() >= 2 && devices.len() >= 2).then(|| {
            div().flex().flex_wrap().gap(px(8.)).children(devices.iter().map(|(dev_id, dev_name)| {
                let d = dev_id.clone();
                button_with(
                    ("conflict-keep-all", hash(dev_id)),
                    None,
                    format!("Keep all from {dev_name}"),
                    ButtonKind::Normal,
                    ui,
                    self.act_window(cx, move |v, window, cx| {
                        focus::hand_over(&v.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
                        crate::shared_sync::resolve_all_conflicts_for(d.clone(), cx);
                    }),
                )
            }))
        });
        let header_title = if conflicts.len() == 1 {
            "1 setting conflict to resolve".to_string()
        } else {
            format!("{} setting conflicts to resolve", conflicts.len())
        };
        let mut header = row(ui, header_title)
            .icon(Icon::TriangleAlert)
            .desc("Concurrent changes on different devices. Each host keeps its current value until you choose.");
        if let Some(b) = bulk {
            header = header.below(b);
        }
        out.push(header.into_any_element());

        for c in conflicts {
            let key_label = crate::shared_sync::conflict_key_label(&c.key);
            let sides: Vec<String> = c
                .entries
                .iter()
                .map(|e| {
                    let val = format_conflict_value(e);
                    let dev = state.label(&e.device);
                    let secs = now.saturating_sub(e.hlc.ms / 1000);
                    format!("{val} ({dev}, {})", ago(secs))
                })
                .collect();

            let mut buttons = div().flex().flex_wrap().gap(px(8.));
            for (idx, entry) in c.entries.iter().enumerate() {
                let val = format_conflict_value(entry);
                let c_clone = c.clone();
                let e_clone = entry.clone();
                let kind = if idx == 0 { ButtonKind::Primary } else { ButtonKind::Normal };
                buttons = buttons.child(button_with(
                    ("conflict-keep", hash(&format!("{}:{}", c.key, entry.device))),
                    None,
                    format!("Keep {val}"),
                    kind,
                    ui,
                    self.act_window(cx, move |v, window, cx| {
                        focus::hand_over(&v.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
                        crate::shared_sync::resolve_conflict(c_clone.clone(), e_clone.clone(), None, cx);
                    }),
                ));
            }

            // For a 2-way `set/<path>` conflict, offer "<val_a> shared, <val_b> only on <host_b>".
            if matches!(Key::parse(&c.key), Some(Key::Setting(_))) && c.entries.len() == 2 {
                let (shared_e, override_e) = if state.me.as_deref() == Some(c.entries[1].device.as_str()) {
                    (&c.entries[1], &c.entries[0])
                } else {
                    (&c.entries[0], &c.entries[1])
                };
                let shared_val = format_conflict_value(shared_e);
                let ov_val = format_conflict_value(override_e);
                let ov_dev = state.label(&override_e.device);
                let c_clone = c.clone();
                let keep_e = shared_e.clone();
                let ov_pair = (override_e.device.clone(), override_e.clone());
                buttons = buttons.child(button_with(
                    ("conflict-split", hash(&c.key)),
                    None,
                    format!("{shared_val} shared, {ov_val} only on {ov_dev}"),
                    ButtonKind::Normal,
                    ui,
                    self.act_window(cx, move |v, window, cx| {
                        focus::hand_over(&v.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
                        crate::shared_sync::resolve_conflict(c_clone.clone(), keep_e.clone(), Some(ov_pair.clone()), cx);
                    }),
                ));
            }

            out.push(row(ui, key_label).desc(sides.join("  vs  ")).below(buttons).into_any_element());
        }
        out
    }

    /// Inline direction choice expanded under a host row when enabling sync (#382).
    fn direction_panel(&self, ui: Ui, host_id: &str, cx: &Context<'_, Self>) -> Option<AnyElement> {
        use crate::shared_sync::DirectionChoice;

        let choice = self.sync.pending_direction.as_ref()?;
        let panel = match choice {
            DirectionChoice::Immediate => return None,
            DirectionChoice::AdoptShared { host_id: hid, label, signers, local_summary } if hid == host_id => {
                let (h1, h2) = (hid.clone(), hid.clone());
                let intro = if signers.is_empty() || signers == label {
                    format!("Your local changes here: {local_summary}.")
                } else {
                    format!("{label} follows a shared config (from {signers}). Your local changes here: {local_summary}.")
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(intro)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(button_with(
                                ("dir-adopt-replace", hash(hid)),
                                None,
                                "Replace local",
                                ButtonKind::Primary,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.sync.pending_direction = None;
                                    crate::shared_sync::adopt_shared(h1.clone(), false, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-adopt-keep", hash(hid)),
                                None,
                                "Keep local as overrides",
                                ButtonKind::Normal,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.sync.pending_direction = None;
                                    crate::shared_sync::adopt_shared(h2.clone(), true, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-cancel", hash(hid)),
                                None,
                                "Cancel",
                                ButtonKind::Ghost,
                                ui,
                                self.act(cx, |v, cx| {
                                    v.sync.pending_direction = None;
                                    cx.notify();
                                }),
                            )),
                    )
            }
            DirectionChoice::JoinRemote { host_id: hid, label, remote_summary } if hid == host_id => {
                let (h1, h2) = (hid.clone(), hid.clone());
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(text::SMALL))
                            .text_color(ui.muted)
                            .child(SharedString::from(format!("{label} has its own changes: {remote_summary}."))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(button_with(
                                ("dir-join-keep", hash(hid)),
                                None,
                                format!("Keep {label}'s differences"),
                                ButtonKind::Primary,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.sync.pending_direction = None;
                                    crate::shared_sync::join_by_id(h1.clone(), true, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-join-replace", hash(hid)),
                                None,
                                format!("Replace {label}"),
                                ButtonKind::Normal,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.sync.pending_direction = None;
                                    crate::shared_sync::join_by_id(h2.clone(), false, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-cancel", hash(hid)),
                                None,
                                "Cancel",
                                ButtonKind::Ghost,
                                ui,
                                self.act(cx, |v, cx| {
                                    v.sync.pending_direction = None;
                                    cx.notify();
                                }),
                            )),
                    )
            }
            DirectionChoice::FirstSync { host_id: hid, label, local_summary, remote_summary } if hid == host_id => {
                let (h1, h2) = (hid.clone(), hid.clone());
                let (desc, primary_remote) = match local_summary {
                    Some(local_s) => {
                        (format!("This computer ({local_s}) and {label} ({remote_summary}) both have custom settings."), false)
                    }
                    None => (format!("{label} has custom settings: {remote_summary}."), true),
                };
                let (first_label, second_label, first_remote) = if primary_remote {
                    (format!("Use {label}'s config here"), "Use This computer's".to_string(), true)
                } else {
                    ("Use This computer's".to_string(), format!("Use {label}'s"), false)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(desc)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(button_with(
                                ("dir-first-1", hash(hid)),
                                None,
                                first_label,
                                ButtonKind::Primary,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.sync.pending_direction = None;
                                    crate::shared_sync::start_sync_between(h1.clone(), first_remote, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-first-2", hash(hid)),
                                None,
                                second_label,
                                ButtonKind::Normal,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.sync.pending_direction = None;
                                    crate::shared_sync::start_sync_between(h2.clone(), !first_remote, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-cancel", hash(hid)),
                                None,
                                "Cancel",
                                ButtonKind::Ghost,
                                ui,
                                self.act(cx, |v, cx| {
                                    v.sync.pending_direction = None;
                                    cx.notify();
                                }),
                            )),
                    )
            }
            _ => return None,
        };
        Some(panel.into_any_element())
    }

    /// Every host goatty met or the shared config names (#313, #382), with
    /// honest standing badges and inline opt-in choices.
    fn shared_section(&self, ui: Ui, cx: &Context<'_, Self>) -> kit::Section {
        use crate::shared_sync::{self, Standing};
        let mut sec =
            section(ui, HOSTS).desc("Turn a host on to give it the same shell setup; a host waiting for changes can be synced now");
        let Some(state) = shared_sync::state(cx) else {
            return sec
                .child(kit::empty(ui, Icon::Refresh, "No hosts yet", "Connect to a host, or check hosts above, to list them here."))
                .footer(SHARED_FOOTER);
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);

        for id in state.listed() {
            let known = state.hosts.get(&id);
            let standing = state.standing(&id);
            let member = state.member(&id) == Some(true);
            let avail = state.remote_shared_available(&id);
            let checking = self.sync.checking_direction.as_deref() == Some(id.as_str());
            let mut detail = Vec::new();
            if let Some(a) = &avail {
                let signers = a.signer_names();
                if signers.is_empty() || signers == a.label {
                    detail.push("has a shared shell config".into());
                } else {
                    detail.push(format!("follows a shared config from {signers}"));
                }
            } else {
                detail.push(standing.label().to_lowercase());
            }
            if let Some(t) = known.and_then(|k| k.synced_unix)
                && member
            {
                detail.push(format!("last sync {}", ago(now.saturating_sub(t))));
            }
            if member && let Some(st) = known.and_then(|k| k.status.as_ref()) {
                let pending = state.doc.newer_than(&st.have).len();
                if pending > 0 {
                    detail.push(format!("{pending} change(s) waiting"));
                }
                if !st.needs_review.is_empty() {
                    let ids: Vec<&str> = st.needs_review.iter().map(|r| r.id.as_str()).collect();
                    detail.push(format!("needs review: {}", ids.join(", ")));
                }
                if let Some(problem) =
                    st.last_apply.as_ref().filter(|a| !a.ok).and_then(|a| crate::shared_sync::apply_problems(&a.lines).into_iter().next())
                {
                    detail.push(format!("last apply failed: {problem}"));
                }
            }
            if let Some(e) = known.and_then(|k| k.error.as_ref()) {
                detail.push(format!("couldn't sync: {e}"));
            }
            if state.is_local_member() {
                let overrides = state.doc.overrides(&id, &state.trust).len();
                if overrides > 0 {
                    detail.push(format!("{overrides} override(s)"));
                }
            }
            let label = state.label(&id);
            let tone = match standing {
                Standing::Synced => Tone::Success,
                Standing::Available | Standing::Waiting => Tone::Warning,
                Standing::Separate | Standing::NotSynced | Standing::Offline => Tone::Neutral,
            };
            let host = id.clone();
            let offline_join = !member && known.and_then(|k| k.link.as_ref()).is_none() && state.me.as_deref() != Some(id.as_str());
            if offline_join {
                detail.push("connect to it to sync".into());
            }
            if state.visiting(&id) {
                detail.push("syncing…".into());
            } else if standing == Standing::Waiting
                && let Some(why) = state.unreached(&id)
            {
                detail.push(why.text().into());
            }
            if checking {
                detail.push("checking differences…".into());
            }

            let control = if standing == Standing::Available
                && let Some(a) = &avail
            {
                let use_host = id.clone();
                let decline_host = id.clone();
                let decline_signers = a.signer_ids();
                // This computer already syncs: the host's config is another group's, so the
                // choice is to merge the two groups (conflicts surface below), never to push
                // this computer's config over it.
                let merge = state.is_local_member();
                let use_label = if merge { "Trust & merge" } else { "Use config" };
                let use_action = self.act(cx, move |v, cx| {
                    if merge {
                        v.cancel_direction();
                        shared_sync::merge_foreign_by_id(use_host.clone(), cx);
                    } else {
                        v.request_sync_host(use_host.clone(), cx);
                    }
                });
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(badge(standing.label(), tone, ui))
                    .child(button_with(("shared-use-avail", hash(&id)), None, use_label, ButtonKind::Primary, ui, use_action))
                    .child(button_with(
                        ("shared-decline-avail", hash(&id)),
                        None,
                        "Keep separate",
                        ButtonKind::Normal,
                        ui,
                        self.act_window(cx, move |v, window, cx| {
                            focus::hand_over(&v.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
                            v.cancel_direction();
                            shared_sync::decline_remote(decline_host.clone(), decline_signers.clone(), cx);
                        }),
                    ))
            } else {
                let host_toggle = host.clone();
                let sync = (standing == Standing::Waiting && state.me.as_deref() != Some(id.as_str()) && !state.visiting(&id)).then(|| {
                    let host = id.clone();
                    button_with(
                        ("shared-sync-host", hash(&id)),
                        Some(Icon::Refresh),
                        "Sync now",
                        ButtonKind::Normal,
                        ui,
                        self.act_window(cx, move |v, window, cx| {
                            focus::hand_over(&v.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
                            shared_sync::background::sync_host(host.clone(), cx);
                        }),
                    )
                    .aria_label(SharedString::from(format!("Sync {label} now")))
                });
                div().flex().items_center().flex_wrap().gap(px(10.)).child(badge(standing.label(), tone, ui)).children(sync).child(
                    toggle(
                        ("shared-member", hash(&id)),
                        member,
                        ui,
                        self.act(cx, move |v, cx| {
                            if member {
                                v.cancel_direction();
                                shared_sync::set_member(host_toggle.clone(), false, cx);
                            } else {
                                v.request_sync_host(host_toggle.clone(), cx);
                            }
                        }),
                    )
                    .aria_label(SharedString::from(format!("{label} follows the shared config"))),
                )
            };

            let mut r = row(ui, label.clone())
                .disabled(offline_join || checking)
                .icon(if state.me.as_deref() == Some(id.as_str()) {
                    crate::host_look::local_icon()
                } else {
                    crate::host_look::icon(&label, Icon::Server)
                })
                .desc(detail.join(" · "))
                .control(control);

            if let Some(panel) = self.direction_panel(ui, &id, cx) {
                r = r.below(panel);
            }
            sec = sec.child(r);
        }
        sec.footer(SHARED_FOOTER)
    }
}

/// The hosts section's title (and its search entry's label).
pub(super) const HOSTS: &str = "Hosts that sync";

/// The background switch's label (and its search entry's).
pub(super) const BACKGROUND: &str = "Sync hosts in the background";

const WHAT_SYNCS: &str = "Your prompt, aliases, plugins and history settings follow you; each machine keeps its own shell program, \
     PATH and startup files";

const SHARED_FOOTER: &str = "Hosts that follow apply changes themselves. To set a value for one host only, pick it under \
     \"Applies to\" on a shell page. Changes are signed by the goatty computer that made them, and a host only accepts them \
     from devices you trust, so a server can't change this computer's shell.";

/// Short display text for one side of a causal conflict (#382).
fn format_conflict_value(entry: &goatty_config::shared::Entry) -> String {
    format_value(entry.value(), 28)
}

/// Display text for a shared value (`None`: reset to the default), at
/// most `max` characters of it.
fn format_value(value: Option<&serde_json::Value>, max: usize) -> String {
    match value {
        None => "default".into(),
        Some(serde_json::Value::Bool(b)) => if *b { "on" } else { "off" }.into(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::String(s)) => truncate_label(s, max),
        Some(serde_json::Value::Object(m)) => {
            if let Some(cmd) = m.get("command").and_then(serde_json::Value::as_str) {
                truncate_label(cmd, max)
            } else if let Some(ver) = m.get("version").and_then(serde_json::Value::as_str) {
                ver.to_owned()
            } else {
                truncate_label(&serde_json::Value::Object(m.clone()).to_string(), max)
            }
        }
        Some(v) => truncate_label(&v.to_string(), max),
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// "5 min ago".
fn ago(secs: u64) -> String {
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86400),
    }
}

/// The dialog that asks before trusting device `name`: every setting
/// whose value would change (those changed on both sides first), as
/// setting / now / theirs, and `actions` (whose side wins). The body
/// scrolls when the list is taller than the window.
pub(crate) fn trust_dialog(ui: Ui, name: &str, others: &[String], changes: &[TrustChange], actions: Vec<AnyElement>) -> Dialog {
    let n = changes.len();
    let conflicts = changes.iter().filter(|c| c.conflict).count();
    let description = if n == 0 {
        "Its changes would then count here and on every host that follows your shared shell config.".to_string()
    } else {
        let what = if n == 1 { "1 setting differs".to_string() } else { format!("{n} settings differ") };
        format!(
            "{what}. Pick whose settings win, here and on every host that follows your shared shell config. Either way, \
             later changes from {name} apply too."
        )
    };
    let mut body = div().flex().flex_col().gap(px(14.));
    if !others.is_empty() {
        body = body.child(crate::ui::dialog::callout(
            ui,
            Tone::Neutral,
            Icon::Info,
            format!("{name} vouches for {}: they're trusted along with it.", others.join(", ")),
            None,
            false,
        ));
    }
    if n == 0 {
        body = body.child(crate::ui::dialog::callout(
            ui,
            Tone::Success,
            Icon::Check,
            "Nothing changes now",
            Some(format!("{name}'s settings match yours.").into()),
            true,
        ));
        return Dialog::new("trust-modal", format!("Trust {name}?"))
            .icon(Icon::ArrowLeftRight)
            .description(description)
            .size(DialogSize::Medium)
            .body(body)
            .actions(actions);
    }
    let warn = ui.tone(Tone::Warning).icon;
    let value = |t: String, color| {
        div().w(px(TRUST_VALUE_W)).flex_none().min_w_0().text_size(px(text::SMALL)).text_color(color).child(SharedString::from(t))
    };
    let head = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .pb(px(8.))
        .text_size(px(text::SMALL))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(ui.muted)
        .child(div().flex_1().min_w_0().child("Setting"))
        .child(div().w(px(TRUST_VALUE_W)).flex_none().child("Now"))
        .child(div().w(px(TRUST_VALUE_W)).flex_none().truncate().child(SharedString::from(name.to_owned())));
    let mut ordered: Vec<&TrustChange> = changes.iter().collect();
    ordered.sort_by_key(|c| !c.conflict);
    let rows = ordered.into_iter().map(|c| {
        div()
            .flex()
            .items_start()
            .gap(px(12.))
            .py(px(7.))
            .border_t_1()
            .border_color(ui.divider)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(c.conflict, |d| d.child(Icon::TriangleAlert.svg().flex_none().size(px(13.)).text_color(warn)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(text::SMALL))
                            .child(SharedString::from(crate::shared_sync::conflict_key_label(&c.key))),
                    ),
            )
            .child(value(shown_value(&c.key, c.here.as_ref()), ui.muted))
            .child(value(shown_value(&c.key, c.theirs.as_ref()), ui.text))
    });
    if conflicts > 0 {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(text::SMALL))
                .text_color(ui.muted)
                .child(Icon::TriangleAlert.svg().flex_none().size(px(13.)).text_color(warn))
                .child(SharedString::from(if conflicts == 1 {
                    "1 setting was changed on both sides".to_string()
                } else {
                    format!("{conflicts} settings were changed on both sides")
                })),
        );
    }
    let table = div().rounded(px(radius::of(radius::CONTROL))).bg(ui.inset).px(px(14.)).py(px(10.)).child(head).children(rows);
    body = body.child(table);
    Dialog::new("trust-modal", format!("Trust {name}?"))
        .icon(Icon::ArrowLeftRight)
        .description(description)
        .size(DialogSize::Large)
        .body(body)
        .actions(actions)
}

/// A value in the trust dialog: like a conflict's, and "not installed"
/// for a plugin that isn't.
fn shown_value(key: &str, v: Option<&serde_json::Value>) -> String {
    match (v, Key::parse(key)) {
        (None, Some(Key::Plugin(_) | Key::Personal(_))) => "not installed".into(),
        (Some(_), Some(Key::Personal(_))) => "installed".into(),
        _ => format_value(v, 120),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_values_format_concisely() {
        let s = goatty_config::shared::KeySigner::from_seed([1; 32]);
        let hlc = goatty_config::shared::Hlc { ms: 1, n: 0 };
        let k = goatty_config::shared::Key::Setting("history.size".into());
        assert_eq!(format_conflict_value(&goatty_config::shared::Entry::new(&k, Some(5000.into()), hlc, &s)), "5000");
        assert_eq!(format_conflict_value(&goatty_config::shared::Entry::new(&k, None, hlc, &s)), "default");
        assert_eq!(format_conflict_value(&goatty_config::shared::Entry::new(&k, Some(true.into()), hlc, &s)), "on");
        let alias = goatty_config::shared::Entry::new(&k, Some(serde_json::json!({"command": "git status"})), hlc, &s);
        assert_eq!(format_conflict_value(&alias), "git status");
    }

    #[test]
    fn trust_dialog_values_stay_short() {
        assert_eq!(shown_value("set/prompt.style", Some(&"minimal".into())), "minimal");
        assert_eq!(shown_value("set/history.size", None), "default");
        assert_eq!(shown_value("plugin/fzf", None), "not installed");
        assert_eq!(shown_value("plugin/fzf", Some(&serde_json::json!({"version": "1.2.0"}))), "1.2.0");
        assert_eq!(shown_value("personal/mine", Some(&serde_json::json!({"files": {}}))), "installed");
    }
}
