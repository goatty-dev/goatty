//! The pieces every settings page is built from, so all pages share one
//! layout (rules: `.claude/rules/settings-ui.md`):
//!
//! - [`section`]: a heading (title, optional description and action) over
//!   a card of rows with hairline dividers between them.
//! - [`row`]: label and description on the left, one control on the right;
//!   or a navigation row (chevron) with [`Row::on_click`].
//! - [`SettingsWindow::select`]: a dropdown for choices whose labels are
//!   too long, or too many, for a segmented control.
//! - [`search_field`], [`chip`] (filters), [`hint`], [`empty`], [`modal`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, Focusable, FontWeight, IntoElement, MouseButton, ParentElement,
    RenderOnce, Role, SharedString, Stateful, Styled, Window, anchored, canvas, deferred, div, prelude::*, px, relative,
};

use super::SettingsWindow;
use crate::settings::AppSettings;
use crate::ui::focus::{self, Ring, Scroller};
use crate::ui::icons::Icon;
use crate::ui::smooth_scroll::{SmoothScroll, SmoothScrollExt};
use crate::ui::style::{Tone, Ui, radius, text};
use crate::ui::text_input::TextInput;

type Callback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The terminal's font, for commands, paths and code.
pub fn mono(cx: &App) -> SharedString {
    cx.global::<AppSettings>().client.font.family.clone().unwrap_or_else(|| "monospace".into()).into()
}

// ---- Sections ---------------------------------------------------------------------

/// A titled group of rows.
#[derive(IntoElement)]
pub struct Section {
    ui: Ui,
    title: Option<SharedString>,
    desc: Option<SharedString>,
    action: Option<AnyElement>,
    /// Where a host section applies, next to its title.
    host: Option<AnyElement>,
    rows: Vec<AnyElement>,
    footer: Option<SharedString>,
    /// Children go straight under the heading, without a card.
    plain: bool,
}

pub fn section(ui: Ui, title: impl Into<SharedString>) -> Section {
    Section { ui, title: Some(title.into()), desc: None, action: None, host: None, rows: Vec::new(), footer: None, plain: false }
}

/// A card of rows without a heading.
pub fn group(ui: Ui) -> Section {
    Section { ui, title: None, desc: None, action: None, host: None, rows: Vec::new(), footer: None, plain: false }
}

impl Section {
    pub fn desc(mut self, d: impl Into<SharedString>) -> Self {
        self.desc = Some(d.into());
        self
    }

    /// A control on the heading's right (a small button, a filter).
    pub fn action(mut self, a: impl IntoElement) -> Self {
        self.action = Some(a.into_any_element());
        self
    }

    /// Make this a host section on a page for this computer: its rows edit
    /// host settings, and `chip` (from `SettingsWindow::host_chip`, the
    /// same text as a host page's header) says where, next to the title.
    pub fn host(mut self, chip: impl IntoElement) -> Self {
        self.host = Some(chip.into_any_element());
        self
    }

    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.rows.push(c.into_any_element());
        self
    }

    pub fn children(mut self, c: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.rows.extend(c.into_iter().map(IntoElement::into_any_element));
        self
    }

    pub fn when_some_child<T>(self, v: Option<T>, f: impl FnOnce(T) -> AnyElement) -> Self {
        match v {
            Some(v) => self.child(f(v)),
            None => self,
        }
    }

    /// A short note under the card.
    pub fn footer(mut self, f: impl Into<SharedString>) -> Self {
        self.footer = Some(f.into());
        self
    }

    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }
}

impl RenderOnce for Section {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let ui = self.ui;
        let heading = (self.title.is_some() || self.action.is_some()).then(|| {
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap_4()
                .px(px(4.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w_0()
                        .when_some(self.title, |d, t| {
                            let title = div().text_size(px(text::HEADING)).font_weight(FontWeight::SEMIBOLD).text_color(ui.text).child(t);
                            match self.host {
                                Some(chip) => {
                                    d.child(div().flex().flex_wrap().items_center().gap_x(px(10.)).gap_y(px(4.)).child(title).child(chip))
                                }
                                None => d.child(title),
                            }
                        })
                        .when_some(self.desc, |d, t| d.child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(t))),
                )
                .children(self.action)
        });
        let body = if self.plain {
            div().flex().flex_col().gap(px(10.)).children(self.rows)
        } else {
            let n = self.rows.len();
            let mut card = card(ui);
            for (i, r) in self.rows.into_iter().enumerate() {
                card = card.child(r);
                if i + 1 < n {
                    card = card.child(divider(ui));
                }
            }
            card
        };
        div().flex().flex_col().gap(px(10.)).children(heading).child(body).when_some(self.footer, |d, f| d.child(hint(ui, f).px(px(4.))))
    }
}

/// A rounded container on the page.
pub fn card(ui: Ui) -> Div {
    div().flex().flex_col().rounded(px(radius::of(radius::CARD))).bg(ui.card).border_1().border_color(ui.divider)
}

pub fn divider(ui: Ui) -> Div {
    div().h(px(1.)).mx(px(16.)).bg(ui.divider)
}

