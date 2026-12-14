//! The settings window's Expansions page (#89, #380): words that expand as
//! you type, on the connected host. The user's own first, by their groups,
//! then each plugin's (folded until opened), every row with its switch.
//! A "Try it" field runs the same rules, and the dialog adds, edits and
//! customizes them with a preview of what Space does.
//!
//! Expansions are host settings (`expansions`, `shell.expansions` and
//! `plugins.<id>.disabled_expansions` in `host.json`): edits go into the
//! same draft as the other shell pages and are applied with Preview/Apply.
//! What the list shows (active, replaced, switched off) comes from
//! `goatty_shell::expansions::table`, the same table `goattyd expansion
//! list` prints; the plugins' rules come from the host's snippet list
//! (`crate::snippets::Store`).

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use goatty_plugin::snippets::{self, CURSOR, Compiled, Expansion, ExpansionError, ExpansionInput, ExpansionKind, Field, Position};
use goatty_shell::expansions::{self as table, Group, PluginExpansions, Row, Source};
use gpui::{
    AnyElement, App, Context, Entity, Focusable, FontWeight, HighlightStyle, IntoElement, MouseButton, ParentElement, SharedString, Styled,
    StyledText, Subscription, Window, div, prelude::*, px,
};

use super::aliases::group_suggestions;
use super::kit::{self, card, chip, divider, field, modal, search_field, section};
use super::works_as::{self, WorksAs};
use super::{Page, SettingsWindow};
use crate::ui::controls::{ButtonKind, Tone, badge, button, button_with, icon_button, keycap, segmented, toggle};
use crate::ui::focus::{self, Ring, Scroller};
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, radius, text};
use crate::ui::text_input::{TextInput, TextInputEvent};

/// Offered while the user has none of their own, and, once they added one
/// of them, the rest until each is added: (you type, expands to, where,
/// group). Together they show a command shortcut, the cursor, a
/// placeholder and a pipe helper.
const SUGGESTIONS: &[(&str, &str, Position, &str)] = &[
    ("git a", "git add -A && git commit -m \"{cursor}\"", Position::Command, "Git"),
    ("gc", "git commit -m \"{cursor}\"", Position::Command, "Git"),
    ("dcu", "docker compose up -d", Position::Command, "Docker"),
    ("serve {port}", "python3 -m http.server {port}", Position::Command, ""),
    ("| line {n}", "| sed -n '{n}p'", Position::Anywhere, "Pipes"),
];

/// The caret drawn where `{cursor}` puts the cursor.
const CARET: &str = "▏";

/// Which expansions the list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Mine,
    Plugins,
}

/// The add/edit dialog.
struct Form {
    /// The user's expansion it changes (`None`: a new one).
    editing: Option<String>,
    /// Opened from a plugin's rule: that plugin's name.
    customizing: Option<String>,
    /// Came from the alias dialog ("Works as"): saving moves this alias
    /// (by name) into the expansions.
    from_alias: Option<String>,
    say: Entity<TextInput>,
    to: Entity<TextInput>,
    group: Entity<TextInput>,
    description: Entity<TextInput>,
    position: Position,
    /// The user picked the position: typing no longer guesses it.
    position_chosen: bool,
    /// Each placeholder's type, by name (the ones in "You type").
    kinds: BTreeMap<String, ExpansionKind>,
    /// Why the last Save didn't go through.
    error: Option<ExpansionError>,
    _subs: Vec<Subscription>,
}

/// The page's own state (the expansions themselves are host settings).
pub struct ExpansionsPage {
    filter: Entity<TextInput>,
    /// "Try it": text run through the expansions.
    try_it: Entity<TextInput>,
    scope: Scope,
    /// Groups the user folded or unfolded ([`group_key`]): user groups
    /// start open, plugin groups folded.
    toggled: HashSet<String>,
    form: Option<Box<Form>>,
    /// A suggestion was picked in this window: the ones not added yet stay
    /// on offer after the first one is.
    trying_suggestions: bool,
    /// The dialog's frame: Tab stays inside it.
    pub(super) modal_focus: gpui::FocusHandle,
    /// What had focus when the dialog opened.
    opener: Option<gpui::FocusHandle>,
    /// Where focus goes on the next frame, after the dialog closed.
    pub(super) restore: Option<gpui::FocusHandle>,
    _subs: Vec<Subscription>,
}

impl ExpansionsPage {
    pub fn new(cx: &mut Context<'_, SettingsWindow>) -> Self {
        let filter = cx.new(|cx| TextInput::new("Search what you type, commands, groups", "", cx).bare());
        let try_it = cx.new(|cx| TextInput::new("Type as at the prompt", "", cx).label("Try the expansions"));
        let subs = vec![
            cx.subscribe(&filter, |_, _, _: &TextInputEvent, cx| cx.notify()),
            cx.subscribe(&try_it, |_, _, _: &TextInputEvent, cx| cx.notify()),
        ];
        Self {
            filter,
            try_it,
            scope: Scope::All,
            toggled: HashSet::new(),
            form: None,
            trying_suggestions: false,
            modal_focus: cx.focus_handle(),
            opener: None,
            restore: None,
            _subs: subs,
        }
    }
}

/// What a row's switch and buttons act on.
#[derive(Debug, Clone)]
enum Target {
    User(String),
    Plugin { id: String, key: String },
}

fn group_key(g: &Group) -> String {
    match &g.source {
        Source::User { group } => format!("user:{}", group.to_lowercase()),
        Source::Plugin { id, .. } => format!("plugin:{id}"),
    }
}

/// `query` (lowercase) matches the row or its group's title.
fn matches(query: &str, group: &Group, r: &Row) -> bool {
    let e = &r.expansion;
    query.is_empty()
        || [e.say.as_str(), e.to.as_str(), e.description.as_str(), group.title(), r.key.as_str()]
            .iter()
            .any(|t| t.to_lowercase().contains(query))
}

/// A value to show for a placeholder in examples.
fn sample(name: &str, kind: ExpansionKind) -> &'static str {
    if kind == ExpansionKind::Integer {
        return if name == "port" { "8080" } else { "20" };
    }
    match name {
        n if n.contains("file") => "out.txt",
        n if n.contains("dir") || n.contains("path") || n.contains("folder") => "src",
        n if n.contains("branch") => "main",
        n if n.contains("host") => "example.com",
        _ => "error",
    }
}

