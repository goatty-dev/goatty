//! Alias or expansion is one decision (#532): "gs means git status" can
//! run hidden (an alias) or turn into the command as you type (an
//! expansion). These move one of the user's own entries between
//! `aliases` and `expansions` in `host.json`, keeping its name, command,
//! group, description and switch. Plugin entries aren't moved: they're
//! customized as a copy, as before.
//!
//! The dialogs' "Works as" switch and the rows' "Turn into …" buttons use
//! these; the pages' introductions are here too, since the four Commands
//! pages say what they're for and which neighbour to use instead.

use goatty_config::{HostSettings, UserAlias, alias_name_problem};
use goatty_plugin::snippets::{Expansion, Position};
use goatty_shell::expansions as table;
use gpui::{
    AnyElement, Context, ElementId, FontWeight, HighlightStyle, IntoElement, ParentElement, SharedString, Styled, StyledText, Window, div,
    px,
};

use super::kit::{self, card, divider};
use super::{Page, SettingsWindow};
use crate::toast::{self, Toast};
use crate::ui::controls::segmented;
use crate::ui::focus;
use crate::ui::style::{Ui, text};

/// What an alias or an expansion is, in the dialogs' "Works as".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorksAs {
    Alias,
    Expansion,
}

impl WorksAs {
    pub const OPTIONS: [(WorksAs, &'static str); 2] = [(WorksAs::Alias, "Alias"), (WorksAs::Expansion, "Expansion")];

    /// One line under the switch: what the choice does.
    pub fn hint(self) -> &'static str {
        match self {
            WorksAs::Alias => "Runs the command when you press Enter; you only see the short name.",
            WorksAs::Expansion => "Turns into the command when you press Space, so you see it and can change it first.",
        }
    }
}

/// An alias's command as an expansion's "Expands to": braces are written
/// twice there (`{` is a placeholder).
pub fn escape(command: &str) -> String {
    command.replace('{', "{{").replace('}', "}}")
}

/// An expansion's text with its doubled braces made single again; `None`
/// when it has a placeholder or `{cursor}` (or a stray brace).
pub fn literal(t: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '{' || c == '}' {
            if chars.peek() != Some(&c) {
                return None;
            }
            chars.next();
        }
        out.push(c);
    }
    Some(out)
}

/// Why expansion `e` can't work as an alias (`None`: it can). An alias is
/// one word that runs one fixed command.
pub fn alias_problem(e: &Expansion) -> Option<String> {
    let say = e.say.trim();
    if !e.placeholders().is_empty() {
        return Some(format!("{say} has blanks you fill in as you type; an alias can't have those."));
    }
    let Some(to) = literal(&e.to) else {
        return Some(format!("{say} puts the cursor inside the command; an alias runs it as it is."));
    };
    if to.trim().is_empty() {
        return Some("It doesn't expand to a command yet.".into());
    }
    let Some(name) = literal(say) else { return Some(format!("{say} can't be an alias name.")) };
    if let Some(why) = alias_name_problem(&name) {
        return Some(format!("{name} can't be an alias name: {why}."));
    }
    if !e.os.is_empty() || !e.shells.is_empty() {
        return Some(format!("{name} only works on some systems or shells; an alias works everywhere."));
    }
    None
}

/// The expansion an alias becomes (it expands where a command starts, like
/// an alias works).
pub fn expansion_of(name: &str, a: &UserAlias) -> Expansion {
    Expansion {
        position: Position::Command,
        group: a.group.clone(),
        description: a.description.clone(),
        ..Expansion::new(name, escape(&a.command))
    }
}

/// The alias an expansion becomes, by name (`Err`: why it can't).
pub fn alias_of(e: &Expansion, enabled: bool) -> Result<(String, UserAlias), String> {
    if let Some(why) = alias_problem(e) {
        return Err(why);
    }
    let name = literal(e.say.trim()).unwrap_or_default();
    let command = literal(e.to.trim()).unwrap_or_default();
    Ok((name, UserAlias { command, group: e.group.clone(), description: e.description.clone(), enabled }))
}

/// An expansion's value in `host.json`, with `"enabled": false` when it's off.
pub fn expansion_value(e: &Expansion, enabled: bool) -> serde_json::Value {
    let mut value = serde_json::to_value(e).unwrap_or_default();
    if let (false, Some(o)) = (enabled, value.as_object_mut()) {
        o.insert("enabled".into(), false.into());
    }
    value
}

/// A new id for expansion `e` among the user's.
pub fn new_expansion_id(h: &HostSettings, e: &Expansion) -> String {
    super::snippets::slug(e.say.trim_start_matches(['|', ' ']), &|c| h.expansions.contains_key(c))
}

/// Turn the user's alias `name` into an expansion: its id. `Err` (and `h`
/// unchanged) says why it can't.
pub fn alias_to_expansion(h: &mut HostSettings, name: &str) -> Result<String, String> {
    let a = h.aliases.get(name).ok_or_else(|| format!("There's no alias {name}."))?.clone();
    let e = expansion_of(name, &a);
    super::expansions::check_form(h, None, &e).map_err(|err| err.message)?;
    let id = new_expansion_id(h, &e);
    h.aliases.remove(name);
    h.expansions.insert(id.clone(), expansion_value(&e, a.enabled));
    Ok(id)
}