// ---- Rows -------------------------------------------------------------------------

thread_local! {
    /// The row a search result points at: highlighted, and scrolled to once.
    static FOCUS_ROW: RefCell<Option<FocusRow>> = const { RefCell::new(None) };
    /// The open modal dialog's smooth scroller, set while rendering a settings window.
    static MODAL_SCROLL: RefCell<Option<SmoothScroll>> = const { RefCell::new(None) };
}

struct FocusRow {
    label: SharedString,
    scroll: SmoothScroll,
    scrolled: bool,
}

/// Before rendering a page: the row labelled `label` is the one a search
/// result opened (`None`: no highlight).
pub fn set_focus_row(label: Option<SharedString>, scroll: &SmoothScroll) {
    FOCUS_ROW.with_borrow_mut(|f| match label {
        Some(label) => {
            if f.as_ref().is_none_or(|f| f.label != label) {
                *f = Some(FocusRow { label, scroll: scroll.clone(), scrolled: false });
            }
        }
        None => *f = None,
    });
}

/// Before rendering a page's modals: the smooth scroller for [`modal`]'s body.
pub fn set_modal_scroll(scroll: Option<&SmoothScroll>) {
    MODAL_SCROLL.with_borrow_mut(|m| *m = scroll.cloned());
}

fn modal_scroll() -> Option<SmoothScroll> {
    MODAL_SCROLL.with_borrow(Clone::clone)
}

pub fn is_focus_row(label: &str) -> bool {
    FOCUS_ROW.with_borrow(|f| f.as_ref().is_some_and(|f| f.label == label))
}

/// Scroll the page so the focused row (at `top`, window coordinates) shows
/// a little below the top, once.
fn scroll_to_focus_row(top: gpui::Pixels, window: &mut Window) {
    let scrolled = FOCUS_ROW.with_borrow_mut(|f| {
        let Some(f) = f.as_mut().filter(|f| !f.scrolled) else { return false };
        f.scrolled = true;
        let view = f.scroll.bounds();
        let offset = f.scroll.offset();
        let y = offset.y - (top - view.top() - px(96.));
        // GPUI doesn't clamp a set offset to the end: do it here.
        let max = f.scroll.max_offset().y;
        f.scroll.jump_to(y.clamp(-max, px(0.)));
        true
    });
    if scrolled {
        window.refresh();
    }
}

/// Make `el` the target of the search entry labelled `label` when it isn't
/// a [`Row`] (a banner, a form): highlighted and scrolled to like one.
pub fn focus_target(ui: Ui, label: &str, el: Div) -> Div {
    if !is_focus_row(label) {
        return el;
    }
    div()
        .relative()
        .child(div().absolute().inset(px(-4.)).rounded(px(radius::of(radius::CARD))).bg(ui.accent_soft))
        .child(canvas(|_, _, _| (), |bounds, _, window, _| scroll_to_focus_row(bounds.top(), window)).absolute().size_full())
        .child(el)
}

/// What a page knows about one of its rows: problems reading the setting,
/// the `GOATTY_*` variable overriding it (#53), and where it stands in the
/// shared config (#313).
#[derive(Clone, Default)]
pub struct RowNote {
    pub problems: Vec<SharedString>,
    pub overridden_by: Option<SharedString>,
    pub scope: Option<ScopeNote>,
}

/// What a click on a row note's link does.
pub type NoteAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// A row's place in the shared config: "Overridden on pi", "Only on pi ·
/// Use shared value", "This host only".
#[derive(Clone)]
pub struct ScopeNote {
    pub text: SharedString,
    /// The value is this host's override: an accent bar marks the row.
    pub accent: bool,
    /// A link after the text (label, what it does).
    pub action: Option<(SharedString, NoteAction)>,
    /// The row can't be edited in this scope.
    pub disable: bool,
    /// Show `text` as a chip naming a host ("Only on devbox": a setting
    /// about one machine, #534) instead of an info line.
    pub chip: bool,
}