/// `say` with each placeholder as a sample value.
fn example(e: &Expansion) -> String {
    e.say
        .split_whitespace()
        .map(|w| match w.strip_prefix('{').and_then(|w| w.strip_suffix('}')).filter(|_| !w.starts_with("{{")) {
            Some(name) => sample(name, e.inputs.get(name).map(|i| i.kind).unwrap_or_default()).to_owned(),
            None => w.replace("{{", "{").replace("}}", "}"),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What comes before an example of `e` at the prompt: nothing where a
/// command starts, a command with output before a pipe helper, a command
/// before anything else.
fn context(e: &Expansion) -> &'static str {
    match e.position {
        Position::Command => "",
        Position::Anywhere if e.say.trim_start().starts_with('|') => "ls -la ",
        Position::Anywhere => "find . -name \"*.log\" ",
    }
}

/// `text` (an expansion's `say` or `to`) with its `{placeholders}` marked
/// and `{cursor}` as a caret, for a [`StyledText`].
fn marked(text: &str, ui: Ui, pills: bool) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let placeholder = HighlightStyle {
        color: Some(ui.accent_text),
        background_color: pills.then_some(ui.accent_soft),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let caret = HighlightStyle { color: Some(ui.accent), font_weight: Some(FontWeight::BOLD), ..Default::default() };
    let mut out = String::new();
    let mut marks = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        match tail.find('}').filter(|_| tail.starts_with('{')) {
            Some(end) => {
                let name = &tail[1..end];
                let start = out.len();
                if name == CURSOR {
                    out.push_str(CARET);
                    marks.push((start..out.len(), caret));
                } else {
                    out.push_str(&tail[..=end]);
                    marks.push((start..out.len(), placeholder));
                }
                rest = &tail[end + 1..];
            }
            None => {
                out.push_str(&tail[..1]);
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    (out, marks)
}

/// A line of code with its `{placeholders}` marked.
fn code(text: &str, ui: Ui, pills: bool) -> StyledText {
    let (t, marks) = marked(text, ui, pills);
    StyledText::new(t).with_highlights(marks)
}

/// An expansion applied to `typed`, drawn as the prompt shows it: what
/// stays, what it became (accent) and the cursor.
fn expanded_line(ui: Ui, typed_kept: usize, x: &snippets::Expanded) -> StyledText {
    let mut t = x.left.clone();
    let keep = typed_kept.min(t.len());
    let mut marks = vec![(keep..t.len(), HighlightStyle { color: Some(ui.accent_text), ..Default::default() })];
    if x.space {
        t.push(' ');
    }
    let at = t.len();
    t.push_str(CARET);
    marks.push((at..t.len(), HighlightStyle { color: Some(ui.accent), font_weight: Some(FontWeight::BOLD), ..Default::default() }));
    let start = t.len();
    t.push_str(&x.right);
    if !x.right.is_empty() {
        marks.push((start..t.len(), HighlightStyle { color: Some(ui.accent_text), ..Default::default() }));
    }
    StyledText::new(t).with_highlights(marks.into_iter().filter(|(r, _)| !r.is_empty()).collect::<Vec<_>>())
}

/// Check the dialog's expansion before it goes into the draft. `editing`
/// is the user's expansion being changed (its own words aren't "taken").
pub fn check_form(h: &goatty_config::HostSettings, editing: Option<&str>, e: &Expansion) -> Result<Compiled, ExpansionError> {
    let c = snippets::compile(e)?;
    for (id, other, _) in table::user_expansions(h) {
        if Some(id.as_str()) == editing {
            continue;
        }
        if let Ok(o) = other
            && snippets::compile(&o).is_ok_and(|oc| oc.key == c.key)
        {
            return Err(ExpansionError { field: Field::Say, message: format!("You already have {}: edit that one instead", o.say) });
        }
    }
    Ok(c)
}

impl SettingsWindow {
    /// The plugins' expansions from the host's snippet list, grouped by
    /// plugin in load order: `None` while it loads.
    fn plugin_expansions(&self, cx: &App) -> Option<Vec<(String, String, Vec<Expansion>)>> {
        let list = self.plugin_snippets(cx)?;
        let mut out: Vec<(String, String, Vec<Expansion>)> = Vec::new();
        for he in list.expansions.iter().filter(|e| !e.origin.mine()) {
            match out.iter_mut().find(|p| p.0 == he.origin.owner) {
                Some(p) => p.2.push(he.rule().clone()),
                None => out.push((he.origin.owner.clone(), he.origin.name.clone(), vec![he.rule().clone()])),
            }
        }
        Some(out)
    }

    /// The expansions table for the draft (else the host's settings).
    fn expansion_table(&self, cx: &App) -> (Vec<Group>, bool) {
        let Some(h) = self.host_value() else { return (Vec::new(), false) };
        let plugins = self.plugin_expansions(cx);
        let loaded = plugins.is_some();
        let plugins = plugins.unwrap_or_default();
        let refs: Vec<PluginExpansions<'_>> =
            plugins.iter().map(|(id, name, list)| PluginExpansions { id, name, enabled: true, expansions: list }).collect();
        (table::table(h, &refs), loaded)
    }

    fn set_expansion_enabled(&mut self, target: Target, on: bool, cx: &mut Context<'_, Self>) {
        self.edit_host(cx, move |h| match &target {
            Target::User(id) => {
                if let Some(o) = h.expansions.get_mut(id).and_then(|v| v.as_object_mut()) {
                    if on {
                        o.remove("enabled");
                    } else {
                        o.insert("enabled".into(), false.into());
                    }
                }
            }
            Target::Plugin { id, key } => {
                let off = &mut h.plugins.entry(id.clone()).or_default().disabled_expansions;
                if on {
                    off.remove(key);
                } else {
                    off.insert(key.clone());
                }
            }
        });
    }

    /// Switch a whole group: on when any of it is off, else off.
    fn set_expansion_group_enabled(&mut self, group: &Group, on: bool, cx: &mut Context<'_, Self>) {
        let keys: Vec<String> = group.rows.iter().map(|r| r.key.clone()).collect();
        let plugin = group.plugin_id().map(str::to_owned);
        for k in keys {
            let target = match &plugin {
                Some(id) => Target::Plugin { id: id.clone(), key: k },
                None => Target::User(k),
            };
            self.set_expansion_enabled(target, on, cx);
        }
    }

    /// Open the dialog with `e`; `editing`: the user's expansion it changes;
    /// `customizing`: the plugin `e` comes from.
    fn open_expansion_form(
        &mut self,
        editing: Option<String>,
        customizing: Option<String>,
        e: Expansion,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let input = |cx: &mut Context<'_, Self>, placeholder: &str, label: &str, text: &str| {
            let (p, l, t) = (placeholder.to_owned(), label.to_owned(), text.to_owned());
            cx.new(|cx| TextInput::new(p, t, cx).label(l))
        };
        let say = input(cx, "gc", "You type", &e.say);
        let to = input(cx, "git commit -m \"{cursor}\"", "Expands to", &e.to);
        let group = input(cx, "Optional", "Group", &e.group);
        let description = input(cx, "Optional", "Description", &e.description);
        let mut subs = vec![cx.subscribe(&say, |v, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Changed(_) => v.sync_expansion_form(cx),
            TextInputEvent::Submitted(_) => v.save_expansion(cx),
        })];
        for i in [&to, &group, &description] {
            subs.push(cx.subscribe(i, |v, _, ev: &TextInputEvent, cx| match ev {
                TextInputEvent::Changed(_) => {
                    if let Some(f) = &mut v.expansions.form {
                        f.error = None;
                    }
                    cx.notify();
                }
                TextInputEvent::Submitted(_) => v.save_expansion(cx),
            }));
        }
        let kinds = e.placeholders().into_iter().map(|n| (n.clone(), e.inputs.get(&n).map(|i| i.kind).unwrap_or_default())).collect();
        let first = if e.say.is_empty() || customizing.is_some() { say.clone() } else { to.clone() };
        let existing = editing.is_some() || customizing.is_some() || !e.say.is_empty();
        self.expansions.form = Some(Box::new(Form {
            editing,
            customizing,
            from_alias: None,
            say,
            to,
            group,
            description,
            position: e.position,
            position_chosen: existing,
            kinds,
            error: None,
            _subs: subs,
        }));
        self.expansions.opener = window.focused(cx);
        window.focus(&first.focus_handle(cx), cx);
        cx.notify();
    }

    /// Open the dialog from the alias dialog's "Works as": `editing` an
    /// expansion it came from, else a new one that replaces alias
    /// `from_alias` when saved. Focus goes back to `opener` on Cancel.
    pub(super) fn open_expansion_form_moving(
        &mut self,
        editing: Option<String>,
        from_alias: Option<String>,
        e: Expansion,
        opener: Option<gpui::FocusHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let from_alias = if editing.is_some() { None } else { from_alias };
        self.open_expansion_form(editing, None, e, window, cx);
        if let Some(f) = &mut self.expansions.form {
            f.from_alias = from_alias;
        }
        self.expansions.opener = opener;
    }

    /// "Works as: Alias" in the dialog: what's typed goes into the alias
    /// dialog, unless it needs what only an expansion has (blanks, the
    /// cursor). Saving there moves the expansion being edited.
    pub(super) fn expansion_form_to_alias(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(f) = &self.expansions.form else { return };
        let e = self.form_expansion(f, cx);
        let (editing, from_alias) = (f.editing.clone(), f.from_alias.clone());
        let refuse = if !e.placeholders().is_empty() {
            Some(ExpansionError {
                field: Field::Say,
                message: "An alias can't have blanks to fill in: take out the {placeholders} first".into(),
            })
        } else if works_as::literal(&e.to).is_none() {
            Some(ExpansionError { field: Field::To, message: "An alias runs the command as it is: take out {cursor} first".into() })
        } else {
            None
        };
        if let Some(err) = refuse {
            if let Some(f) = &mut self.expansions.form {
                f.error = Some(err);
            }
            cx.notify();
            return;
        }
        let say = works_as::literal(&e.say).unwrap_or(e.say);
        let to = works_as::literal(&e.to).unwrap_or(e.to);
        let opener = self.expansions.opener.take();
        self.expansions.form = None;
        self.open_alias_form_moving(
            from_alias,
            editing,
            [say.as_str(), to.as_str(), e.group.as_str(), e.description.as_str()],
            opener,
            window,
            cx,
        );
    }

    /// "You type" changed: guess the position (until the user picks one) and
    /// keep a type for each placeholder.
    fn sync_expansion_form(&mut self, cx: &mut Context<'_, Self>) {
        let Some(f) = &mut self.expansions.form else { return };
        let say = f.say.read(cx).text().to_owned();
        if !f.position_chosen {
            f.position = Position::guess(&say);
        }
        let names = snippets::placeholders_of(&say);
        f.kinds.retain(|n, _| names.contains(n));
        for n in names {
            f.kinds.entry(n.clone()).or_insert_with(|| ExpansionKind::guess(&n));
        }
        f.error = None;
        cx.notify();
    }

    pub(super) fn close_expansion_form(&mut self, to_opener: bool, cx: &mut Context<'_, Self>) {
        self.expansions.form = None;
        let opener = self.expansions.opener.take().filter(|_| to_opener);
        self.expansions.restore = Some(opener.unwrap_or_else(|| self.focus.clone()));
        cx.notify();
    }

    pub(super) fn expansions_modal_open(&self) -> bool {
        self.expansions.form.is_some()
    }

    /// The expansion the dialog describes.
    fn form_expansion(&self, f: &Form, cx: &App) -> Expansion {
        let text = |e: &Entity<TextInput>| e.read(cx).text().trim().to_owned();
        let mut e = Expansion::new(text(&f.say), text(&f.to));
        e.position = f.position;
        e.group = text(&f.group);
        e.description = text(&f.description);
        e.inputs =
            f.kinds.iter().filter(|(_, k)| **k != ExpansionKind::Word).map(|(n, k)| (n.clone(), ExpansionInput { kind: *k })).collect();
        e
    }

    fn save_expansion(&mut self, cx: &mut Context<'_, Self>) {
        let Some(f) = &self.expansions.form else { return };
        let Some(h) = self.host_value() else { return };
        let e = self.form_expansion(f, cx);
        let editing = f.editing.clone();
        if let Err(err) = check_form(h, editing.as_deref(), &e) {
            if let Some(f) = &mut self.expansions.form {
                f.error = Some(err);
            }
            cx.notify();
            return;
        }
        let id = editing.clone().unwrap_or_else(|| works_as::new_expansion_id(h, &e));
        let from_alias = f.from_alias.clone();
        let enabled = match &from_alias {
            Some(name) => h.aliases.get(name).is_none_or(|a| a.enabled),
            None => {
                editing.as_ref().and_then(|id| h.expansions.get(id)).and_then(|v| v.get("enabled")).and_then(|v| v.as_bool()) != Some(false)
            }
        };
        let value = works_as::expansion_value(&e, enabled);
        self.edit_host(cx, move |h| {
            if let Some(name) = &from_alias {
                h.aliases.remove(name);
            }
            h.expansions.insert(id, value);
        });
        self.close_expansion_form(false, cx);
    }

    fn delete_expansion(&mut self, id: String, cx: &mut Context<'_, Self>) {
        if self.expansions.form.as_ref().is_some_and(|f| f.editing.as_deref() == Some(id.as_str())) {
            self.close_expansion_form(false, cx);
        }
        self.edit_host(cx, move |h| {
            h.expansions.remove(&id);
        });
    }

    fn expansion_group_open(&self, g: &Group) -> bool {
        let toggled = self.expansions.toggled.contains(&group_key(g));
        // User groups start open, plugin groups folded.
        if g.plugin_id().is_some() { toggled } else { !toggled }
    }

    // ---- Rendering ----------------------------------------------------------

    pub(super) fn expansions_page(&self, ui: Ui, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let (notes, h) = self.host_status(ui);
        let mut page = div().flex().flex_col().gap(px(20.)).children(notes).children(self.commands_intro(ui, Page::Expansions, cx));
        let Some(h) = h else { return page.into_any_element() };
        let (groups, loaded) = self.expansion_table(cx);
        page = page.child(self.expansions_top(ui, &h, &groups, cx));

        let query = self.expansions.filter.read(cx).text().trim().to_lowercase();
        let (mine, theirs): (Vec<&Group>, Vec<&Group>) = groups.iter().partition(|g| g.plugin_id().is_none());
        let count = |gs: &[&Group]| gs.iter().map(|g| g.rows.len()).sum::<usize>();
        let (mine_n, theirs_n) = (count(&mine), count(&theirs));
        let scope = self.expansions.scope;
        let set_scope = |s: Scope| {
            self.act(cx, move |v, cx| {
                v.expansions.scope = s;
                cx.notify();
            })
        };
        let new = button_with(
            "expansion-new",
            Some(Icon::Plus),
            "New expansion",
            ButtonKind::Primary,
            ui,
            self.act_window(cx, |v, window, cx| v.open_expansion_form(None, None, Expansion::default(), window, cx)),
        )
        .h(px(38.));
        page = page.child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().child(search_field(ui, "expansion-search", &self.expansions.filter, window, cx)))
                        .child(new),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(chip(ui, "expansion-all", "All", Some(mine_n + theirs_n), scope == Scope::All, set_scope(Scope::All)))
                        .child(chip(ui, "expansion-mine", "Mine", Some(mine_n), scope == Scope::Mine, set_scope(Scope::Mine)))
                        .child(chip(
                            ui,
                            "expansion-plugins",
                            "From plugins",
                            Some(theirs_n),
                            scope == Scope::Plugins,
                            set_scope(Scope::Plugins),
                        )),
                ),
        );

        let mut shown = 0;
        if scope != Scope::Plugins {
            let mut s = section(ui, "My expansions").plain();
            let added: HashSet<&str> = mine.iter().flat_map(|g| &g.rows).map(|r| r.expansion.say.as_str()).collect();
            let left: Vec<usize> = (0..SUGGESTIONS.len()).filter(|&i| !added.contains(SUGGESTIONS[i].0)).collect();
            if query.is_empty() && !left.is_empty() && (mine.is_empty() || self.expansions.trying_suggestions) {
                s = s.child(self.expansion_suggestions(ui, &left, mine.is_empty(), cx));
            }
            for g in &mine {
                let rows: Vec<&Row> = g.rows.iter().filter(|r| matches(&query, g, r)).collect();
                if !rows.is_empty() {
                    shown += rows.len();
                    s = s.child(self.expansion_group(ui, g, &rows, !query.is_empty(), cx));
                }
            }
            if !mine.is_empty() || query.is_empty() {
                page = page.child(s);
            }
        }
        if scope != Scope::Mine {
            let mut s = section(ui, "From plugins").desc("Switch off the ones you don't want, or customize one to make it yours").plain();
            if !loaded {
                s = s.child(kit::hint(ui, "Loading the plugins' expansions…").px(px(4.)));
            }
            let mut any = false;
            for g in &theirs {
                let rows: Vec<&Row> = g.rows.iter().filter(|r| matches(&query, g, r)).collect();
                if !rows.is_empty() {
                    any = true;
                    shown += rows.len();
                    s = s.child(self.expansion_group(ui, g, &rows, !query.is_empty(), cx));
                }
            }
            if theirs.is_empty() && loaded {
                s = s.child(
                    card(ui).child(
                        kit::row(ui, "Plugins can bring expansions too")
                            .icon(Icon::Puzzle)
                            .desc("Basics brings | top, | freq, 2null and more. Browse the plugins")
                            .on_click("expansion-browse", self.listener_go(cx, Page::Plugins)),
                    ),
                );
                any = true;
            }
            if any || query.is_empty() {
                page = page.child(s);
            }
        }
        if shown == 0 && !query.is_empty() {
            page = page.child(card(ui).child(kit::empty(
                ui,
                Icon::Search,
                "No expansion matches",
                "Search looks at what you type, what it expands to, descriptions and groups.",
            )));
        }
        page.child(kit::hint(ui, "From a shell on the host: goattyd expansion list, add, enable, disable, remove.").px(px(4.)))
            .into_any_element()
    }

    /// The main switch and "Try it", in one card.
    fn expansions_top(&self, ui: Ui, h: &goatty_config::HostSettings, groups: &[Group], cx: &Context<'_, Self>) -> AnyElement {
        let on = h.shell.expansions;
        let mono = kit::mono(cx);
        let mut top = card(ui).child(
            kit::row(ui, "Expand as you type").desc("Space expands the words before the cursor; Backspace right after undoes it").control(
                toggle("expansions-on", on, ui, self.host(cx, move |h| h.shell.expansions = !on)).aria_label("Expand as you type"),
            ),
        );
        if !on {
            return top.into_any_element();
        }
        // zsh only: PowerShell has no line below the prompt to show it on.
        if !self.host_is_windows() {
            let hint = h.shell.expansion_hint;
            top = top.child(divider(ui)).child(
                kit::row(ui, "Show what was expanded")
                    .desc("A dim line below the prompt with what the words became and that Backspace undoes it")
                    .control(
                        toggle("expansion-hint", hint, ui, self.host(cx, move |h| h.shell.expansion_hint = !hint))
                            .aria_label("Show what was expanded"),
                    ),
            );
        }
        // The rules in the order new shells try them: yours (by id), then the plugins'.
        let mut mine: Vec<(&Group, &Row)> =
            groups.iter().filter(|g| g.plugin_id().is_none()).flat_map(|g| g.rows.iter().map(move |r| (g, r))).collect();
        mine.sort_by(|a, b| a.1.key.cmp(&b.1.key));
        let theirs = groups.iter().filter(|g| g.plugin_id().is_some()).flat_map(|g| g.rows.iter().map(move |r| (g, r)));
        let rules: Vec<(Compiled, String, &Expansion)> = mine
            .into_iter()
            .chain(theirs)
            .filter(|(_, r)| r.active)
            .filter_map(|(g, r)| {
                let from = if g.plugin_id().is_some() { g.title().to_owned() } else { "Yours".to_owned() };
                snippets::compile(&r.expansion).ok().map(|c| (c, from, &r.expansion))
            })
            .collect();
        let typed = self.expansions.try_it.read(cx).text().to_owned();
        let trimmed = typed.trim_end();
        let hit = (!trimmed.is_empty()).then(|| rules.iter().find_map(|(c, from, e)| c.apply(trimmed).map(|x| (x, from, *e)))).flatten();
        let line = match &hit {
            Some((x, from, e)) => {
                // What stayed as typed: up to where the rule's words start.
                let kept = trimmed.len() - snippets::compile(e).ok().and_then(|c| regex_match_len(&c, trimmed)).unwrap_or(0);
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Icon::ArrowRight.svg().size(px(14.)).text_color(ui.faint))
                    .child(div().flex_1().min_w_0().truncate().font_family(mono.clone()).child(expanded_line(ui, kept, x)))
                    .child(badge(format!("{from} · {}", e.say), Tone::Neutral, ui))
                    .into_any_element()
            }
            None => {
                let example = rules.first().map(|(_, _, e)| format!("{}{}", context(e), example(e)));
                let hint = match (&example, trimmed.is_empty()) {
                    (Some(ex), true) => format!("Type as you would at the prompt, like {ex}"),
                    (None, true) => "Type as you would at the prompt".to_owned(),
                    (_, false) => "Nothing to expand at the end".to_owned(),
                };
                div().text_size(px(text::SMALL)).text_color(ui.faint).child(SharedString::from(hint)).into_any_element()
            }
        };
        top = top.child(divider(ui)).child(
            kit::row(ui, "Try it").below(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(10.))
                    .rounded(px(radius::of(radius::CONTROL)))
                    .bg(ui.bg)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .font_family(mono.clone())
                            .child(div().text_color(ui.success).child("❯"))
                            .child(div().flex_1().child(self.expansions.try_it.clone())),
                    )
                    .child(div().px(px(2.)).text_size(px(text::LABEL)).child(line)),
            ),
        );
        top.into_any_element()
    }

    /// Quick starts: the [`SUGGESTIONS`] at `left` (not added yet). `empty`:
    /// the user has no expansions, so this is the page's empty state.
    fn expansion_suggestions(&self, ui: Ui, left: &[usize], empty: bool, cx: &Context<'_, Self>) -> AnyElement {
        let mono = kit::mono(cx);
        let mut chips = div().flex().flex_wrap().justify_center().gap(px(8.));
        for &i in left {
            let (say, to, position, group) = SUGGESTIONS[i];
            let eid: gpui::ElementId = SharedString::from(format!("expansion-suggest-{i}")).into();
            let chip = div()
                .id(eid.clone())
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!("Add expansion {say}: {to}")))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(30.))
                .px(px(12.))
                .rounded(px(radius::of(8.)))
                .border_1()
                .border_color(ui.border)
                .cursor_pointer()
                .hover(|s| s.bg(ui.field))
                .text_size(px(text::SMALL))
                .font_family(mono.clone())
                .child(div().font_weight(FontWeight::BOLD).child(code(say, ui, false)))
                .child(Icon::ArrowRight.svg().size(px(12.)).text_color(ui.faint))
                .child(div().text_color(ui.muted).child(code(to, ui, false)))
                .on_click({
                    let f = self.act_window(cx, move |v, window, cx| {
                        v.expansions.trying_suggestions = true;
                        let mut e = Expansion { position, group: group.to_owned(), ..Expansion::new(say, to) };
                        for n in e.placeholders() {
                            let kind = ExpansionKind::guess(&n);
                            if kind != ExpansionKind::Word {
                                e.inputs.insert(n, ExpansionInput { kind });
                            }
                        }
                        v.open_expansion_form(None, None, e, window, cx)
                    });
                    move |_, window, cx| f(window, cx)
                });
            chips = chips.child(focus::tab(chip, &eid, ui, Ring::Outer, Scroller::Page));
        }
        if !empty {
            return card(ui)
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child("Recommended"))
                .child(chips.justify_start())
                .into_any_element();
        }
        card(ui)
            .pb(px(20.))
            .child(kit::empty(
                ui,
                Icon::Replace,
                "No expansions of your own yet",
                "Type gc and Space: it becomes git commit -m \"\" with the cursor inside. Want the command hidden? Make it an alias. Or start with one of these:",
            ))
            .child(chips.px(px(20.)))
            .into_any_element()
    }

    fn expansion_group(&self, ui: Ui, g: &Group, rows: &[&Row], filtering: bool, cx: &Context<'_, Self>) -> AnyElement {
        let key = group_key(g);
        let open = filtering || self.expansion_group_open(g);
        let any_on = g.rows.iter().any(|r| r.enabled);
        let active = g.rows.iter().filter(|r| r.active).count();
        let plugin = g.plugin_id().is_some();
        let count = if active == g.rows.len() { format!("{active}") } else { format!("{active} of {}", g.rows.len()) };
        let title = g.title().to_owned();
        let header_id: gpui::ElementId = SharedString::from(format!("expansion-fold-{key}")).into();
        let header = div()
            .id(header_id.clone())
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(title.clone()))
            .aria_expanded(open)
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(52.))
            .px(px(16.))
            .cursor_pointer()
            .hover(|s| s.bg(ui.surface_hover))
            .rounded_t(px(radius::of(radius::CARD)))
            .when(!open, |d| d.rounded_b(px(radius::of(radius::CARD))))
            .child((if open { Icon::ChevronDown } else { Icon::ChevronRight }).svg().size(px(15.)).text_color(ui.muted))
            .when(plugin, |d| d.child(Icon::Puzzle.svg().size(px(15.)).text_color(ui.muted)))
            .child(div().text_size(px(text::BODY)).font_weight(FontWeight::SEMIBOLD).child(SharedString::from(title.clone())))
            .child(div().text_size(px(text::SMALL)).text_color(ui.faint).child(SharedString::from(count)))
            .child(div().flex_1())
            .child({
                let group = g.clone();
                toggle(
                    SharedString::from(format!("expansion-all-{key}")),
                    any_on,
                    ui,
                    self.act(cx, move |v, cx| v.set_expansion_group_enabled(&group, !any_on, cx)),
                )
                .aria_label(SharedString::from(format!("All {title} expansions")))
            })
            .on_click({
                let key = key.clone();
                cx.listener(move |v, _, _, cx| {
                    if !v.expansions.toggled.remove(&key) {
                        v.expansions.toggled.insert(key.clone());
                    }
                    cx.notify();
                })
            });
        let header = focus::tab(header, &header_id, ui, Ring::Inner, Scroller::Page);
        let mut c = card(ui).child(header);
        if open {
            c = c.child(div().h(px(1.)).bg(ui.divider));
            for (i, r) in rows.iter().enumerate() {
                if i > 0 {
                    c = c.child(divider(ui));
                }
                c = c.child(self.expansion_row(ui, g, r, cx));
            }
        }
        c.into_any_element()
    }

    fn expansion_row(&self, ui: Ui, g: &Group, r: &Row, cx: &Context<'_, Self>) -> AnyElement {
        let mono = kit::mono(cx);
        let e = &r.expansion;
        let target = match g.plugin_id() {
            Some(id) => Target::Plugin { id: id.to_owned(), key: r.key.clone() },
            None => Target::User(r.key.clone()),
        };
        let gid = SharedString::from(format!("expansion-row-{}-{}", group_key(g), r.key));
        let id = |what: &str| SharedString::from(format!("expansion-{what}-{}-{}", group_key(g), r.key));
        let on = r.enabled;
        let dim = |d: gpui::Div| if r.active { d } else { d.opacity(0.7) };

        // You type: the words, and where they expand under them.
        let trigger = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .w(px(210.))
            .min_w(px(110.))
            .flex_shrink(1.)
            .child(
                div()
                    .font_family(mono.clone())
                    .text_size(px(text::BODY))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if r.active { ui.text } else { ui.faint })
                    .truncate()
                    .child(code(&e.say, ui, true)),
            )
            .child(div().text_size(px(text::CAPTION)).text_color(ui.faint).child(e.position.label()));
        // Expands to: the command, its description and what's going on.
        let mut result = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .flex_1()
            .min_w_0()
            .child(div().font_family(mono.clone()).text_size(px(text::LABEL)).text_color(ui.text).truncate().child(code(&e.to, ui, false)))
            .when(!e.description.is_empty(), |d| {
                d.child(div().text_size(px(text::SMALL)).text_color(ui.muted).truncate().child(SharedString::from(e.description.clone())))
            });
        if let Some(n) = &r.note {
            let color = if r.error.is_some() {
                ui.danger
            } else if r.active {
                ui.accent_text
            } else if r.enabled {
                ui.warning
            } else {
                ui.faint
            };
            result = result.child(div().text_size(px(text::SMALL)).text_color(color).child(SharedString::from(n.clone())));
        }

        // Hidden until the row is hovered or focus is in it, never `invisible()`.
        let actions_id: gpui::ElementId = id("actions").into();
        let header_id: gpui::ElementId = SharedString::from(format!("expansion-fold-{}", group_key(g))).into();
        let actions =
            focus::show_when_focused(div().flex().gap(px(2.)).opacity(0.).group_hover(gid.clone(), |s| s.opacity(1.)), &actions_id);
        let actions = match &target {
            Target::User(key) => {
                let (edit_key, delete_key, say) = (key.clone(), key.clone(), e.say.clone());
                actions
                    .child(icon_button(
                        id("edit"),
                        Icon::Pencil,
                        format!("Edit {say}"),
                        ui,
                        self.act_window(cx, move |v, window, cx| {
                            let Some(h) = v.host_value() else { return };
                            let found = table::user_expansions(h).into_iter().find(|(id, _, _)| *id == edit_key);
                            let e = match found {
                                Some((_, Ok(e), _)) => e,
                                // Broken: edit what's there.
                                _ => {
                                    let raw = h.expansions.get(&edit_key);
                                    let f = |k: &str| raw.and_then(|v| v.get(k)).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
                                    Expansion {
                                        position: Position::guess(&f("say")),
                                        group: f("group"),
                                        ..Expansion::new(f("say"), f("to"))
                                    }
                                }
                            };
                            v.open_expansion_form(Some(edit_key.clone()), None, e, window, cx);
                        }),
                    ))
                    .child({
                        let (key, header) = (key.clone(), header_id.clone());
                        icon_button(
                            id("works-as"),
                            Icon::Tag,
                            format!("Turn {} into an alias", e.say),
                            ui,
                            self.act_window(cx, move |v, window, cx| v.turn_expansion_into_alias(key.clone(), header.clone(), window, cx)),
                        )
                    })
                    .child(icon_button(
                        id("delete"),
                        Icon::Trash,
                        format!("Delete {}", e.say),
                        ui,
                        self.act_window(cx, move |v, window, cx| {
                            // The row is going: focus waits on the group's header.
                            focus::hand_over(&v.focus, focus::Handover::Control(header_id.clone()), window, cx);
                            v.delete_expansion(delete_key.clone(), cx);
                        }),
                    ))
            }
            Target::Plugin { .. } => {
                let mine = r.note.as_deref() == Some("Replaced by yours");
                let (copy, plugin) = (e.clone(), g.title().to_owned());
                actions.when(!mine, |d| {
                    d.child(icon_button(
                        id("customize"),
                        Icon::Pencil,
                        format!("Customize {} (yours replaces {plugin}'s)", copy.say),
                        ui,
                        self.act_window(cx, move |v, window, cx| {
                            let e = Expansion { id: String::new(), os: Vec::new(), shells: Vec::new(), ..copy.clone() };
                            v.open_expansion_form(None, Some(plugin.clone()), e, window, cx)
                        }),
                    ))
                })
            }
        };
        div()
            .id(gid.clone())
            .group(gid.clone())
            .flex()
            .items_center()
            .gap(px(14.))
            .min_h(px(58.))
            .px(px(16.))
            .py(px(8.))
            .hover(|s| s.bg(ui.surface_hover))
            .child({
                let target = target.clone();
                toggle(id("on"), on, ui, self.act(cx, move |v, cx| v.set_expansion_enabled(target.clone(), !on, cx)))
                    .aria_label(SharedString::from(format!("Expansion {}", e.say)))
            })
            .child(dim(trigger))
            .child(dim(result))
            .child(actions)
            .into_any_element()
    }

    /// The add/edit dialog, while it's open.
    pub(super) fn expansion_modal(&self, ui: Ui, window: &Window, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let f = self.expansions.form.as_ref()?;
        let h = self.host_value()?;
        let mono = kit::mono(cx);
        let e = self.form_expansion(f, cx);
        let error_for = |field: &dyn Fn(&Field) -> bool| {
            f.error.as_ref().filter(|err| field(&err.field)).map(|err| {
                div().text_size(px(text::SMALL)).text_color(ui.danger).child(SharedString::from(err.message.clone())).into_any_element()
            })
        };
        let this = cx.entity().downgrade();

        // "Expands to" with one-click helpers for the syntax.
        let mut helpers: Vec<AnyElement> = Vec::new();
        let mut helper = |label: String, insert: String, n: usize| {
            let to = f.to.clone();
            let eid: gpui::ElementId = SharedString::from(format!("expansion-insert-{n}")).into();
            let el = div()
                .id(eid.clone())
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!("Insert {insert}")))
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(24.))
                .px(px(8.))
                .rounded(px(radius::of(radius::SMALL)))
                .bg(ui.field)
                .cursor_pointer()
                .hover(|s| s.bg(ui.field_hover))
                .text_size(px(text::CAPTION))
                .text_color(ui.muted)
                .child(Icon::Plus.svg().size(px(11.)).text_color(ui.muted))
                .child(SharedString::from(label))
                .on_click(move |_, window, cx| {
                    to.update(cx, |t, cx| t.insert(&insert, cx));
                    window.focus(&to.focus_handle(cx), cx);
                });
            helpers.push(focus::tab(el, &eid, ui, Ring::Outer, Scroller::Page).into_any_element());
        };
        if !e.to.contains("{cursor}") {
            helper("Cursor".into(), "{cursor}".into(), 0);
        }
        for (i, n) in f.kinds.keys().enumerate().filter(|(_, n)| !e.to.contains(&format!("{{{n}}}"))) {
            helper(format!("{{{n}}}"), format!("{{{n}}}"), i + 1);
        }
        let to_label = div()
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_size(px(text::SMALL)).font_weight(FontWeight::MEDIUM).text_color(ui.muted).child("Expands to"))
            .child(div().flex().items_center().gap(px(6.)).children(helpers));

        // A type for each placeholder.
        let placeholders = (!f.kinds.is_empty()).then(|| {
            let mut strip = div().flex().flex_col().gap(px(8.)).p(px(12.)).rounded(px(radius::of(radius::CONTROL))).bg(ui.bg);
            for (i, (name, kind)) in f.kinds.iter().enumerate() {
                let (this, name2) = (this.clone(), name.clone());
                let pick = segmented(
                    &format!("expansion-kind-{i}"),
                    &[(ExpansionKind::Word, "Any word"), (ExpansionKind::Integer, "Whole number")],
                    kind,
                    ui,
                    move |k, _, cx| {
                        let _ = this.update(cx, |v, cx| {
                            if let Some(f) = &mut v.expansions.form {
                                f.kinds.insert(name2.clone(), k);
                                f.error = None;
                            }
                            cx.notify();
                        });
                    },
                );
                strip = strip.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .px(px(6.))
                                .rounded(px(radius::of(radius::SMALL)))
                                .bg(ui.accent_soft)
                                .text_color(ui.accent_text)
                                .font_family(mono.clone())
                                .text_size(px(text::LABEL))
                                .child(SharedString::from(format!("{{{name}}}"))),
                        )
                        .child(div().flex_1().text_size(px(text::SMALL)).text_color(ui.muted).child("matches"))
                        .child(pick),
                );
            }
            strip.children(error_for(&|f: &Field| matches!(f, Field::Input(_))))
        });

        // Where it expands.
        let position = {
            let this = this.clone();
            segmented(
                "expansion-position",
                &[(Position::Command, "Start of a command"), (Position::Anywhere, "Anywhere")],
                &f.position,
                ui,
                move |p, _, cx| {
                    let _ = this.update(cx, |v, cx| {
                        if let Some(f) = &mut v.expansions.form {
                            f.position = p;
                            f.position_chosen = true;
                            f.error = None;
                        }
                        cx.notify();
                    });
                },
            )
        };
        let position_desc = match f.position {
            Position::Command => "At the start of the line, or after |, &&, ; or sudo. Never inside arguments.",
            Position::Anywhere => "After any space on the line: for pipes (| top), redirections and flags.",
        };
        let advice = snippets::advice(&e);

        // The group field completes the user's groups.
        let groups = table::user_groups(h);
        let typed = f.group.read(cx).text().to_owned();
        let suggestions = if f.group.read(cx).is_focused(window) { group_suggestions(&groups, &typed) } else { Vec::new() };
        let group_input = div().relative().child(f.group.clone()).when(!suggestions.is_empty(), |d| {
            let mut list = kit::menu(ui, "expansion-group-menu").min_w(px(180.)).max_h(px(200.));
            for (n, g) in suggestions.into_iter().enumerate() {
                let input = f.group.clone();
                let label = g.clone();
                list =
                    list.child(
                        kit::menu_item_mouse(ui, SharedString::from(format!("expansion-group-{n}")), label.into(), None, false)
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                input.update(cx, |input, cx| input.set_text(g.clone(), cx));
                                window.focus(&input.focus_handle(cx), cx);
                            }),
                    );
            }
            d.child(div().absolute().top(px(40.)).left_0().child(gpui::deferred(gpui::anchored().child(list)).with_priority(3)))
        });

        // What Space does, in a likely place.
        let preview = snippets::compile(&e).ok().and_then(|c| {
            let before = format!("{}{}", context(&e), example(&e));
            c.apply(&before).map(|x| {
                let kept = before.len() - regex_match_len(&c, &before).unwrap_or(0);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(12.))
                    .rounded(px(radius::of(radius::CONTROL)))
                    .bg(ui.bg)
                    .font_family(mono.clone())
                    .text_size(px(text::LABEL))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().text_color(ui.success).child("❯"))
                            .child(div().text_color(ui.text).child(SharedString::from(before.clone())))
                            .child(keycap("Space", ui)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(div().text_color(ui.success).child("❯"))
                            .child(div().flex_1().min_w_0().text_color(ui.text).child(expanded_line(ui, kept, &x))),
                    )
            })
        });

        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .when(f.customizing.is_none(), |d| d.child(self.works_as_field(ui, WorksAs::Expansion, cx)))
            .when_some(f.customizing.clone(), |d, plugin| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(text::SMALL))
                        .text_color(ui.muted)
                        .child(Icon::Info.svg().size(px(14.)).text_color(ui.muted))
                        .child(SharedString::from(format!(
                            "Saving makes it yours: it replaces {plugin}'s. Delete yours to get {plugin}'s back."
                        ))),
                )
            })
            .child(
                field(ui, "You type", div().font_family(mono.clone()).child(f.say.clone()))
                    .children(error_for(&|f: &Field| matches!(f, Field::Say | Field::Id))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(to_label)
                    .child(div().font_family(mono.clone()).child(f.to.clone()))
                    .children(error_for(&|f: &Field| matches!(f, Field::To)))
                    .child(kit::hint(ui, "{name} in what you type is one word, used again here. {cursor} is where the cursor goes.")),
            )
            .children(placeholders)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().text_size(px(text::SMALL)).font_weight(FontWeight::MEDIUM).text_color(ui.muted).child("Where it expands"))
                    .child(div().flex().child(position))
                    .child(kit::hint(ui, position_desc))
                    .when_some(advice, |d, a| {
                        d.child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(6.))
                                .text_size(px(text::SMALL))
                                .text_color(ui.warning)
                                .child(Icon::TriangleAlert.svg().size(px(14.)).text_color(ui.warning))
                                .child(div().flex_1().child(SharedString::from(a))),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(field(ui, "Group", group_input).w(px(150.)))
                    .child(field(ui, "Description", f.description.clone()).flex_1()),
            )
            .children(preview);
        let title = match (&f.editing, &f.customizing) {
            (None, None) if f.from_alias.is_some() => "Turn into an expansion",
            (Some(_), _) => "Edit expansion",
            (None, Some(_)) => "Customize expansion",
            (None, None) => "New expansion",
        };
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(button("expansion-cancel", "Cancel", ButtonKind::Ghost, ui, self.act(cx, |v, cx| v.close_expansion_form(true, cx))))
            .child(button(
                "expansion-save",
                if f.editing.is_some() || f.from_alias.is_some() { "Save" } else { "Add expansion" },
                ButtonKind::Primary,
                ui,
                self.act(cx, |v, cx| v.save_expansion(cx)),
            ));
        Some(
            modal(ui, "expansion-modal", title, body, footer)
                .track_focus(&self.expansions.modal_focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| v.close_expansion_form(true, cx)))
                .into_any_element(),
        )
    }
}