/// Turn the user's expansion `id` into an alias: its name. `Err` (and `h`
/// unchanged) says why it can't.
pub fn expansion_to_alias(h: &mut HostSettings, id: &str) -> Result<String, String> {
    let (e, enabled) = match table::user_expansions(h).into_iter().find(|(i, _, _)| i == id) {
        Some((_, Ok(e), enabled)) => (e, enabled),
        Some((_, Err(err), _)) => return Err(format!("Fix it first: {}", err.message)),
        None => return Err("There's no such expansion.".into()),
    };
    let (name, alias) = alias_of(&e, enabled)?;
    if h.aliases.contains_key(&name) {
        return Err(format!("You already have an alias {name}: edit that one, or delete it first."));
    }
    h.expansions.remove(id);
    h.aliases.insert(name.clone(), alias);
    Ok(name)
}

/// What a Commands page says first: what it's for, with an example, and
/// the neighbour to use instead.
struct Intro {
    /// The line, with `code` spans in backticks.
    line: &'static str,
    /// "Want …?" and the page that does it.
    instead: &'static str,
    neighbour: Page,
}

fn intro(page: Page) -> Option<Intro> {
    Some(match page {
        Page::Aliases => Intro {
            line: "Type `gs` and Enter: it runs `git status`. You only ever see the short name.",
            instead: "Want to see the command before it runs? Make it an expansion",
            neighbour: Page::Expansions,
        },
        Page::Expansions => Intro {
            line: "Type `gs` and Space: it becomes `git status`, so you see and can change it before it runs.",
            instead: "Want the command hidden? Make it an alias",
            neighbour: Page::Aliases,
        },
        Page::Snippets => Intro {
            line: "Pick one in the snippet picker and fill in its blanks: `ssh {host}` asks for the host.",
            instead: "Always the same command? An alias is quicker",
            neighbour: Page::Aliases,
        },
        Page::Commands => Intro {
            line: "Run a program or send keys from the command palette or a key: `lazygit` in a split.",
            instead: "Only for the shell's prompt? Make it an alias",
            neighbour: Page::Aliases,
        },
        _ => return None,
    })
}

/// `line` without its backticks, the spans between them stressed.
fn with_code(line: &str, ui: Ui) -> StyledText {
    let mut t = String::new();
    let mut marks = Vec::new();
    for (i, part) in line.split('`').enumerate() {
        let start = t.len();
        t.push_str(part);
        if i % 2 == 1 {
            marks.push((
                start..t.len(),
                HighlightStyle { font_weight: Some(FontWeight::BOLD), color: Some(ui.accent_text), ..Default::default() },
            ));
        }
    }
    StyledText::new(t).with_highlights(marks)
}

impl SettingsWindow {
    /// A row's "Turn into an expansion". The row goes: focus waits on `header`.
    pub(super) fn turn_alias_into_expansion(&mut self, name: String, header: ElementId, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_entry(header, Page::Expansions, window, cx, move |h| {
            alias_to_expansion(h, &name).map(|_| format!("{name} is an expansion now"))
        });
    }

    /// A row's "Turn into an alias". The row goes: focus waits on `header`.
    pub(super) fn turn_expansion_into_alias(&mut self, id: String, header: ElementId, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_entry(header, Page::Aliases, window, cx, move |h| {
            expansion_to_alias(h, &id).map(|name| format!("{name} is an alias now"))
        });
    }

    /// Try `f` on a copy first: refused, say why; else make the same
    /// change in the draft and offer to show where the entry went.
    fn move_entry(
        &mut self,
        header: ElementId,
        to: Page,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        f: impl Fn(&mut HostSettings) -> Result<String, String> + 'static,
    ) {
        let Some(mut copy) = self.host_value().cloned() else { return };
        let t = match f(&mut copy) {
            Ok(done) => {
                focus::hand_over(&self.focus, focus::Handover::Control(header), window, cx);
                self.edit_host(cx, move |h| {
                    let _ = f(h);
                });
                let this = cx.entity().downgrade();
                Toast::success(done).action(format!("Show in {}", to.title()), move |_, cx| {
                    let _ = this.update(cx, |v, cx| v.go(to, cx));
                })
            }
            Err(why) => Toast::info(match to {
                Page::Aliases => "It can't be an alias",
                _ => "It can't be an expansion",
            })
            .body(why),
        };
        toast::show_in(window, cx, t.key("settings.works-as"));
    }