thread_local! {
    /// The notes for the page being rendered, by row label, and the window
    /// they're for (other windows render rows too).
    static ROW_NOTES: RefCell<Option<(gpui::WindowId, HashMap<SharedString, RowNote>)>> = const { RefCell::new(None) };
    /// Rows drawn so far this frame: each row's control gets a unique id.
    static ROW_SEQ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Before rendering a page in `window`: what its rows should say. Every
/// window that shows [`Row`]s calls this each frame (with no notes, if it
/// has none): it also restarts the numbering of the rows' controls, whose
/// ids would otherwise change from frame to frame and lose clicks.
pub fn set_row_notes(window: gpui::WindowId, notes: HashMap<SharedString, RowNote>) {
    ROW_NOTES.with_borrow_mut(|n| *n = Some((window, notes)));
    ROW_SEQ.set(0);
}

/// Keys that would activate or change a control: a disabled row swallows them.
fn is_control_key(key: &str) -> bool {
    matches!(key, "enter" | "space" | "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown")
}

fn row_note(window: &Window, label: &str) -> Option<RowNote> {
    ROW_NOTES.with_borrow(|n| {
        let (id, notes) = n.as_ref()?;
        (*id == window.window_handle().window_id()).then(|| notes.get(label).cloned()).flatten()
    })
}

/// One setting.
#[derive(IntoElement)]
pub struct Row {
    ui: Ui,
    label: SharedString,
    desc: Option<SharedString>,
    control: Option<AnyElement>,
    icon: Option<Icon>,
    step: Option<SharedString>,
    below: Option<AnyElement>,
    disabled: bool,
    click: Option<(ElementId, Callback)>,
}

pub fn row(ui: Ui, label: impl Into<SharedString>) -> Row {
    Row { ui, label: label.into(), desc: None, control: None, icon: None, step: None, below: None, disabled: false, click: None }
}

impl Row {
    pub fn desc(mut self, d: impl Into<SharedString>) -> Self {
        self.desc = Some(d.into());
        self
    }

    pub fn desc_opt(mut self, d: Option<impl Into<SharedString>>) -> Self {
        self.desc = d.map(Into::into);
        self
    }

    pub fn control(mut self, c: impl IntoElement) -> Self {
        self.control = Some(c.into_any_element());
        self
    }

    /// A leading icon in a tinted square (navigation rows, list items).
    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }

    /// A leading step number in place of the icon, for rows that are done
    /// in order ("1", "2").
    pub fn step(mut self, n: impl Into<SharedString>) -> Self {
        self.step = Some(n.into());
        self
    }

    /// Full-width content under the label (a text field, a list).
    pub fn below(mut self, b: impl IntoElement) -> Self {
        self.below = Some(b.into_any_element());
        self
    }

    /// Greyed out, the control doesn't react: say why in the description.
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    /// A navigation row: the whole row is clickable and ends in a chevron.
    pub fn on_click(mut self, id: impl Into<ElementId>, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.click = Some((id.into(), Rc::new(f)));
        self
    }
}