/// How much of the end of `left` the rule's words take (without the part
/// before them it keeps, like the space or `sudo `).
fn regex_match_len(c: &Compiled, left: &str) -> Option<usize> {
    let re = regex::Regex::new(&c.re).ok()?;
    let caps = re.captures(left)?;
    let whole = caps.get(0)?;
    Some(whole.len() - caps.get(1).map_or(0, |m| m.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_and_the_cursor_are_marked() {
        let ui = Ui::from_theme(&goatty_config::find_theme("goatty-night").unwrap().colors);
        let (t, marks) = marked("git commit -m \"{cursor}\" {n} {{x}}", ui, true);
        assert_eq!(t, "git commit -m \"▏\" {n} {x}");
        let spans: Vec<&str> = marks.iter().map(|(r, _)| &t[r.clone()]).collect();
        assert_eq!(spans, ["▏", "{n}"]);
    }

    #[test]
    fn examples_fill_in_the_placeholders() {
        let mut top = Expansion::new("| top {n}", "| head -n {n}");
        top.inputs.insert("n".into(), ExpansionInput { kind: ExpansionKind::Integer });
        assert_eq!(format!("{}{}", context(&top), example(&top)), "ls -la | top 20");
        let gc = Expansion { position: Position::Command, ..Expansion::new("gc", "git commit") };
        assert_eq!(format!("{}{}", context(&gc), example(&gc)), "gc");
        let null = Expansion::new("2null", "2>/dev/null");
        assert_eq!(format!("{}{}", context(&null), example(&null)), "find . -name \"*.log\" 2null");
        assert_eq!(example(&Expansion::new("| save {file}", "x")), "| save out.txt");
        let c = snippets::compile(&top).unwrap();
        assert_eq!(regex_match_len(&c, "ls -la | top 20"), Some("| top 20".len()));
    }

    #[test]
    fn the_form_refuses_words_you_have_already() {
        let mut h = goatty_config::HostSettings::default();
        h.expansions.insert("gc".into(), serde_json::json!({"say": "gc", "to": "git commit"}));
        let again = Expansion::new("gc", "git clean");
        let err = check_form(&h, None, &again).unwrap_err();
        assert_eq!(err.field, Field::Say);
        assert!(err.message.contains("already have gc"), "{err:?}");
        assert!(check_form(&h, Some("gc"), &again).is_ok(), "editing keeps its own words");
        assert_eq!(check_form(&h, None, &Expansion::new("gd", " ")).unwrap_err().field, Field::To);
    }

    #[test]
    fn filtering() {
        let g = Group { source: Source::User { group: "Git".into() }, rows: Vec::new() };
        let r = Row {
            key: "gc".into(),
            expansion: Expansion { description: "Commit".into(), ..Expansion::new("gc", "git commit") },
            error: None,
            enabled: true,
            active: true,
            note: None,
        };
        for q in ["", "gc", "commit", "git"] {
            assert!(matches(q, &g, &r), "{q}");
        }
        assert!(!matches("docker", &g, &r));
    }
}