    /// The dialogs' "Works as: Alias | Expansion": switching moves what's
    /// typed into the other dialog.
    pub(super) fn works_as_field(&self, ui: Ui, current: WorksAs, cx: &Context<'_, Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let pick = segmented("works-as", &WorksAs::OPTIONS, &current, ui, move |w, window, cx| {
            if w == current {
                return;
            }
            let _ = this.update(cx, |v, cx| match w {
                WorksAs::Expansion => v.alias_form_to_expansion(window, cx),
                WorksAs::Alias => v.expansion_form_to_alias(window, cx),
            });
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(text::SMALL)).font_weight(FontWeight::MEDIUM).text_color(ui.muted).child("Works as"))
            .child(div().flex().child(pick))
            .child(kit::hint(ui, current.hint()))
            .into_any_element()
    }

    /// The card a Commands page starts with: one line with an example, and
    /// a link to the neighbour to use instead.
    pub(super) fn commands_intro(&self, ui: Ui, page: Page, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let i = intro(page)?;
        Some(
            card(ui)
                .child(div().px(px(16.)).py(px(14.)).text_size(px(text::LABEL)).text_color(ui.text).child(with_code(i.line, ui)))
                .child(divider(ui))
                .child(
                    kit::row(ui, i.instead)
                        .icon(i.neighbour.icon())
                        .on_click(SharedString::from(format!("intro-{}", i.neighbour.title())), self.listener_go(cx, i.neighbour)),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias(command: &str, group: &str, enabled: bool) -> UserAlias {
        UserAlias { command: command.into(), group: group.into(), description: "Status".into(), enabled }
    }

    /// An alias becomes an expansion and back with its name, command,
    /// group, description and switch.
    #[test]
    fn alias_round_trip() {
        for enabled in [true, false] {
            let mut h = HostSettings::default();
            h.aliases.insert("gs".into(), alias("git status --short", "Git", enabled));
            let before = h.aliases.clone();

            let id = alias_to_expansion(&mut h, "gs").unwrap();
            assert!(h.aliases.is_empty());
            let (_, e, on) = table::user_expansions(&h).into_iter().find(|(i, _, _)| *i == id).unwrap();
            let e = e.unwrap();
            assert_eq!(
                (e.say.as_str(), e.to.as_str(), e.group.as_str(), e.description.as_str()),
                ("gs", "git status --short", "Git", "Status")
            );
            assert_eq!(e.position, Position::Command);
            assert_eq!(on, enabled);

            let name = expansion_to_alias(&mut h, &id).unwrap();
            assert_eq!(name, "gs");
            assert!(h.expansions.is_empty());
            assert_eq!(h.aliases, before);
        }
    }

    /// Braces in a command survive the trip (an expansion writes them twice).
    #[test]
    fn braces_are_kept() {
        let mut h = HostSettings::default();
        h.aliases.insert("cols".into(), alias("awk '{print $1}'", "", true));
        let id = alias_to_expansion(&mut h, "cols").unwrap();
        assert_eq!(h.expansions[&id]["to"], "awk '{{print $1}}'");
        expansion_to_alias(&mut h, &id).unwrap();
        assert_eq!(h.aliases["cols"].command, "awk '{print $1}'");
    }

    #[test]
    fn what_cant_be_an_alias() {
        let e = |say: &str, to: &str| Expansion::new(say, to);
        assert!(alias_problem(&e("gs", "git status")).is_none());
        assert!(alias_problem(&e("gc", "git commit -m \"{cursor}\"")).unwrap().contains("cursor"));
        assert!(alias_problem(&e("serve {port}", "python3 -m http.server {port}")).unwrap().contains("blanks"));
        assert!(alias_problem(&e("| top", "| head")).unwrap().contains("alias name"));
        assert!(alias_problem(&e("git a", "git add -A")).unwrap().contains("alias name"));
        let only_mac = Expansion { os: vec!["macos".into()], ..e("o", "open .") };
        assert!(alias_problem(&only_mac).is_some());

        // Refused: nothing changes.
        let mut h = HostSettings::default();
        h.expansions.insert("gc".into(), expansion_value(&e("gc", "git commit -m \"{cursor}\""), true));
        let before = h.clone();
        assert!(expansion_to_alias(&mut h, "gc").is_err());
        assert_eq!(h, before);
    }

    /// Moving onto a name or words that are taken is refused.
    #[test]
    fn taken_names_are_refused() {
        let mut h = HostSettings::default();
        h.aliases.insert("gs".into(), alias("git status", "", true));
        h.expansions.insert("gs".into(), expansion_value(&Expansion::new("gs", "git switch"), true));
        let before = h.clone();
        assert!(alias_to_expansion(&mut h, "gs").unwrap_err().contains("already"));
        assert!(expansion_to_alias(&mut h, "gs").unwrap_err().contains("already"));
        assert_eq!(h, before);
    }

    #[test]
    fn literal_text() {
        assert_eq!(literal("a {{b}} c").as_deref(), Some("a {b} c"));
        assert_eq!(literal("a {b} c"), None);
        assert_eq!(literal("a } c"), None);
        assert_eq!(literal(&escape("x{y}z")).as_deref(), Some("x{y}z"));
    }

    /// Every Commands page says what it's for and links a neighbour.
    #[test]
    fn every_commands_page_has_an_intro() {
        for p in super::super::Group::Commands.pages() {
            let i = intro(p).unwrap_or_else(|| panic!("{p:?}"));
            assert_ne!(i.neighbour, p);
            assert!(i.line.contains('`'), "{p:?}: an example");
        }
    }
}