impl RenderOnce for Row {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let ui = self.ui;
        let focused = is_focus_row(&self.label);
        let note = row_note(window, &self.label).unwrap_or_default();
        // The environment wins over the file: editing here would change nothing.
        let disabled = self.disabled || note.overridden_by.is_some() || note.scope.as_ref().is_some_and(|s| s.disable);
        let accent = note.scope.as_ref().is_some_and(|s| s.accent);
        let label = div().text_size(px(text::BODY)).text_color(ui.text).child(self.label.clone());
        let text_col = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .flex_1()
            .min_w_0()
            .child(label)
            .when_some(self.desc, |d, t| d.child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(t)));
        let scope_line = match note.scope.clone() {
            Some(s) => {
                let n = ROW_SEQ.get();
                ROW_SEQ.set(n + 1);
                let action = match s.action {
                    Some((label, f)) => {
                        let id: ElementId = ("row-scope-action", n).into();
                        let el = div()
                            .id(id.clone())
                            .role(Role::Link)
                            .aria_label(label.clone())
                            .cursor_pointer()
                            .underline()
                            .child(format!("· {label}"))
                            .on_click(move |_, window, cx| f(window, cx));
                        // A row renders while the window lays out, after the page was built.
                        let scope = focus::enter(window);
                        let el = focus::tab(el, &id, ui, Ring::Outer, Scroller::Page);
                        focus::leave(scope, window);
                        Some(el)
                    }
                    None => None,
                };
                let line = div().flex().items_center().flex_wrap().gap(px(6.)).text_size(px(text::SMALL)).text_color(ui.accent_text);
                let line = if s.chip {
                    line.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(5.))
                            .h(px(20.))
                            .px(px(7.))
                            .rounded(px(radius::pill()))
                            .bg(ui.field)
                            .text_size(px(text::CAPTION))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ui.muted)
                            .child(Icon::Server.svg().size(px(11.)).text_color(ui.muted))
                            .child(s.text),
                    )
                } else {
                    line.child(Icon::Info.svg().flex_shrink_0().size(px(13.)).text_color(ui.accent_text))
                        .child(div().min_w_0().child(s.text))
                };
                Some(line.children(action))
            }
            None => None,
        };
        let notes =
            (!note.problems.is_empty() || note.overridden_by.is_some() || scope_line.is_some()).then(|| {
                let line = |icon: Icon, color: gpui::Hsla, t: SharedString| {
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .text_size(px(text::SMALL))
                        .text_color(color)
                        .child(icon.show(|s| s.flex_shrink_0().size(px(13.)).mt(px(2.)).text_color(color)))
                        .child(div().min_w_0().child(t))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .mt(px(2.))
                    .children(note.overridden_by.map(|var| {
                        line(Icon::Info, ui.accent_text, format!("Set by {var} for this run; unset it to use this setting").into())
                    }))
                    .children(scope_line)
                    .children(note.problems.into_iter().map(|p| line(Icon::TriangleAlert, ui.warning, p)))
            });
        let label_text = self.label.clone();
        let control = self.control.map(|c| {
            let n = ROW_SEQ.get();
            ROW_SEQ.set(n + 1);
            // The group names the control for assistive technology.
            let wrap = div().id(("row-control", n)).role(Role::Group).aria_label(label_text).flex_shrink_0();
            if disabled {
                // Visible but inert: a cover takes the clicks and the keys.
                wrap.relative()
                    .opacity(0.45)
                    .capture_key_down(|ev, window, cx| {
                        if is_control_key(&ev.keystroke.key) && !ev.keystroke.modifiers.modified() {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    })
                    .capture_key_up(|ev, window, cx| {
                        if is_control_key(&ev.keystroke.key) && !ev.keystroke.modifiers.modified() {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    })
                    .child(c)
                    .child(div().absolute().inset_0().occlude())
                    .into_any_element()
            } else {
                wrap.child(c).into_any_element()
            }
        });
        // A clickable row fills with `surface_hover` under the pointer, the same
        // step as the icon tile's `field`: the tile steps up with it.
        let tile_group = SharedString::from(format!("row-tile-{}", ROW_SEQ.get()));
        ROW_SEQ.set(ROW_SEQ.get() + 1);
        let hoverable = self.click.is_some();
        let line = div()
            .flex()
            .items_center()
            .gap(px(16.))
            .min_h(px(58.))
            .px(px(16.))
            .py(px(10.))
            .when_some(self.icon, |d, i| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .size(px(34.))
                        .rounded(px(radius::of(radius::CONTROL)))
                        .bg(ui.field)
                        .when(hoverable, |t| t.group_hover(tile_group.clone(), |s| s.bg(ui.field_hover)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(i.show(|s| s.size(px(17.)).text_color(ui.muted))),
                )
            })
            .when_some(self.step, |d, n| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .size(px(34.))
                        .rounded(px(radius::pill()))
                        .bg(ui.accent_soft)
                        .text_color(ui.accent_text)
                        .text_size(px(text::BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(n),
                )
            })
            .child(text_col.when(self.disabled, |d| d.opacity(0.55)).children(notes))
            .children(control)
            .when(self.click.is_some(), |d| d.child(Icon::ChevronRight.svg().size(px(16.)).text_color(ui.faint)));
        let body = div()
            .relative()
            .group(tile_group)
            .flex()
            .flex_col()
            // This host's own value (an override of the shared config).
            .when(accent, |d| {
                d.child(div().absolute().left_0().top(px(10.)).bottom(px(10.)).w(px(3.)).rounded(px(radius::pill())).bg(ui.accent))
            })
            .when(focused, |d| {
                d.child(div().absolute().inset(px(4.)).rounded(px(radius::of(radius::CONTROL))).bg(ui.accent_soft))
                    .child(canvas(|_, _, _| (), |bounds, _, window, _| scroll_to_focus_row(bounds.top(), window)).absolute().size_full())
            })
            .child(line)
            .when_some(self.below, |d, b| {
                let wrap = div().px(px(16.)).pb(px(14.));
                if disabled {
                    let allow = |k: &gpui::Keystroke| {
                        let m = &k.modifiers;
                        (matches!(k.key.as_str(), "tab" | "escape") && !m.control && !m.platform && !m.alt)
                            || ((m.control || m.platform || m.alt) && !matches!(k.key.as_str(), "v" | "x" | "backspace" | "delete"))
                    };
                    d.child(
                        wrap.relative()
                            .opacity(0.45)
                            .capture_key_down(move |ev, window, cx| {
                                if !allow(&ev.keystroke) {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                }
                            })
                            .capture_key_up(move |ev, window, cx| {
                                if !allow(&ev.keystroke) {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                }
                            })
                            .child(b)
                            .child(div().absolute().inset_0().occlude()),
                    )
                } else {
                    d.child(wrap.child(b))
                }
            });
        match self.click {
            Some((id, f)) => {
                let el = body
                    .id(id.clone())
                    .role(Role::Button)
                    .aria_label(self.label.clone())
                    .cursor_pointer()
                    .rounded(px(radius::of(radius::CARD)))
                    .hover(|s| s.bg(ui.surface_hover))
                    .on_click(move |ev, window, cx| f(ev, window, cx));
                // A row renders while the window lays out, after the page was built.
                let scope = focus::enter(window);
                let el = focus::tab(el, &id, ui, Ring::Inner, Scroller::Page);
                focus::leave(scope, window);
                el.into_any_element()
            }
            None => body.into_any_element(),
        }
    }
}

// ---- Smaller pieces ---------------------------------------------------------------

/// Muted small text: notes under a card, explanations.
pub fn hint(ui: Ui, t: impl Into<SharedString>) -> Div {
    div().text_size(px(text::SMALL)).text_color(ui.muted).child(t.into())
}

/// Nothing to show: an icon, a title and a line.
pub fn empty(ui: Ui, icon: Icon, title: impl Into<SharedString>, desc: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .py(px(28.))
        .px(px(24.))
        .child(
            div()
                .size(px(44.))
                .mb(px(6.))
                .rounded(px(radius::pill()))
                .bg(ui.field)
                .flex()
                .items_center()
                .justify_center()
                .child(icon.show(|s| s.size(px(20.)).text_color(ui.muted))),
        )
        .child(div().text_size(px(text::BODY)).font_weight(FontWeight::SEMIBOLD).text_color(ui.text).child(title.into()))
        .child(div().text_size(px(text::SMALL)).text_color(ui.muted).text_center().max_w(px(420.)).child(desc.into()))
}

/// A pill search field around a bare [`TextInput`].
pub fn search_field(ui: Ui, id: &str, input: &Entity<TextInput>, window: &Window, cx: &App) -> Stateful<Div> {
    let (focused, empty) = {
        let i = input.read(cx);
        (i.is_focused(window), i.text().is_empty())
    };
    let handle = input.focus_handle(cx);
    let clear = input.clone();
    div()
        .id(SharedString::from(format!("{id}-field")))
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(38.))
        .pl(px(14.))
        .pr(px(6.))
        .rounded(px(radius::pill()))
        // Light themes: a white pill reads better than a grey one on grey.
        .bg(if ui.dark { ui.field } else { ui.card })
        .border_1()
        .border_color(if focused {
            ui.accent
        } else if ui.dark {
            ui.field
        } else {
            ui.divider
        })
        .cursor_text()
        .on_click(move |_, window, cx| window.focus(&handle, cx))
        .child(Icon::Search.svg().size(px(15.)).text_color(if focused { ui.accent_text } else { ui.faint }))
        .child(div().flex_1().min_w_0().child(input.clone()))
        .when(!empty, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("{id}-clear")))
                    .size(px(26.))
                    .flex_shrink_0()
                    .rounded(px(radius::pill()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(ui.field_hover))
                    .child(Icon::Close.svg().size(px(14.)).text_color(ui.muted))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        clear.update(cx, |i, cx| {
                            i.set_text("", cx);
                            cx.emit(crate::ui::text_input::TextInputEvent::Changed(String::new()));
                        })
                    }),
            )
        })
}

/// A filter chip: a toggle for what a list shows.
pub fn chip(
    ui: Ui,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    selected: bool,
    f: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let label: SharedString = label.into();
    let el = div()
        .id(id.clone())
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_toggled(if selected { gpui::Toggled::True } else { gpui::Toggled::False })
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(12.))
        .rounded(px(radius::of(8.)))
        .border_1()
        .text_size(px(text::LABEL))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .when(selected, |d| d.pl(px(8.)).bg(ui.accent_soft).border_color(ui.accent_soft).text_color(ui.accent_text))
        .when(!selected, |d| d.border_color(ui.border).text_color(ui.muted).hover(|s| s.bg(ui.field).text_color(ui.text)))
        .when(selected, |d| d.child(Icon::Check.svg().size(px(14.)).text_color(ui.accent_text)))
        .child(label)
        .when_some(count, |d, n| d.child(div().text_color(if selected { ui.accent_text } else { ui.faint }).child(n.to_string())))
        .on_click(move |_, window, cx| f(window, cx));
    focus::tab(el, &id, ui, Ring::Outer, Scroller::Page)
}

/// A dialog over the window (`ui::dialog`): a scrim and a centered card
/// with the title, `body` (scrolls when tall) and `footer` (a note and the
/// buttons) in its action bar.
pub fn modal(ui: Ui, id: &str, title: impl Into<SharedString>, body: impl IntoElement, footer: impl IntoElement) -> Stateful<Div> {
    let card = crate::ui::dialog::Dialog::new(id.to_string(), title).scroll(modal_scroll()).body(body).actions([footer]).card(ui);
    crate::ui::dialog::overlay(ui, id.to_string(), card)
}

/// A modal dialog built by the caller (a tone, a description, a size),
/// over the settings window's scrim, scrolling with the modal's scroll.
pub fn modal_dialog(ui: Ui, id: &str, dialog: crate::ui::dialog::Dialog) -> Stateful<Div> {
    crate::ui::dialog::overlay(ui, id.to_string(), dialog.scroll(modal_scroll()).card(ui))
}

/// A visual choice: a preview over a label, ringed when selected (cursor
/// shapes, tab styles). The caller adds `on_click`.
pub fn choice_card(ui: Ui, id: impl Into<ElementId>, label: &'static str, selected: bool, preview: impl IntoElement) -> Stateful<Div> {
    let id: ElementId = id.into();
    // `overflow_hidden` clips to a rectangle in GPUI, so inner corners round to
    // outer radius (12) minus border width (2).
    let inner = px(radius::of(10.));
    let el = div()
        .id(id.clone())
        .role(Role::RadioButton)
        .aria_selected(selected)
        .aria_label(label)
        .flex_1()
        .flex()
        .flex_col()
        .rounded(px(radius::of(12.)))
        .overflow_hidden()
        .border_2()
        .border_color(if selected { ui.accent } else { ui.divider })
        .cursor_pointer()
        .hover(|s| s.border_color(if selected { ui.accent } else { ui.border }))
        .child(div().rounded_t(inner).overflow_hidden().child(preview))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .h(px(32.))
                .rounded_b(inner)
                .bg(ui.card)
                .text_size(px(text::SMALL))
                .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(if selected { ui.accent_text } else { ui.text })
                .when(selected, |d| d.child(Icon::Check.svg().size(px(13.)).text_color(ui.accent_text)))
                .child(label),
        );
    focus::tab(el, &id, ui, Ring::Inner, Scroller::Page)
}

/// A visual choice with a label and a short one-line description under the
/// preview (prompt look and content presets). The caller adds `on_click`.
pub fn choice_card_desc(
    ui: Ui,
    id: impl Into<ElementId>,
    label: &'static str,
    desc: &'static str,
    selected: bool,
    preview: impl IntoElement,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    // Match the card's inner radius (12 - 2 border) on both top and bottom
    // children so background fills never leak past the rounded border in GPUI.
    let inner = px(radius::of(10.));
    let el = div()
        .id(id.clone())
        .role(Role::RadioButton)
        .aria_selected(selected)
        .aria_label(SharedString::from(format!("{label}: {desc}")))
        .flex_1()
        .flex()
        .flex_col()
        .rounded(px(radius::of(12.)))
        .overflow_hidden()
        .border_2()
        .border_color(if selected { ui.accent } else { ui.divider })
        .cursor_pointer()
        .hover(|s| s.border_color(if selected { ui.accent } else { ui.border }))
        .child(div().rounded_t(inner).overflow_hidden().child(preview))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .px(px(12.))
                .py(px(8.))
                .rounded_b(inner)
                .bg(ui.card)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(text::LABEL))
                                .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                                .text_color(if selected { ui.accent_text } else { ui.text })
                                .truncate()
                                .child(label),
                        )
                        .when(selected, |d| d.child(Icon::Check.svg().flex_shrink_0().size(px(14.)).text_color(ui.accent_text))),
                )
                .child(div().text_size(px(text::CAPTION)).text_color(ui.muted).truncate().child(desc)),
        );
    focus::tab(el, &id, ui, Ring::Inner, Scroller::Page)
}

/// A labelled field in a form.
pub fn field(ui: Ui, label: &str, input: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(text::SMALL))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ui.muted)
                .child(SharedString::from(label.to_owned())),
        )
        .child(input)
}

// ---- Dropdowns --------------------------------------------------------------------

/// One choice in a [`SettingsWindow::select`].
pub struct Opt<T> {
    pub value: T,
    pub label: SharedString,
    pub desc: Option<SharedString>,
    /// Shown, but can't be picked (its description says why).
    pub disabled: bool,
    /// Starts a group of choices under this heading in the menu.
    pub group: Option<SharedString>,
    /// A status dot before the label (a host's connection, say).
    pub dot: Option<gpui::Hsla>,
}

pub fn opt<T>(value: T, label: impl Into<SharedString>) -> Opt<T> {
    Opt { value, label: label.into(), desc: None, disabled: false, group: None, dot: None }
}

impl<T> Opt<T> {
    pub fn desc(mut self, d: impl Into<SharedString>) -> Self {
        self.desc = Some(d.into());
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn group(mut self, heading: impl Into<SharedString>) -> Self {
        self.group = Some(heading.into());
        self
    }

    pub fn dot(mut self, color: gpui::Hsla) -> Self {
        self.dot = Some(color);
        self
    }
}

/// An action under a dropdown's choices, set apart by a line ("Manage sync…").
pub struct MenuFooter {
    pub label: SharedString,
    pub on_click: NoteAction,
}

/// The trigger of a dropdown: the current value and an up/down chevron.
/// `name` is the setting it changes and `value` what it shows, for screen
/// readers ("Theme, combo box, Dracula").
pub fn select_trigger(
    ui: Ui,
    id: SharedString,
    name: impl Into<SharedString>,
    value: impl Into<SharedString>,
    label: impl IntoElement,
    open: bool,
) -> Stateful<Div> {
    let eid: ElementId = id.clone().into();
    let el = div()
        .id(id)
        .role(Role::ComboBox)
        .aria_label(name)
        .aria_value(value)
        .aria_expanded(open)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .min_w(px(150.))
        .h(px(34.))
        .pl(px(14.))
        .pr(px(10.))
        .rounded(px(radius::of(radius::CONTROL)))
        .bg(if open { ui.field_hover } else { ui.field })
        .text_size(px(text::LABEL))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ui.text)
        .cursor_pointer()
        .hover(|s| s.bg(ui.field_hover))
        .child(label)
        .child(Icon::ChevronsUpDown.svg().size(px(14.)).text_color(ui.muted));
    focus::tab(el, &eid, ui, Ring::Outer, Scroller::Page)
}

/// The popover under a dropdown's trigger.
pub fn menu(ui: Ui, id: impl Into<ElementId>) -> Stateful<Div> {
    let el = div()
        .id(id)
        .role(Role::Menu)
        .flex()
        .flex_col()
        .min_w(px(240.))
        .max_w(px(400.))
        .max_h(px(380.))
        .overflow_y_scroll()
        .p(px(5.))
        .gap(px(1.))
        .rounded(px(crate::ui::style::Elevation::Menu.radius()))
        .bg(ui.menu)
        .shadow(crate::ui::style::Elevation::Menu.shadow(ui));
    // Keyboard focus scrolls the list, so it needs a handle to scroll.
    match focus::menu_scroll() {
        Some(scroll) => el.smooth_scroll(&scroll),
        None => el,
    }
}

/// A choice in a menu: label, optional description, a check when selected.
pub fn menu_item(ui: Ui, id: impl Into<ElementId>, label: SharedString, desc: Option<SharedString>, selected: bool) -> Stateful<Div> {
    menu_item_dot(ui, id, label, desc, selected, None)
}

/// [`menu_item`] with a status dot before the label.
fn menu_item_dot(
    ui: Ui,
    id: impl Into<ElementId>,
    label: SharedString,
    desc: Option<SharedString>,
    selected: bool,
    dot: Option<gpui::Hsla>,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let el = menu_item_base(ui, id.clone(), label, desc, selected, dot.map(Lead::Dot));
    focus::tab(el, &id, ui, Ring::Inner, Scroller::Menu)
}

/// An action in a menu (not a choice): an icon and a short label.
/// `danger`: it deletes something.
pub fn menu_action(ui: Ui, id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>, danger: bool) -> Stateful<Div> {
    let id: ElementId = id.into();
    let el = menu_item_base(ui, id.clone(), label.into(), None, false, Some(Lead::Icon(icon, danger)));
    focus::tab(el, &id, ui, Ring::Inner, Scroller::Menu)
}

/// What a menu item shows before its label.
enum Lead {
    Dot(gpui::Hsla),
    Icon(Icon, bool),
}

/// [`menu_item`] for suggestions under a text field: out of the tab order,
/// because focusing one would take focus from the field that shows them.
pub fn menu_item_mouse(ui: Ui, id: impl Into<ElementId>, label: SharedString, desc: Option<SharedString>, selected: bool) -> Stateful<Div> {
    menu_item_base(ui, id, label, desc, selected, None)
}

fn menu_item_base(
    ui: Ui,
    id: impl Into<ElementId>,
    label: SharedString,
    desc: Option<SharedString>,
    selected: bool,
    lead: Option<Lead>,
) -> Stateful<Div> {
    let danger = matches!(lead, Some(Lead::Icon(_, true)));
    let action = matches!(lead, Some(Lead::Icon(..)));
    div()
        .id(id)
        .role(Role::MenuItem)
        .aria_label(label.clone())
        .aria_selected(selected)
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .py(px(8.))
        .rounded(px(radius::of(9.)))
        .cursor_pointer()
        // Like the right-click menus: `field` is too close to the menu's surface to see.
        .hover(|s| s.bg(ui.accent_soft))
        .when_some(lead, |d, lead| match lead {
            Lead::Dot(c) => d.child(div().flex_shrink_0().size(px(8.)).rounded(px(radius::pill())).bg(c)),
            Lead::Icon(icon, danger) => {
                d.child(icon.svg().flex_shrink_0().size(px(16.)).text_color(if danger { ui.tone(Tone::Danger).icon } else { ui.muted }))
            }
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(text::LABEL))
                        .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(if selected {
                            ui.accent_text
                        } else if danger {
                            ui.tone(Tone::Danger).text
                        } else {
                            ui.text
                        })
                        .child(label),
                )
                .when_some(desc, |d, t| d.child(div().text_size(px(text::CAPTION)).text_color(ui.muted).child(t))),
        )
        // Actions have no check to leave room for.
        .when(!action, |d| {
            d.child(
                div().w(px(16.)).flex_shrink_0().when(selected, |d| d.child(Icon::Check.svg().size(px(16.)).text_color(ui.accent_text))),
            )
        })
}

/// A heading over a group of choices in a menu (not a choice itself);
/// `rule`: a line above it, when choices come before.
fn menu_heading(ui: Ui, heading: SharedString, rule: bool) -> Div {
    div()
        .when(rule, |d| d.mt(px(4.)).border_t_1().border_color(ui.divider))
        .px(px(10.))
        .pt(px(8.))
        .pb(px(2.))
        .text_size(px(text::CAPTION))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ui.muted)
        .child(heading)
}

/// Up and Down move between the choices of an open menu and stop at its ends.
fn menu_key(menu: &gpui::FocusHandle, ev: &gpui::KeyDownEvent, window: &mut Window, cx: &mut App) {
    let k = &ev.keystroke;
    if k.modifiers.modified() {
        return;
    }
    let down = match k.key.as_str() {
        "down" => true,
        "up" => false,
        _ => return,
    };
    cx.stop_propagation();
    let before = window.focused(cx);
    if down {
        window.focus_next(cx);
    } else {
        window.focus_prev(cx);
    }
    if !menu.contains_focused(window, cx)
        && let Some(before) = before
    {
        window.focus(&before, cx);
    }
}

impl SettingsWindow {
    /// A trigger and, while it's open, its popover menu.
    pub(super) fn dropdown(&self, id: SharedString, trigger: Stateful<Div>, menu: impl IntoElement, cx: &Context<'_, Self>) -> AnyElement {
        let open = self.menu.as_ref() == Some(&id);
        let this = cx.entity().downgrade();
        let toggle_id = id.clone();
        let trigger_id: ElementId = id.clone().into();
        let trigger = trigger.on_mouse_down(MouseButton::Left, move |_, _, cx| {
            let trigger = focus::handle(&trigger_id, cx);
            let _ = this.update(cx, |v, cx| v.toggle_menu(toggle_id.clone(), trigger, cx));
        });
        // From the keyboard: Enter and Space toggle the menu, Down opens it.
        let open_with_key = {
            let (this, id) = (cx.entity().downgrade(), id.clone());
            move |toggle: bool, window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |v, cx| v.open_menu_from_key(id.clone(), toggle, window, cx));
            }
        };
        let trigger = trigger
            .on_click({
                let open_with_key = open_with_key.clone();
                move |ev, window, cx| {
                    if ev.is_keyboard() {
                        open_with_key(true, window, cx);
                    }
                }
            })
            .on_key_down(move |ev, window, cx| {
                if ev.keystroke.key == "down" && !ev.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    open_with_key(false, window, cx);
                }
            });
        let this = cx.entity().downgrade();
        let menu_focus = self.menu_focus.clone();
        let keys_focus = menu_focus.clone();
        div()
            .relative()
            .flex_shrink_0()
            .child(trigger)
            .when(open, |d| {
                d.child(
                    div().absolute().top(relative(1.)).right_0().pt(px(6.)).child(
                        deferred(
                            anchored().anchor(gpui::Anchor::TopRight).snap_to_window_with_margin(px(12.)).child(
                                div()
                                    .occlude()
                                    .track_focus(&menu_focus)
                                    .on_key_down(move |ev, window, cx| menu_key(&keys_focus, ev, window, cx))
                                    .on_mouse_down_out(move |_, _, cx| {
                                        let _ = this.update(cx, |v, cx| v.dismiss_menu(cx));
                                    })
                                    .child(menu),
                            ),
                        )
                        .with_priority(2),
                    ),
                )
            })
            .into_any_element()
    }

    /// A dropdown of `options` for the setting `name`; `f` gets the chosen value.
    pub(super) fn select<T: Clone + PartialEq + 'static>(
        &self,
        id: &str,
        name: &str,
        options: Vec<Opt<T>>,
        selected: &T,
        cx: &Context<'_, Self>,
        f: impl Fn(T, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        self.select_with(id, name, options, selected, None, cx, f)
    }

    /// [`select`](Self::select) with an action under the choices.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn select_with<T: Clone + PartialEq + 'static>(
        &self,
        id: &str,
        name: &str,
        options: Vec<Opt<T>>,
        selected: &T,
        footer: Option<MenuFooter>,
        cx: &Context<'_, Self>,
        f: impl Fn(T, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let ui = Ui::get(cx);
        let id: SharedString = id.to_owned().into();
        let open = self.menu.as_ref() == Some(&id);
        let current = options.iter().find(|o| &o.value == selected).map(|o| o.label.clone()).unwrap_or_default();
        let f = Rc::new(f);
        let mut list = menu(ui, SharedString::from(format!("{id}-menu")));
        if open {
            // Opened from the keyboard: the chosen item takes focus once it exists.
            let focus_on = self.menu_autofocus.replace(false).then(|| options.iter().position(|o| &o.value == selected).unwrap_or(0));
            for (i, o) in options.into_iter().enumerate() {
                let on = &o.value == selected;
                let (f, value, this) = (f.clone(), o.value, cx.entity().downgrade());
                let item_id = SharedString::from(format!("{id}-opt-{i}"));
                if focus_on == Some(i) {
                    focus::autofocus(item_id.clone().into());
                }
                if let Some(heading) = o.group {
                    list = list.child(menu_heading(ui, heading, i > 0));
                }
                let item = menu_item_dot(ui, item_id, o.label, o.desc, on, o.dot);
                list = list.child(if o.disabled && !on {
                    item.opacity(0.5).cursor_default().hover(move |s| s.bg(ui.menu))
                } else {
                    item.on_click(move |_, window, cx| {
                        f(value.clone(), window, cx);
                        let _ = this.update(cx, |v, cx| v.close_menu(window, cx));
                    })
                });
            }
            if let Some(footer) = footer {
                let this = cx.entity().downgrade();
                let item =
                    menu_item(ui, SharedString::from(format!("{id}-footer")), footer.label, None, false).on_click(move |_, window, cx| {
                        // Closed first: the action may change the page.
                        let _ = this.update(cx, |v, cx| v.close_menu(window, cx));
                        (footer.on_click)(window, cx);
                    });
                list = list.child(div().mt(px(4.)).pt(px(4.)).border_t_1().border_color(ui.divider).child(item));
            }
        }
        let trigger = select_trigger(ui, id.clone(), name.to_owned(), current.clone(), div().child(current), open);
        self.dropdown(id, trigger, list, cx)
    }
}
