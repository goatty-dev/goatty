//! The Prompt page: a live preview, then the choice (Starship, goatty's
//! Simple prompt, or your own starship.toml), the look and content presets,
//! and navigation rows to the fine-tuning sub-pages: the module list (each
//! module with a dialog for its side, symbol and color), the module order,
//! shapes & symbols, layout, colors (with a contrast check against the
//! terminal theme), the directory and the prompt character.
//!
//! Everything edits the host's draft (`prompt`, and the `starship` plugin
//! for the choice), applied with Preview/Apply like the other shell pages.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use goatty_config::HostSettings;
use goatty_config::prompt::{
    self, COLOR_NAMES, Category, Connection, ContentPreset, DirectoryPrompt, Edge, Frame, IconsElsewhere, MAX_TEXT, MODULES, Module,
    Preset, PromptColor, PromptSettings, PromptStyle, SegmentPalette, Separator, Side, Substitution, Symbols, TimeFormat,
};
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, IntoElement, MouseButton, ParentElement, Role, SharedString, Styled,
    Subscription, Window, div, prelude::*, px, rgb,
};

use super::kit::{self, card, chip, divider, field, group, modal, opt, row, search_field, section};
use super::{SettingsWindow, builtin_bool_default};
use crate::settings::AppSettings;
use crate::ui::controls::{ButtonKind, Tone, badge, button, icon_button, segmented, toggle};
use crate::ui::focus::{self, Ring, Scroller};
use crate::ui::icons::Icon;
use crate::ui::previews;
use crate::ui::prompt_preview::{Moment, Preview, resolve};
use crate::ui::style::{Ui, radius, text};
use crate::ui::text_input::{TextInput, TextInputEvent};

/// Sets a color in the draft: `None` = back to the default.
type SetColor = Rc<dyn Fn(&mut HostSettings, Option<String>)>;

/// Which part of the page is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sub {
    #[default]
    Main,
    /// The module list.
    Modules,
    /// The module order.
    Arrange,
    /// Symbols, segment colors and ends, separators, icons elsewhere.
    Shapes,
    /// Lines, frame, spacing, old prompts, durations.
    Layout,
    /// The prompt's colors.
    Colors,
    Directory,
    /// The prompt character.
    Character,
}

impl Sub {
    /// A sub-page's title and summary, for the page header.
    pub fn title(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Self::Main => return None,
            Self::Modules => ("Prompt modules", "What the prompt shows, and where"),
            Self::Arrange => ("Module order", "Their order on the left and on the right"),
            Self::Shapes => ("Shapes & symbols", "How segments, their ends and icons are drawn"),
            Self::Layout => ("Prompt layout", "Lines, frame and spacing"),
            Self::Colors => ("Prompt colors", "The colors of the prompt's parts"),
            Self::Directory => ("Directory", "How the working directory is shown"),
            Self::Character => ("Prompt character", "What your input follows"),
        })
    }

    fn id(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Modules => "modules",
            Self::Arrange => "order",
            Self::Shapes => "shapes",
            Self::Layout => "layout",
            Self::Colors => "colors",
            Self::Directory => "directory",
            Self::Character => "character",
        }
    }
}

/// Which prompt the shell shows: the `starship` plugin and its
/// `prefer_user_config` setting, as one choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Starship, drawn from goatty's settings.
    Starship,
    /// goatty's small built-in prompt (Starship off).
    Simple,
    /// Starship with the user's own `~/.config/starship.toml`.
    Own,
}

impl Choice {
    const ALL: [Self; 3] = [Self::Starship, Self::Simple, Self::Own];

    pub fn of(h: &HostSettings) -> Self {
        if !h.plugin_enabled("starship") {
            Self::Simple
        } else if h.plugin_bool("starship", OWN_CONFIG, builtin_bool_default("starship", OWN_CONFIG)) {
            Self::Own
        } else {
            Self::Starship
        }
    }

    /// Make `h` use this prompt.
    fn apply(self, h: &mut HostSettings) {
        let default = builtin_bool_default("starship", OWN_CONFIG);
        h.edit_plugin("starship", |p| {
            p.enabled = self != Self::Simple;
            if self != Self::Simple {
                if (self == Self::Own) == default {
                    p.settings.remove(OWN_CONFIG);
                } else {
                    p.settings.insert(OWN_CONFIG.into(), (self == Self::Own).into());
                }
            }
        });
    }

    fn id(self) -> &'static str {
        match self {
            Self::Starship => "starship",
            Self::Simple => "simple",
            Self::Own => "own",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Starship => "Starship",
            Self::Simple => "Simple",
            Self::Own => "My own starship.toml",
        }
    }

    fn desc(self) -> &'static str {
        match self {
            Self::Starship => "Recommended",
            Self::Simple => "Built into goatty",
            Self::Own => "Your file, as it is",
        }
    }

    /// What the chosen prompt is, under the cards.
    fn footer(self) -> &'static str {
        match self {
            Self::Starship => "Git status, languages, how long commands took, in the look you choose below",
            Self::Simple => "goatty's small built-in prompt: the folder, then ❯, red after a failure. Looks and modules come with Starship",
            Self::Own => {
                "Starship reads ~/.config/starship.toml and goatty changes nothing in it. Without that file, it uses goatty's Starship settings"
            }
        }
    }
}

/// The `starship` plugin's setting for using the user's own starship.toml.
const OWN_CONFIG: &str = "prefer_user_config";

/// "Icons · round ends".
fn shapes_summary(p: &PromptSettings) -> String {
    let symbols = match p.symbols {
        Symbols::Nerd => "Nerd Font icons",
        Symbols::Emoji => "Emoji",
        Symbols::Text => "Text symbols",
        Symbols::None => "No symbols",
    };
    if !p.style.has_segments() {
        return symbols.to_owned();
    }
    let ends = if p.heads == p.tails {
        format!("{} ends", p.heads.label().to_lowercase())
    } else {
        format!("{} and {} ends", p.tails.label().to_lowercase(), p.heads.label().to_lowercase())
    };
    format!("{symbols} · {ends}")
}

/// "Two lines · no frame · old prompts shrink", as far as `choice` has them.
fn layout_summary(p: &PromptSettings, choice: Choice) -> String {
    let mut parts = Vec::new();
    if choice != Choice::Own {
        parts.push(if p.two_line { "Two lines" } else { "One line" });
    }
    if choice == Choice::Starship && p.two_line {
        parts.push(match p.frame {
            Frame::None => "no frame",
            Frame::Left => "frame on the left",
            Frame::Full => "frame around",
        });
    }
    if p.transient {
        parts.push("old prompts shrink");
    } else if choice == Choice::Own {
        parts.push("old prompts stay whole");
    }
    let mut s = parts.join(" · ");
    if let Some(first) = s.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    s
}

/// "Last 3 folders, from the repository".
fn directory_summary(p: &PromptSettings) -> String {
    let d = &p.directory;
    let length = match d.truncation_length {
        0 => "Whole path".to_owned(),
        1 => "Last folder".to_owned(),
        n => format!("Last {n} folders"),
    };
    if d.truncate_to_repo { format!("{length}, from the repository") } else { length }
}

/// Which modules the list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    All,
    On,
    Changed,
}

struct Inputs {
    home: Entity<TextInput>,
    cut: Entity<TextInput>,
    success: Entity<TextInput>,
    error: Entity<TextInput>,
    vicmd: Entity<TextInput>,
    /// The module dialog's symbol.
    symbol: Entity<TextInput>,
    from: Entity<TextInput>,
    to: Entity<TextInput>,
    /// A color menu's custom color.
    hex: Entity<TextInput>,
}

/// The page's own state.
pub struct PromptPage {
    /// The open sub-page, if any.
    pub sub: Sub,
    /// The module whose dialog is open.
    pub dialog: Option<&'static str>,
    /// Content preset awaiting confirmation before overwriting a custom module
    /// selection/order.
    pub confirm_content: Option<ContentPreset>,
    pub(super) modal_focus: FocusHandle,
    opener: Option<FocusHandle>,
    /// Where focus goes on the next frame, after the dialog closed.
    pub(super) restore: Option<FocusHandle>,
    /// Categories folded or unfolded by the user (they start open).
    folded: HashSet<&'static str>,
    filter: Entity<TextInput>,
    scope: Scope,
    inputs: Inputs,
    /// What the open color menu changes (set while it's drawn), for its
    /// custom color field.
    color_target: RefCell<Option<SetColor>>,
    _subs: Vec<Subscription>,
}

/// Keep typed symbols within what the settings take.
fn short(t: &str) -> String {
    t.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect()
}

impl PromptPage {
    pub fn new(cx: &mut Context<'_, SettingsWindow>) -> Self {
        let input = |cx: &mut Context<'_, SettingsWindow>, placeholder: &str, label: &str| {
            let (placeholder, label) = (placeholder.to_owned(), label.to_owned());
            cx.new(|cx| TextInput::new(placeholder, "", cx).label(label))
        };
        let inputs = Inputs {
            home: input(cx, "~", "Home folder as"),
            cut: input(cx, "…/", "Cut folders as"),
            success: input(cx, "❯", "Prompt character after success"),
            error: input(cx, "❯", "Prompt character after failure"),
            vicmd: input(cx, "❮", "Prompt character in vi command mode"),
            symbol: input(cx, "No symbol", "Symbol"),
            from: input(cx, "~/coding/goatty", "Path to replace"),
            to: input(cx, "goatty", "Replacement"),
            hex: input(cx, "#ff8800 or 0–255", "Custom color"),
        };
        let filter = cx.new(|cx| TextInput::new("Search modules", "", cx).bare());
        // Typing changes the draft right away, so the preview follows.
        let on_change = |cx: &mut Context<'_, SettingsWindow>, e: &Entity<TextInput>, f: fn(&mut PromptSettings, String)| {
            cx.subscribe(e, move |v, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Changed(t) = ev {
                    let t = short(t);
                    v.edit_host(cx, |h| f(&mut h.prompt, t));
                }
            })
        };
        let mut subs = vec![
            cx.subscribe(&filter, |_, _, _: &TextInputEvent, cx| cx.notify()),
            on_change(cx, &inputs.home, |p, t| p.directory.home_symbol = t),
            on_change(cx, &inputs.cut, |p, t| p.directory.truncation_symbol = t),
            on_change(cx, &inputs.success, |p, t| p.character.success = t),
            on_change(cx, &inputs.error, |p, t| p.character.error = t),
            on_change(cx, &inputs.vicmd, |p, t| p.character.vicmd = t),
            cx.subscribe(&inputs.symbol, |v, _, ev: &TextInputEvent, cx| match ev {
                TextInputEvent::Changed(t) => {
                    let Some(m) = v.prompt.dialog.and_then(prompt::module) else { return };
                    let t = short(t);
                    v.edit_host(cx, |h| {
                        let default = m.symbol(h.prompt.symbols);
                        h.prompt.edit_module(m.id, |c| c.symbol = (t != default).then_some(t));
                    });
                }
                TextInputEvent::Submitted(_) => v.close_module_dialog(cx),
            }),
            cx.subscribe(&inputs.hex, |v, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(t) = ev {
                    v.custom_color(t, cx);
                }
            }),
        ];
        for e in [&inputs.from, &inputs.to] {
            subs.push(cx.subscribe(e, |v, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    v.add_substitution(cx);
                }
            }));
        }
        Self {
            sub: Sub::Main,
            dialog: None,
            confirm_content: None,
            modal_focus: cx.focus_handle(),
            opener: None,
            restore: None,
            folded: HashSet::new(),
            filter,
            scope: Scope::All,
            inputs,
            color_target: RefCell::new(None),
            _subs: subs,
        }
    }
}

/// "bright-blue" → "Bright blue", "236" → "Color 236", "" → "Terminal
/// background" (text on Rainbow segments).
fn color_label(c: &str) -> String {
    if c.is_empty() {
        return "Terminal background".into();
    }
    match PromptColor::parse(c) {
        Some(PromptColor::Ansi(i)) => {
            let name = COLOR_NAMES[usize::from(i % 8)];
            let name = if name == "purple" { "magenta" } else { name };
            if i >= 8 {
                format!("Bright {name}")
            } else {
                let mut s = name.to_owned();
                s[..1].make_ascii_uppercase();
                s
            }
        }
        Some(PromptColor::Indexed(i)) => format!("Color {i}"),
        Some(PromptColor::Rgb(..)) => c.to_ascii_lowercase(),
        None => c.to_owned(),
    }
}

/// Grays from the 256-color ramp, for backgrounds.
const GRAYS: [u8; 10] = [233, 234, 235, 236, 237, 238, 240, 242, 244, 248];

impl SettingsWindow {
    // ---- State ------------------------------------------------------------

    /// Put the host's values into the page's text fields (after loading or
    /// discarding).
    pub(super) fn sync_prompt_inputs(&mut self, cx: &mut Context<'_, Self>) {
        // The Shell page's "Programs to start again" field shows the same scope.
        if let Some(programs) = self.host_value().map(|h| h.restore.programs.join(", ")) {
            self.restore_programs.update(cx, |input, cx| input.set_text(programs, cx));
        }
        if let Some(editor) = self.host_value().map(|h| h.shell.editor.clone().unwrap_or_default()) {
            self.editor_command.update(cx, |input, cx| input.set_text(editor, cx));
        }
        let Some(p) = self.host_value().map(|h| h.prompt.clone()) else { return };
        let i = &self.prompt.inputs;
        for (input, text) in [
            (&i.home, p.directory.home_symbol.clone()),
            (&i.cut, p.directory.truncation_symbol.clone()),
            (&i.success, p.character.success.clone()),
            (&i.error, p.character.error.clone()),
            (&i.vicmd, p.character.vicmd.clone()),
        ] {
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
        let plain = PromptSettings { character: Default::default(), ..p.clone() };
        let defaults = plain.character_symbols().map(str::to_owned);
        for (input, d) in [(&i.success, &defaults[0]), (&i.error, &defaults[1]), (&i.vicmd, &defaults[2])] {
            input.update(cx, |input, cx| input.set_placeholder(d.clone(), cx));
        }
    }

    pub(super) fn prompt_modal_open(&self) -> bool {
        self.prompt.dialog.is_some() || self.prompt.confirm_content.is_some()
    }

    fn open_module_dialog(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(p) = self.host_value().map(|h| h.prompt.clone()) else { return };
        let Some(m) = prompt::module(id) else { return };
        self.prompt.inputs.symbol.update(cx, |input, cx| input.set_text(p.module_symbol(m).to_owned(), cx));
        self.prompt.opener = window.focused(cx);
        window.focus(&self.prompt.modal_focus, cx);
        self.prompt.dialog = Some(id);
        cx.notify();
    }

    pub(super) fn close_module_dialog(&mut self, cx: &mut Context<'_, Self>) {
        self.prompt.dialog = None;
        self.prompt.confirm_content = None;
        self.menu = None;
        self.menu_opener = None;
        self.menu_autofocus.set(false);
        self.prompt.restore = Some(self.prompt.opener.take().unwrap_or_else(|| self.focus.clone()));
        cx.notify();
    }

    fn open_prompt_sub(&mut self, sub: Sub, cx: &mut Context<'_, Self>) {
        self.prompt.sub = sub;
        self.scroll.reset();
        cx.notify();
    }

    fn set_prompt_choice(&mut self, choice: Choice, cx: &mut Context<'_, Self>) {
        self.edit_host(cx, |h| choice.apply(h));
    }

    /// Leave a sub-page.
    pub(super) fn close_prompt_modules(&mut self, cx: &mut Context<'_, Self>) {
        self.prompt.sub = Sub::Main;
        self.prompt.dialog = None;
        self.prompt.confirm_content = None;
        self.scroll.reset();
        cx.notify();
    }

    fn add_substitution(&mut self, cx: &mut Context<'_, Self>) {
        let from = short(self.prompt.inputs.from.read(cx).text().trim());
        let to = short(self.prompt.inputs.to.read(cx).text());
        if from.is_empty() {
            return;
        }
        self.edit_host(cx, |h| {
            let subs = &mut h.prompt.directory.substitutions;
            subs.retain(|s| s.from != from);
            subs.push(Substitution { from, to });
        });
        for i in [&self.prompt.inputs.from, &self.prompt.inputs.to] {
            i.update(cx, |i, cx| i.set_text("", cx));
        }
    }

    /// Fill the prompt's visual look from `preset`, fitted to the theme on
    /// screen, while keeping what modules are shown and where they sit.
    fn apply_preset(&mut self, preset: Preset, cx: &mut Context<'_, Self>) {
        let theme = cx.global::<AppSettings>().colors;
        self.edit_host(cx, |h| h.prompt = preset.apply(&h.prompt, Some(&theme)));
        self.sync_prompt_inputs(cx);
    }

    /// Apply a content & placement preset while keeping the current look.
    /// If the user has customized their module selection, placement or order
    /// (doesn't match any untouched ContentPreset), ask before overwriting it.
    fn pick_content_preset(&mut self, content: ContentPreset, window: &mut Window, cx: &mut Context<'_, Self>) {
        let custom = self.host_value().is_some_and(|h| ContentPreset::of(&h.prompt).is_none());
        if custom {
            self.prompt.opener = window.focused(cx);
            window.focus(&self.prompt.modal_focus, cx);
            self.prompt.confirm_content = Some(content);
            cx.notify();
            return;
        }
        self.edit_host(cx, |h| h.prompt = content.apply(&h.prompt));
    }

    /// Confirm applying the queued content preset and close the dialog.
    fn confirm_content_preset(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(content) = self.prompt.confirm_content.take() {
            self.edit_host(cx, |h| h.prompt = content.apply(&h.prompt));
        }
        self.close_module_dialog(cx);
    }

    /// Move module `id` up or down past the next row on its side that the
    /// order list shows (`visible`, while it's filtered).
    fn move_prompt_module(&mut self, id: &'static str, up: bool, visible: &[&'static str], cx: &mut Context<'_, Self>) {
        self.edit_host(cx, |h| {
            let p = &mut h.prompt;
            let Some(m) = prompt::module(id) else { return };
            while p.move_module(id, up) {
                let rows = p.arrange_rows(p.module_side(m));
                let Some(i) = rows.iter().position(|r| r.id == id) else { return };
                let passed = if up { rows.get(i + 1) } else { i.checked_sub(1).and_then(|j| rows.get(j)) };
                if passed.is_none_or(|r| visible.contains(&r.id)) {
                    return;
                }
            }
        });
    }

    /// The custom color field of an open color menu.
    fn custom_color(&mut self, typed: &str, cx: &mut Context<'_, Self>) {
        let Some(c) = PromptColor::parse(typed) else { return };
        let Some(set) = self.prompt.color_target.borrow().clone() else { return };
        self.edit_host(cx, |h| set(h, Some(c.name())));
        self.menu = None;
        self.menu_autofocus.set(false);
        self.prompt.restore = Some(self.menu_opener.take().unwrap_or_else(|| self.focus.clone()));
        cx.notify();
    }

    /// Callback editing the prompt settings with a chosen value.
    fn set_prompt<T: 'static>(
        &self,
        cx: &Context<'_, Self>,
        f: impl Fn(&mut PromptSettings, T) + 'static,
    ) -> impl Fn(T, &mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |v, _, cx| {
            let _ = this.update(cx, |w, cx| w.edit_host(cx, |h| f(&mut h.prompt, v)));
        }
    }

    // ---- Pieces ---------------------------------------------------------------

    /// A swatch of `color` (the theme's version of it).
    fn swatch(&self, color: &str, size: f32, ui: Ui, cx: &Context<'_, Self>) -> gpui::Div {
        let t = &cx.global::<AppSettings>().colors;
        div()
            .flex_shrink_0()
            .size(px(size))
            .rounded(px(radius::of(size / 4.)))
            .border_1()
            .border_color(ui.border)
            .when_some(resolve(color, t), |d, c| d.bg(c))
    }

    /// A dropdown of colors: the theme's 16, grays, a custom one, or the
    /// default. `set` gets the choice (`None`: the default).
    fn color_select(
        &self,
        id: &str,
        name: &str,
        current: Option<&str>,
        default: &str,
        cx: &Context<'_, Self>,
        set: impl Fn(&mut HostSettings, Option<String>) + 'static,
    ) -> AnyElement {
        let ui = Ui::get(cx);
        let id: SharedString = id.to_owned().into();
        let open = self.menu.as_ref() == Some(&id);
        let set: SetColor = Rc::new(set);
        let shown = current.unwrap_or(default);
        let value = match current {
            Some(c) => color_label(c),
            None => format!("Default · {}", color_label(default)),
        };
        let mut list = kit::menu(ui, SharedString::from(format!("{id}-menu"))).p(px(10.)).gap(px(10.));
        if open {
            *self.prompt.color_target.borrow_mut() = Some(set.clone());
            let pick = |key: String, value: Option<String>, label: String, swatch: Option<String>, selected: bool| {
                let (set, this) = (set.clone(), cx.entity().downgrade());
                let el_id: gpui::ElementId = SharedString::from(format!("{id}-{key}")).into();
                let el = div()
                    .id(el_id.clone())
                    .role(Role::Button)
                    .aria_label(SharedString::from(label))
                    .aria_selected(selected)
                    .size(px(26.))
                    .rounded(px(radius::of(7.)))
                    .border_2()
                    .border_color(if selected { ui.accent } else { ui.divider })
                    .cursor_pointer()
                    .when_some(swatch.and_then(|s| resolve(&s, &cx.global::<AppSettings>().colors)), |d, c| d.bg(c))
                    .on_click(move |_, window, cx| {
                        let value = value.clone();
                        let set = set.clone();
                        let _ = this.update(cx, |v, cx| {
                            v.edit_host(cx, |h| set(h, value));
                            v.close_menu(window, cx);
                        });
                    });
                focus::tab(el, &el_id, ui, Ring::Outer, Scroller::Menu)
            };
            let selected_name = current.and_then(PromptColor::parse);
            let grid = |items: Vec<gpui::Stateful<gpui::Div>>| div().flex().flex_wrap().gap(px(6.)).children(items);
            let theme: Vec<_> = (0u8..16)
                .map(|i| {
                    let c = PromptColor::Ansi(i);
                    pick(format!("a{i}"), Some(c.name()), color_label(&c.name()), Some(c.name()), selected_name == Some(c))
                })
                .collect();
            let grays: Vec<_> = GRAYS
                .iter()
                .map(|&i| {
                    let c = PromptColor::Indexed(i);
                    pick(format!("g{i}"), Some(c.name()), color_label(&c.name()), Some(c.name()), selected_name == Some(c))
                })
                .collect();
            let (default_set, this) = (set.clone(), cx.entity().downgrade());
            let default_id = SharedString::from(format!("{id}-default"));
            list =
                list.w(px(276.))
                    .child(
                        kit::menu_item(ui, default_id, format!("Default · {}", color_label(default)).into(), None, current.is_none())
                            .on_click(move |_, window, cx| {
                                let set = default_set.clone();
                                let _ = this.update(cx, |v, cx| {
                                    v.edit_host(cx, |h| set(h, None));
                                    v.close_menu(window, cx);
                                });
                            }),
                    )
                    .child(field(ui, "Theme colors", grid(theme)))
                    .child(field(ui, "Grays", grid(grays)))
                    .child(field(ui, "Custom (Enter to use)", self.prompt.inputs.hex.clone()));
        }
        let label = div().flex().items_center().gap(px(8.)).child(self.swatch(shown, 16., ui, cx)).child(SharedString::from(value.clone()));
        let trigger = kit::select_trigger(ui, id.clone(), name.to_owned(), value, label, open);
        self.dropdown(id, trigger, list, cx)
    }

    fn mono_font(cx: &App) -> gpui::Font {
        let family = cx.global::<AppSettings>().client.font.family.clone().unwrap_or_else(|| "monospace".into());
        crate::fonts::terminal(&family)
    }

    /// A short symbol field on the right of a row.
    fn symbol_field(input: &Entity<TextInput>, cx: &App) -> impl IntoElement {
        div().w(px(150.)).font(Self::mono_font(cx)).child(input.clone())
    }

    // ---- The page ---------------------------------------------------------------

    /// What the prompt looks like with the settings on screen.
    pub(super) fn prompt_preview(&self, ui: Ui, h: &HostSettings, cx: &Context<'_, Self>) -> impl IntoElement {
        let t = &cx.global::<AppSettings>().colors;
        let fg: gpui::Hsla = rgb(t.foreground.0).into();
        let mut live_prompt = h.prompt.clone();
        live_prompt.sync_to_theme(t);
        let p = &live_prompt;
        let starship = h.plugin_enabled("starship");
        let own = starship && h.plugin_bool("starship", "prefer_user_config", builtin_bool_default("starship", "prefer_user_config"));
        let problems = if starship && !own && p.style.has_segments() { p.contrast_problems(t) } else { Vec::new() };
        let preview = Preview { p, theme: t, starship, line_height: 21. };
        let dim = fg.opacity(0.6);
        let typed = div().child("cargo build");
        let cursor = div().w(px(7.5)).h(px(16.)).bg(rgb(t.cursor.0));
        let mut lines: Vec<AnyElement> = Vec::new();
        if p.transient && starship {
            lines.push(preview.transient(false, typed).into_any_element());
        } else {
            lines.extend(preview.prompt(Moment::Fresh, typed).into_iter().map(IntoElement::into_any_element));
        }
        let out = |s: &'static str| div().h(px(21.)).flex().items_center().text_color(dim).child(s).into_any_element();
        lines.push(out("   Compiling goatty v0.4.2"));
        lines.push(out("error: could not compile `goatty`"));
        if starship && p.newline_before {
            lines.push(div().h(px(21.)).into_any_element());
        }
        lines.extend(preview.prompt(Moment::Failed, cursor).into_iter().map(IntoElement::into_any_element));
        let theme_copy = *t;
        // The choice itself (Starship, Simple, your own file) is in the cards below.
        let strip = if !starship {
            None
        } else if own {
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(14.))
                    .py(px(9.))
                    .bg(ui.card)
                    .border_t_1()
                    .border_color(ui.divider)
                    .text_size(px(text::SMALL))
                    .text_color(ui.muted)
                    .child(Icon::Info.svg().size(px(14.)).text_color(ui.muted))
                    .child("If you have a ~/.config/starship.toml, it decides how the prompt looks instead"),
            )
        } else if !problems.is_empty() {
            Some(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .px(px(14.))
                    .py(px(8.))
                    .bg(ui.card)
                    .border_t_1()
                    .border_color(ui.divider)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(text::SMALL))
                            .text_color(ui.muted)
                            .child(Icon::TriangleAlert.svg().size(px(14.)).text_color(ui.warning))
                            .child("Some segment text is hard to read in the current theme"),
                    )
                    .child(button(
                        "prompt-preview-fit-theme",
                        "Match theme",
                        ButtonKind::Normal,
                        ui,
                        self.act(cx, move |v, cx| v.edit_host(cx, |h| h.prompt.fit_to_theme(&theme_copy))),
                    )),
            )
        } else {
            None
        };
        let inner = px(radius::of(radius::CARD - 1.));
        let has_strip = strip.is_some();
        div()
            .flex()
            .flex_col()
            .rounded(px(radius::of(radius::CARD)))
            .overflow_hidden()
            .border_1()
            .border_color(ui.divider)
            .child(
                div()
                    .bg(rgb(t.background.0))
                    .rounded_t(inner)
                    .when(!has_strip, |d| d.rounded_b(inner))
                    .px(px(16.))
                    .py(px(13.))
                    .font(Self::mono_font(cx))
                    .text_size(px(13.))
                    .text_color(fg)
                    .children(lines),
            )
            .children(strip.map(|s| s.rounded_b(inner)))
    }

    /// One line of the prompt other terminals get ([`PromptSettings::plain`]).
    fn plain_prompt_preview(&self, ui: Ui, p: &PromptSettings, cx: &Context<'_, Self>) -> impl IntoElement {
        let t = &cx.global::<AppSettings>().colors;
        let mut sample = PromptSettings { two_line: false, frame: Frame::None, ..p.plain() };
        sample.directory.repo_root = false;
        let preview = Preview { p: &sample, theme: t, starship: true, line_height: 20. };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child("In terminals without a Nerd Font"))
            .child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(radius::of(radius::CONTROL)))
                    .overflow_hidden()
                    .border_1()
                    .border_color(ui.divider)
                    .bg(rgb(t.background.0))
                    .font(Self::mono_font(cx))
                    .text_size(px(12.))
                    .children(preview.prompt(Moment::Fresh, div())),
            )
    }

    /// The look preset cards, each showing a small prompt in that look.
    fn preset_cards(&self, ui: Ui, p: &PromptSettings, cx: &Context<'_, Self>) -> gpui::Div {
        let app = cx.global::<AppSettings>();
        let (t, mono) = (app.colors, app.client.font.family.clone().unwrap_or_else(|| "monospace".into()));
        let current = Preset::of(p);
        let cards = Preset::ALL.into_iter().map(|preset| {
            let body = previews::preset_card_preview(preset, p, &t, &mono);
            kit::choice_card_desc(
                ui,
                SharedString::from(format!("prompt-preset-{}", preset.label())),
                preset.label(),
                preset.description(),
                current == Some(preset),
                body,
            )
            .min_w(px(150.))
            .on_click(cx.listener(move |v: &mut Self, _: &gpui::ClickEvent, _, cx| v.apply_preset(preset, cx)))
        });
        div().grid().grid_cols(2).gap(px(10.)).p(px(14.)).children(cards)
    }

    /// The content preset cards, rendered in the user's current visual look so
    /// they see immediately what sits on the left vs right.
    fn content_preset_cards(&self, ui: Ui, p: &PromptSettings, cx: &Context<'_, Self>) -> gpui::Div {
        let app = cx.global::<AppSettings>();
        let (t, mono) = (app.colors, app.client.font.family.clone().unwrap_or_else(|| "monospace".into()));
        let current = ContentPreset::of(p);
        let cards = ContentPreset::ALL.into_iter().map(|content| {
            let body = previews::content_preset_card_preview(content, p, &t, &mono);
            kit::choice_card_desc(
                ui,
                SharedString::from(format!("prompt-content-{}", content.label())),
                content.label(),
                content.description(),
                current == Some(content),
                body,
            )
            .min_w(px(150.))
            .on_click(cx.listener(move |v: &mut Self, _: &gpui::ClickEvent, window, cx| v.pick_content_preset(content, window, cx)))
        });
        div().grid().grid_cols(2).gap(px(10.)).p(px(14.)).children(cards)
    }

    /// The three prompt choices as cards, each with a small prompt.
    fn choice_cards(&self, ui: Ui, h: &HostSettings, choice: Choice, cx: &Context<'_, Self>) -> gpui::Div {
        let t = cx.global::<AppSettings>().colors;
        let fg: gpui::Hsla = rgb(t.foreground.0).into();
        let mut sample = PromptSettings {
            show: prompt::ModuleSet::Essential,
            two_line: false,
            frame: Frame::None,
            newline_before: false,
            duration_threshold_ms: 0,
            ..h.prompt.clone()
        };
        sample.sync_to_theme(&t);
        sample.directory.truncation_length = 1;
        sample.directory.truncation_symbol = String::new();
        let thumb = || {
            div()
                .h(px(52.))
                .px(px(12.))
                .flex()
                .flex_col()
                .justify_center()
                .overflow_hidden()
                .bg(rgb(t.background.0))
                .font(Self::mono_font(cx))
                .text_size(px(11.5))
                .text_color(fg)
        };
        let cards = Choice::ALL.into_iter().map(|c| {
            let body = match c {
                Choice::Starship | Choice::Simple => {
                    let preview = Preview { p: &sample, theme: &t, starship: c == Choice::Starship, line_height: 19. };
                    thumb().children(preview.prompt(Moment::Fresh, div()))
                }
                Choice::Own => thumb().child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(Icon::FileText.svg().flex_shrink_0().size(px(14.)).text_color(fg.opacity(0.7)))
                        .child(div().truncate().child("starship.toml")),
                ),
            };
            let card =
                kit::choice_card_desc(ui, SharedString::from(format!("prompt-choice-{}", c.id())), c.label(), c.desc(), c == choice, body)
                    .min_w(px(150.))
                    .on_click(cx.listener(move |v: &mut Self, _: &gpui::ClickEvent, _, cx| v.set_prompt_choice(c, cx)));
            kit::focus_target(ui, c.label(), div().flex().flex_col().child(card))
        });
        div().grid().grid_cols(3).gap(px(10.)).p(px(14.)).children(cards)
    }

    /// A navigation row to a sub-page, with a summary of what's set there.
    fn sub_row(&self, ui: Ui, label: &'static str, icon: Icon, summary: String, sub: Sub, cx: &Context<'_, Self>) -> kit::Row {
        row(ui, label)
            .icon(icon)
            .desc(summary)
            .on_click(SharedString::from(format!("prompt-sub-{}", sub.id())), cx.listener(move |v, _, _, cx| v.open_prompt_sub(sub, cx)))
    }

    pub(super) fn prompt(&self, ui: Ui, show_preview: bool, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let sub = self.prompt.sub;
        if sub != Sub::Main {
            return self.host_page(ui, |h| {
                let choice = Choice::of(h);
                let p = h.prompt.clone();
                if sub == Sub::Arrange && choice == Choice::Starship {
                    return vec![self.prompt_arrange(ui, h, show_preview, window, cx)];
                }
                let mut els = Vec::new();
                if show_preview {
                    els.push(self.prompt_preview(ui, h, cx).into_any_element());
                }
                els.push(match sub {
                    Sub::Layout => self.layout_section(ui, &p, choice, cx).into_any_element(),
                    _ if choice != Choice::Starship => self.starship_only(ui, choice, cx).into_any_element(),
                    Sub::Modules => self.prompt_modules(ui, h, window, cx),
                    Sub::Shapes => self.shapes_section(ui, &p, cx).into_any_element(),
                    Sub::Colors => self.colors_section(ui, &p, cx).into_any_element(),
                    Sub::Directory => self.directory_section(ui, &p, cx).into_any_element(),
                    Sub::Character => self.character_section(ui, &p, cx).into_any_element(),
                    Sub::Main | Sub::Arrange => unreachable!("handled above"),
                });
                els
            });
        }
        self.host_page(ui, |h| {
            let p = h.prompt.clone();
            let choice = Choice::of(h);
            let starship = choice == Choice::Starship;
            let theme = cx.global::<AppSettings>().colors;

            let mut out = Vec::new();
            if show_preview {
                out.push(self.prompt_preview(ui, h, cx).into_any_element());
            }
            out.push(section(ui, "Prompt").child(self.choice_cards(ui, h, choice, cx)).footer(choice.footer()).into_any_element());

            if starship {
                let segments = p.style.has_segments();
                let fitted = {
                    let mut f = p.clone();
                    f.fit_to_theme(&theme);
                    f == p
                };
                let mut look = section(ui, "Look")
                    .desc("A finished style. Keeps your modules and where they sit")
                    .child(kit::focus_target(ui, "Look", self.preset_cards(ui, &p, cx)))
                    .child(
                        row(ui, "Match the terminal theme")
                            .desc("Fit the prompt's colors to the theme, and again whenever it changes (dark/light mode, matugen)")
                            .control(toggle(
                                "prompt-follow-theme",
                                p.colors.follow_theme,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.edit_host(cx, |h| {
                                        if h.prompt.colors.follow_theme {
                                            h.prompt.colors.follow_theme = false;
                                        } else {
                                            h.prompt.fit_to_theme(&theme);
                                        }
                                    });
                                }),
                            )),
                    );
                let preview_has_fit = segments && !p.contrast_problems(&theme).is_empty();
                if segments && !fitted && !preview_has_fit {
                    look = look.action(button(
                        "prompt-look-fit-theme",
                        "Match theme",
                        ButtonKind::Ghost,
                        ui,
                        self.act(cx, move |v, cx| v.edit_host(cx, |h| h.prompt.fit_to_theme(&theme))),
                    ));
                }
                let content = section(ui, "Content")
                    .desc("What the prompt shows and which side it sits on. Keeps your look")
                    .child(kit::focus_target(ui, "Content", self.content_preset_cards(ui, &p, cx)));
                out.push(look.into_any_element());
                out.push(content.into_any_element());
            }

            let mut fine = section(ui, "Fine-tune");
            if starship {
                let on = MODULES.iter().filter(|m| p.module_on(m)).count();
                let arranged = if p.order.is_empty() { "Starship's order" } else { "Your own order" };
                fine = fine
                    .child(self.sub_row(ui, "Modules", Icon::Puzzle, format!("{on} of {} on", MODULES.len()), Sub::Modules, cx))
                    .child(self.sub_row(ui, "Order", Icon::ArrowUpDown, arranged.into(), Sub::Arrange, cx))
                    .child(self.sub_row(ui, "Shapes & symbols", Icon::Braces, shapes_summary(&p), Sub::Shapes, cx));
            }
            fine = fine.child(self.sub_row(ui, "Layout", Icon::Rows2, layout_summary(&p, choice), Sub::Layout, cx));
            if starship {
                let colors = if p.colors.follow_theme { "Follow the theme" } else { "Your own colors" };
                let [ok, err, _] = p.character_symbols();
                fine = fine
                    .child(self.sub_row(ui, "Colors", Icon::Palette, colors.into(), Sub::Colors, cx))
                    .child(self.sub_row(ui, "Directory", Icon::FolderOpen, directory_summary(&p), Sub::Directory, cx))
                    .child(self.sub_row(
                        ui,
                        "Prompt character",
                        Icon::TextCursorInput,
                        format!("{} · {} after a failure", ok.trim(), err.trim()),
                        Sub::Character,
                        cx,
                    ));
            }
            out.push(fine.into_any_element());
            out
        })
    }

    /// A sub-page that only the Starship prompt has, while another prompt is chosen.
    fn starship_only(&self, ui: Ui, choice: Choice, cx: &Context<'_, Self>) -> impl IntoElement {
        let desc = match choice {
            Choice::Own => "Your own starship.toml decides how the prompt looks",
            _ => "The Simple prompt has no options here",
        };
        group(ui).child(row(ui, "These settings are for goatty's Starship prompt").desc(desc).control(button(
            "prompt-use-starship",
            "Use Starship",
            ButtonKind::Normal,
            ui,
            self.act(cx, |v, cx| v.set_prompt_choice(Choice::Starship, cx)),
        )))
    }

    /// Shapes & symbols: segment colors, symbols, the ends of segments,
    /// separators and icons in other terminals.
    fn shapes_section(&self, ui: Ui, p: &PromptSettings, cx: &Context<'_, Self>) -> impl IntoElement {
        let segments = p.style.has_segments();
        let theme = cx.global::<AppSettings>().colors;
        let symbols = Symbols::ALL
            .into_iter()
            .map(|s| {
                opt(s, s.label()).desc(match s {
                    Symbols::Nerd => "Nerd Font icons, drawn with goatty's bundled font",
                    Symbols::Emoji => "Starship's own symbols, mostly emoji",
                    Symbols::Text => "Short words like “git” and “rs”: any font",
                    Symbols::None => "Just the values",
                })
            })
            .collect();
        let edges = || {
            Edge::ALL
                .into_iter()
                .map(|e| {
                    opt(e, e.label()).desc(match e {
                        Edge::Flat => "Straight cut edges",
                        Edge::Sharp => "Pointed powerline arrows",
                        Edge::Round => "Rounded pill caps",
                        Edge::Slanted => "Diagonal architectural cuts",
                    })
                })
                .collect::<Vec<_>>()
        };
        // goatty draws Nerd Font glyphs with its own font; other terminals
        // (goatty's shell in every terminal) need one.
        let nerd = p.needs_nerd_font();
        let icons = row(ui, "Icons in other terminals")
            .desc(match (nerd, p.icons_elsewhere) {
                (false, _) => "This prompt draws in any font",
                (true, IconsElsewhere::Auto) => {
                    "Where they draw: Ghostty, WezTerm, kitty, and any terminal on this computer once a Nerd Font is installed"
                }
                (true, IconsElsewhere::Always) => "Your terminals all use a Nerd Font",
                (true, IconsElsewhere::Never) => "Text and flat edges outside goatty, so no Nerd Font is needed",
            })
            .disabled(!nerd)
            .control(
                self.select(
                    "prompt-icons-elsewhere",
                    "Icons in other terminals",
                    IconsElsewhere::ALL
                        .into_iter()
                        .map(|m| {
                            opt(m, m.label()).desc(match m {
                                IconsElsewhere::Auto => "In terminals that draw them",
                                IconsElsewhere::Always => "Every terminal has a Nerd Font",
                                IconsElsewhere::Never => "Text instead, in any font",
                            })
                        })
                        .collect(),
                    &p.icons_elsewhere,
                    cx,
                    self.set_prompt(cx, |p, m| p.icons_elsewhere = m),
                ),
            );
        let icons =
            if nerd && p.icons_elsewhere != IconsElsewhere::Always { icons.below(self.plain_prompt_preview(ui, p, cx)) } else { icons };
        group(ui)
            .child(row(ui, "Symbols").desc("Icons, emoji, words or nothing before each value").control(self.select(
                "prompt-symbols",
                "Symbols",
                symbols,
                &p.symbols,
                cx,
                self.set_prompt(cx, |p, s| p.symbols = s),
            )))
            .child(
                row(ui, "Segment colors")
                    .desc(if segments {
                        "Accent with tonal surfaces, or the theme's full color palette"
                    } else {
                        "Only for Classic and Segments"
                    })
                    .disabled(!segments)
                    .control(
                        self.select(
                            "prompt-palette",
                            "Segment colors",
                            SegmentPalette::ALL
                                .into_iter()
                                .map(|s| {
                                    opt(s, s.label()).desc(match s {
                                        SegmentPalette::Accent => "Theme accent on directory with stepped tonal surfaces",
                                        SegmentPalette::Normal => "Red, green, blue and the rest, as the theme has them",
                                        SegmentPalette::Bright => "Their bright versions: softer, pastel segments",
                                    })
                                })
                                .collect(),
                            &p.colors.palette,
                            cx,
                            self.set_prompt(cx, move |p, s| {
                                p.colors.palette = s;
                                p.fit_to_theme(&theme);
                            }),
                        ),
                    ),
            )
            .child(
                row(ui, "Segment start")
                    .desc(if segments { "The outer end, away from your input" } else { "Only for Classic and Segments" })
                    .disabled(!segments)
                    .control(self.select("prompt-tails", "Segment start", edges(), &p.tails, cx, self.set_prompt(cx, |p, e| p.tails = e))),
            )
            .child(
                row(ui, "Segment end")
                    .desc(if segments { "The end that points toward your input" } else { "Only for Classic and Segments" })
                    .disabled(!segments)
                    .control(self.select("prompt-heads", "Segment end", edges(), &p.heads, cx, self.set_prompt(cx, |p, e| p.heads = e))),
            )
            .child(
                row(ui, "Separators")
                    .desc(if p.style == PromptStyle::Classic { "Between segments of the Classic bar" } else { "Only for Classic" })
                    .disabled(p.style != PromptStyle::Classic)
                    .control(self.select(
                        "prompt-separator",
                        "Separators",
                        Separator::ALL.into_iter().map(|s| opt(s, s.label())).collect(),
                        &p.separator,
                        cx,
                        self.set_prompt(cx, |p, s| p.separator = s),
                    )),
            )
            .child(icons)
    }

    /// Layout: lines, frame, spacing, shrinking old prompts, durations. The
    /// Simple prompt has the first and the shrinking, your own starship.toml
    /// only the shrinking.
    fn layout_section(&self, ui: Ui, p: &PromptSettings, choice: Choice, cx: &Context<'_, Self>) -> impl IntoElement {
        let starship = choice == Choice::Starship;
        let mut durations: Vec<u32> = vec![0, 1000, 2000, 3000, 5000, 10_000, 30_000, 60_000];
        if !durations.contains(&p.duration_threshold_ms) {
            durations.push(p.duration_threshold_ms);
            durations.sort_unstable();
        }
        let duration_opts = durations
            .into_iter()
            .map(|ms| match ms {
                0 => opt(0, "Never"),
                ms if ms % 1000 == 0 => opt(ms, format!("After {} s", ms / 1000)),
                ms => opt(ms, format!("After {ms} ms")),
            })
            .collect();
        let two = p.two_line;
        let right = MODULES.iter().any(|m| p.module_on(m) && p.module_side(m) == Side::Right);
        let mut layout = group(ui);
        if choice != Choice::Own {
            layout = layout.child(row(ui, "Input on its own line").desc("Type commands on a line below the directory").control(toggle(
                "two-line",
                p.two_line,
                ui,
                self.host(cx, |h| h.prompt.two_line = !h.prompt.two_line),
            )));
        }
        if starship {
            layout = layout
                .child(
                    row(ui, "Frame")
                        .desc(if two { "Lines around the prompt's two lines" } else { "Needs the input on its own line" })
                        .disabled(!two)
                        .control(segmented(
                            "prompt-frame",
                            &Frame::ALL.map(|f| (f, f.label())),
                            &p.frame,
                            ui,
                            self.set_prompt(cx, |p, f| p.frame = f),
                        )),
                )
                .child(
                    row(ui, "Line across the gap")
                        .desc(if !two {
                            "Needs the input on its own line"
                        } else if right || p.frame == Frame::Full {
                            "Fills the gap between the left and the right side"
                        } else {
                            "Shows once something is on the right (Content)"
                        })
                        .disabled(!two)
                        .control(segmented(
                            "prompt-connection",
                            &Connection::ALL.map(|c| (c, c.label())),
                            &p.connection,
                            ui,
                            self.set_prompt(cx, |p, c| p.connection = c),
                        )),
                )
                .child(row(ui, "Empty line before each prompt").desc("Space between one command's output and the next prompt").control(
                    toggle("newline", p.newline_before, ui, self.host(cx, |h| h.prompt.newline_before = !h.prompt.newline_before)),
                ));
        }
        layout =
            layout.child(
                row(ui, "Shrink old prompts")
                    .desc("Once a command runs, its prompt becomes just ❯, so scrollback stays tidy")
                    .control(toggle("transient", p.transient, ui, self.host(cx, |h| h.prompt.transient = !h.prompt.transient))),
            );
        if starship {
            layout =
                layout.child(row(ui, "Show how long commands took").desc("For commands that ran at least this long").control(self.select(
                    "duration",
                    "Show how long commands took",
                    duration_opts,
                    &p.duration_threshold_ms,
                    cx,
                    self.set_prompt(cx, |p, ms| p.duration_threshold_ms = ms),
                )));
        }
        match choice {
            Choice::Starship => layout,
            Choice::Simple => layout.footer("A frame, spacing and how long commands took come with the Starship prompt"),
            Choice::Own => layout.footer("Your own starship.toml decides the rest of the layout"),
        }
    }

    fn directory_section(&self, ui: Ui, p: &PromptSettings, cx: &Context<'_, Self>) -> impl IntoElement {
        let d = &p.directory;
        let mut lengths: Vec<u8> = (0..=8).collect();
        if !lengths.contains(&d.truncation_length) {
            lengths.push(d.truncation_length);
        }
        let length_opts = lengths
            .into_iter()
            .map(|n| match n {
                0 => opt(0, "Whole path"),
                1 => opt(1, "Last folder"),
                n => opt(n, format!("Last {n} folders")),
            })
            .collect();
        let abbreviate_opts = (0..=DirectoryPrompt::MAX_ABBREVIATE.min(3))
            .chain((d.abbreviate > 3).then_some(d.abbreviate))
            .map(|n| match n {
                0 => opt(0, "Hide them").desc("Show the cut marker instead"),
                1 => opt(1, "First letter").desc("~/p/goatty/src, like fish"),
                n => opt(n, format!("First {n} letters")),
            })
            .collect();
        let directory = prompt::module("directory").expect("directory module");
        let current = p.modules.get("directory").and_then(|c| c.color.clone());
        let sub_len = d.substitutions.len();
        let subs = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(d.substitutions.iter().enumerate().map(|(i, s)| {
                let from = s.from.clone();
                let next_id: gpui::ElementId = if sub_len > 1 {
                    SharedString::from(format!("prompt-sub-remove-{}", i.min(sub_len - 2))).into()
                } else {
                    "prompt-sub-add".into()
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .h(px(36.))
                    .rounded(px(radius::of(radius::CONTROL)))
                    .bg(ui.field)
                    .font(Self::mono_font(cx))
                    .text_size(px(text::LABEL))
                    .child(div().truncate().child(SharedString::from(s.from.clone())))
                    .child(Icon::ChevronRight.svg().flex_shrink_0().size(px(14.)).text_color(ui.muted))
                    .child(div().flex_1().truncate().child(SharedString::from(if s.to.is_empty() {
                        "(nothing)".to_owned()
                    } else {
                        s.to.clone()
                    })))
                    .child(icon_button(
                        SharedString::from(format!("prompt-sub-remove-{i}")),
                        Icon::Trash,
                        "Remove",
                        ui,
                        self.act_window(cx, move |v, window, cx| {
                            focus::hand_over(&v.focus, focus::Handover::Control(next_id.clone()), window, cx);
                            let from = from.clone();
                            v.edit_host(cx, move |h| h.prompt.directory.substitutions.retain(|s| s.from != from));
                        }),
                    ))
            }))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(10.))
                    .child(field(ui, "Path", div().font(Self::mono_font(cx)).child(self.prompt.inputs.from.clone())).flex_1())
                    .child(field(ui, "Shown as", div().font(Self::mono_font(cx)).child(self.prompt.inputs.to.clone())).flex_1())
                    .child(button("prompt-sub-add", "Add", ButtonKind::Normal, ui, self.act(cx, |v, cx| v.add_substitution(cx)))),
            );
        group(ui)
            .child(row(ui, "Folders shown").desc("Long paths are cut to this many folders").control(self.select(
                "prompt-dir-length",
                "Folders shown",
                length_opts,
                &d.truncation_length,
                cx,
                self.set_prompt(cx, |p, n| p.directory.truncation_length = n),
            )))
            .child(row(ui, "Cut folders").desc("What's left of the folders that were cut").control(self.select(
                "prompt-dir-abbreviate",
                "Cut folders",
                abbreviate_opts,
                &d.abbreviate,
                cx,
                self.set_prompt(cx, |p, n| p.directory.abbreviate = n),
            )))
            .child(row(ui, "Start at the repository").desc("Inside a git repository, show the path from its top folder").control(toggle(
                "prompt-dir-repo",
                d.truncate_to_repo,
                ui,
                self.host(cx, |h| h.prompt.directory.truncate_to_repo = !h.prompt.directory.truncate_to_repo),
            )))
            .child(row(ui, "Highlight the repository").desc("Its top folder in bold").control(toggle(
                "prompt-dir-root",
                d.repo_root,
                ui,
                self.host(cx, |h| h.prompt.directory.repo_root = !h.prompt.directory.repo_root),
            )))
            .child(row(ui, "Lock on read-only folders").desc("A lock after folders you can't write to").control(toggle(
                "prompt-dir-lock",
                d.read_only,
                ui,
                self.host(cx, |h| h.prompt.directory.read_only = !h.prompt.directory.read_only),
            )))
            .child(row(ui, "Home folder as").desc("Stands for your home folder").control(Self::symbol_field(&self.prompt.inputs.home, cx)))
            .child(row(ui, "Cut folders as").desc("Marks where folders were cut").control(Self::symbol_field(&self.prompt.inputs.cut, cx)))
            .child(row(ui, "Directory color").control(self.color_select(
                "prompt-dir-color",
                "Directory color",
                current.as_deref(),
                p.default_color(directory),
                cx,
                |h, c| {
                    h.prompt.colors.follow_theme = false;
                    h.prompt.edit_module("directory", |m| m.color = c);
                },
            )))
            .child(row(ui, "Path replacements").desc("Show a path as something shorter, in order").below(subs))
    }

    fn character_section(&self, ui: Ui, p: &PromptSettings, cx: &Context<'_, Self>) -> impl IntoElement {
        let auto = if p.symbols == Symbols::Text { "Empty: > with text symbols" } else { "Empty: ❯" };
        group(ui)
            .child(row(ui, "After success").desc(auto).control(Self::symbol_field(&self.prompt.inputs.success, cx)))
            .child(row(ui, "After failure").desc("When the last command failed").control(Self::symbol_field(&self.prompt.inputs.error, cx)))
            .child(
                row(ui, "In vi command mode")
                    .desc("With vi keys, outside insert mode")
                    .control(Self::symbol_field(&self.prompt.inputs.vicmd, cx)),
            )
    }

    fn colors_section(&self, ui: Ui, p: &PromptSettings, cx: &Context<'_, Self>) -> impl IntoElement {
        let d = prompt::PromptColors::default();
        let dc = prompt::CharacterPrompt::default();
        let opt_of = |cur: &str, def: &str| (cur != def).then(|| cur.to_owned());
        let classic = p.style == PromptStyle::Classic;
        let rainbow = p.style == PromptStyle::Rainbow;
        let segments = p.style.has_segments();
        let accent_palette = segments && p.colors.palette == SegmentPalette::Accent;
        let framed = p.two_line && (p.frame != Frame::None || p.connection != Connection::None);
        let theme = cx.global::<AppSettings>().colors;
        let problems = if segments { p.contrast_problems(&theme) } else { Vec::new() };
        let fitted = {
            let mut f = p.clone();
            f.fit_to_theme(&theme);
            f == *p
        };
        let readable = if !segments {
            "Only for Classic and Segments".to_owned()
        } else if let Some(worst) = problems.first() {
            let names: Vec<&str> = problems.iter().flat_map(|l| &l.modules).filter_map(|id| prompt::module(id)).map(|m| m.label).collect();
            let more = if names.len() > 3 { format!(" and {} more", names.len() - 3) } else { String::new() };
            format!("Hard to read in this theme: {}{more} ({:.1}:1)", names[..names.len().min(3)].join(", "), worst.ratio)
        } else {
            "All segment text reads well in this theme".to_owned()
        };
        let readable_row = row(ui, "Readable text on segments").desc(readable).disabled(!segments);
        let readable_row = if segments && !fitted {
            readable_row.control(button(
                "prompt-fit-theme",
                "Fit to theme",
                ButtonKind::Normal,
                ui,
                self.act(cx, move |v, cx| v.edit_host(cx, |h| h.prompt.fit_to_theme(&theme))),
            ))
        } else {
            readable_row
        };
        let note = if p.colors.follow_theme {
            "Changing a color here stops matching the terminal theme (Look). Each module's own color is in Modules"
        } else {
            "Each module's own color is in Modules"
        };
        group(ui)
            .child(row(ui, "Prompt character").desc("After success").control(self.color_select(
                "prompt-color-ok",
                "Prompt character",
                opt_of(&p.character.success_color, &dc.success_color).as_deref(),
                &dc.success_color,
                cx,
                move |h, c| {
                    h.prompt.colors.follow_theme = false;
                    h.prompt.character.success_color = c.unwrap_or_else(|| prompt::CharacterPrompt::default().success_color);
                },
            )))
            .child(row(ui, "Prompt character after failure").control(self.color_select(
                "prompt-color-err",
                "Prompt character after failure",
                opt_of(&p.character.error_color, &dc.error_color).as_deref(),
                &dc.error_color,
                cx,
                move |h, c| h.prompt.character.error_color = c.unwrap_or_else(|| prompt::CharacterPrompt::default().error_color),
            )))
            .child(readable_row)
            .child(
                row(ui, "Accent color")
                    .desc(if accent_palette {
                        "Hero directory segment and highlight color"
                    } else {
                        "Only with Accent & tonal segment colors"
                    })
                    .disabled(!accent_palette)
                    .control(self.color_select(
                        "prompt-color-accent",
                        "Accent color",
                        opt_of(&p.colors.accent, &d.accent).as_deref(),
                        &d.accent,
                        cx,
                        |h, c| {
                            h.prompt.colors.follow_theme = false;
                            h.prompt.colors.accent = c.unwrap_or_else(|| prompt::PromptColors::default().accent);
                        },
                    )),
            )
            .child(
                row(ui, "Text on the accent segment")
                    .desc(if rainbow && accent_palette {
                        "Text inside the hero accent segment"
                    } else {
                        "Only for Segments with Accent & tonal"
                    })
                    .disabled(!(rainbow && accent_palette))
                    .control(self.color_select(
                        "prompt-color-accent-text",
                        "Text on the accent segment",
                        opt_of(&p.colors.accent_text, &d.accent_text).as_deref(),
                        &d.accent_text,
                        cx,
                        |h, c| {
                            h.prompt.colors.follow_theme = false;
                            h.prompt.colors.accent_text = c.unwrap_or_else(|| prompt::PromptColors::default().accent_text);
                        },
                    )),
            )
            .child(
                row(ui, "Segment background")
                    .desc(if classic {
                        "Behind the Classic bar"
                    } else if accent_palette {
                        "Behind the git and language segments"
                    } else {
                        "Only for Classic or Accent & tonal"
                    })
                    .disabled(!(classic || accent_palette))
                    .control(self.color_select(
                        "prompt-color-segment",
                        "Segment background",
                        opt_of(&p.colors.segment, &d.segment).as_deref(),
                        &d.segment,
                        cx,
                        |h, c| {
                            h.prompt.colors.follow_theme = false;
                            h.prompt.colors.segment = c.unwrap_or_else(|| prompt::PromptColors::default().segment);
                        },
                    )),
            )
            .child(
                row(ui, "Second segment color")
                    .desc(if rainbow && accent_palette {
                        "Every other segment: OS, tools and the clock"
                    } else {
                        "Only for Segments with Accent & tonal"
                    })
                    .disabled(!(rainbow && accent_palette))
                    .control(self.color_select(
                        "prompt-color-surface",
                        "Second segment color",
                        opt_of(&p.colors.surface, &d.surface).as_deref(),
                        if p.colors.surface.is_empty() { &p.colors.segment } else { &d.surface },
                        cx,
                        |h, c| {
                            h.prompt.colors.follow_theme = false;
                            h.prompt.colors.surface = c.unwrap_or_else(|| prompt::PromptColors::default().surface);
                        },
                    )),
            )
            .child(
                row(ui, "Separator color")
                    .desc(if classic { "Between segments of the bar" } else { "Only for Classic" })
                    .disabled(!classic)
                    .control(self.color_select(
                        "prompt-color-separator",
                        "Separator color",
                        opt_of(&p.colors.separator, &d.separator).as_deref(),
                        &d.separator,
                        cx,
                        |h, c| {
                            h.prompt.colors.follow_theme = false;
                            h.prompt.colors.separator = c.unwrap_or_else(|| prompt::PromptColors::default().separator);
                        },
                    )),
            )
            .child(
                row(ui, "Text on segments")
                    .desc(if rainbow {
                        if accent_palette {
                            "Text on tonal surface segments"
                        } else {
                            "On the colored segments. Default: the terminal's background"
                        }
                    } else {
                        "Only for Segments"
                    })
                    .disabled(!rainbow)
                    .control(self.color_select(
                        "prompt-color-text",
                        "Text on segments",
                        opt_of(&p.colors.segment_text, &d.segment_text).as_deref(),
                        &d.segment_text,
                        cx,
                        |h, c| {
                            h.prompt.colors.follow_theme = false;
                            h.prompt.colors.segment_text = c.unwrap_or_else(|| prompt::PromptColors::default().segment_text);
                        },
                    )),
            )
            .child(
                row(ui, "Frame and line across the gap")
                    .desc(if framed { "The lines around and across the prompt" } else { "With a frame or a line across the gap (Layout)" })
                    .disabled(!framed)
                    .control(self.color_select(
                        "prompt-color-frame",
                        "Frame and line across the gap",
                        opt_of(&p.colors.frame, &d.frame).as_deref(),
                        &d.frame,
                        cx,
                        |h, c| h.prompt.colors.frame = c.unwrap_or_else(|| prompt::PromptColors::default().frame),
                    )),
            )
            .footer(note)
    }

    // ---- Order ------------------------------------------------------------------

    /// The module order: optional inline preview, then the modules that are
    /// on, left and right, each with buttons to move it and to change sides.
    fn prompt_arrange(&self, ui: Ui, h: &HostSettings, show_preview: bool, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let p = &h.prompt;
        let query = self.prompt.filter.read(cx).text().trim().to_lowercase();
        let matches = |m: &Module| query.is_empty() || m.label.to_lowercase().contains(&query) || m.id.contains(&query);
        let side_section = |side: Side| {
            let shown: Vec<&'static Module> = p.arrange_rows(side).into_iter().filter(|m| matches(m)).collect();
            let visible: Rc<Vec<&'static str>> = Rc::new(shown.iter().map(|m| m.id).collect());
            let (title, desc, other, tip) = match side {
                Side::Left => ("Left", if p.two_line { "Above the input" } else { "Before the input" }, Side::Right, "Move to the right"),
                Side::Right => ("Right", "At the right edge", Side::Left, "Move to the left"),
            };
            let mut sec = section(ui, title).desc(desc);
            if side == Side::Left && !p.order.is_empty() {
                sec = sec.action(button(
                    "prompt-order-reset",
                    "Starship's order",
                    ButtonKind::Ghost,
                    ui,
                    self.act_window(cx, |v, window, cx| {
                        // The button goes; the directory's row is always there.
                        focus::hand_over(&v.focus, focus::Handover::Control("prompt-up-directory".into()), window, cx);
                        v.edit_host(cx, |h| h.prompt.order.clear());
                    }),
                ));
            }
            if shown.is_empty() {
                let note = if query.is_empty() { "Nothing here. Move a module here with its arrows" } else { "No modules match" };
                return sec.child(row(ui, note).disabled(true));
            }
            let n = shown.len();
            for (i, m) in shown.iter().copied().enumerate() {
                let followers = p.followers(m);
                let desc = if followers.is_empty() {
                    m.id.to_owned()
                } else {
                    format!("With {}", followers.iter().map(|f| f.label).collect::<Vec<_>>().join(", "))
                };
                let id = m.id;
                let mover = |up: bool| {
                    let visible = visible.clone();
                    let edge = if up { i == 0 } else { i + 1 == n };
                    icon_button(
                        SharedString::from(format!("prompt-{}-{id}", if up { "up" } else { "down" })),
                        if up { Icon::ArrowUp } else { Icon::ArrowDown },
                        if up { "Move up" } else { "Move down" },
                        ui,
                        self.act(cx, move |v, cx| v.move_prompt_module(id, up, &visible, cx)),
                    )
                    .when(edge, |b| b.opacity(0.35))
                };
                let side_id: gpui::ElementId = SharedString::from(format!("prompt-side-{id}")).into();
                let swap = icon_button(
                    side_id.clone(),
                    Icon::ArrowLeftRight,
                    tip,
                    ui,
                    self.act_window(cx, move |v, window, cx| {
                        // The row moves to the other side: keep focus on it there.
                        focus::hand_over(&v.focus, focus::Handover::Control(side_id.clone()), window, cx);
                        v.edit_host(cx, |h| h.prompt.set_module_side(prompt::module(id).expect("module"), other));
                    }),
                );
                let controls = div().flex().items_center().gap(px(4.)).child(mover(true)).child(mover(false)).child(swap);
                sec = sec.child(row(ui, m.label).desc(desc).control(controls));
            }
            sec
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .when(show_preview, |d| d.child(self.prompt_preview(ui, h, cx)))
            .child(search_field(ui, "prompt-arrange-search", &self.prompt.filter, window, cx))
            .child(side_section(Side::Left))
            .child(side_section(Side::Right))
            .child(
                kit::hint(
                    ui,
                    "A module shows only where it's relevant, so most of these take no room. Switch modules on or off in Modules.",
                )
                .px(px(4.)),
            )
            .into_any_element()
    }

    // ---- Modules ----------------------------------------------------------------

    fn module_matches(&self, p: &PromptSettings, m: &Module, query: &str) -> bool {
        let scope = match self.prompt.scope {
            Scope::All => true,
            Scope::On => p.module_on(m),
            Scope::Changed => p.modules.contains_key(m.id),
        };
        scope
            && (query.is_empty()
                || m.label.to_lowercase().contains(query)
                || m.id.contains(query)
                || m.category.label().to_lowercase().contains(query))
    }

    fn prompt_modules(&self, ui: Ui, h: &HostSettings, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let p = &h.prompt;
        let query = self.prompt.filter.read(cx).text().trim().to_lowercase();
        let count = |s: Scope| {
            MODULES
                .iter()
                .filter(|m| match s {
                    Scope::All => true,
                    Scope::On => p.module_on(m),
                    Scope::Changed => p.modules.contains_key(m.id),
                })
                .count()
        };
        let chip_for = |s: Scope, label: &'static str| {
            chip(
                ui,
                SharedString::from(format!("prompt-scope-{label}")),
                label,
                Some(count(s)),
                self.prompt.scope == s,
                self.act(cx, move |v, cx| {
                    v.prompt.scope = s;
                    cx.notify();
                }),
            )
        };
        let filters = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w(px(220.)).child(search_field(ui, "prompt-modules-search", &self.prompt.filter, window, cx)))
            .child(chip_for(Scope::All, "All"))
            .child(chip_for(Scope::On, "On"))
            .child(chip_for(Scope::Changed, "Changed"));
        let filtering = !query.is_empty() || self.prompt.scope != Scope::All;
        let groups: Vec<AnyElement> = Category::ALL
            .into_iter()
            .filter_map(|c| {
                let rows: Vec<&'static Module> = MODULES.iter().filter(|m| m.category == c && self.module_matches(p, m, &query)).collect();
                (!rows.is_empty()).then(|| self.module_group(ui, p, c, &rows, filtering, cx))
            })
            .collect();
        let empty = groups.is_empty().then(|| kit::empty(ui, Icon::Search, "No modules match", "Try another word, or show all modules"));
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(filters)
            .children(groups)
            .children(empty)
            .child(kit::hint(ui, "A module shows only where it's relevant: Rust in a Cargo project, AWS with a profile set. The preview on the Prompt page shows a few of them.").px(px(4.)))
            .into_any_element()
    }

    fn module_group(
        &self,
        ui: Ui,
        p: &PromptSettings,
        c: Category,
        rows: &[&'static Module],
        filtering: bool,
        cx: &Context<'_, Self>,
    ) -> AnyElement {
        let key = c.label();
        let open = filtering || !self.prompt.folded.contains(key);
        let total = MODULES.iter().filter(|m| m.category == c).count();
        let on = MODULES.iter().filter(|m| m.category == c && p.module_on(m)).count();
        let header_id: gpui::ElementId = SharedString::from(format!("prompt-fold-{key}")).into();
        let header = div()
            .id(header_id.clone())
            .role(Role::Button)
            .aria_label(SharedString::from(key))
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
            .child(div().text_size(px(text::BODY)).font_weight(FontWeight::SEMIBOLD).child(key))
            .child(div().text_size(px(text::SMALL)).text_color(ui.faint).child(SharedString::from(format!("{on} of {total} on"))))
            .on_click(cx.listener(move |v, _, _, cx| {
                if !v.prompt.folded.remove(key) {
                    v.prompt.folded.insert(key);
                }
                cx.notify();
            }));
        let header = focus::tab(header, &header_id, ui, Ring::Inner, Scroller::Page);
        let mut body = card(ui).child(header);
        if open {
            body = body.child(div().h(px(1.)).bg(ui.divider));
            for (i, m) in rows.iter().enumerate() {
                if i > 0 {
                    body = body.child(divider(ui));
                }
                body = body.child(self.module_row(ui, p, m, cx));
            }
        }
        body.into_any_element()
    }

    /// A module's symbol in its color, in a tinted square.
    fn module_badge(&self, ui: Ui, p: &PromptSettings, m: &Module, cx: &App) -> impl IntoElement {
        let t = &cx.global::<AppSettings>().colors;
        let symbol = p.module_symbol(m).trim().to_owned();
        let shown = if symbol.is_empty() { m.label.chars().next().map(String::from).unwrap_or_default() } else { symbol };
        div()
            .flex_shrink_0()
            .size(px(34.))
            .rounded(px(radius::of(radius::CONTROL)))
            .bg(rgb(t.background.0))
            .border_1()
            .border_color(ui.divider)
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .font(Self::mono_font(cx))
            .text_size(px(15.))
            .text_color(resolve(p.module_color(m), t).unwrap_or(ui.text))
            .child(SharedString::from(shown))
    }

    fn module_row(&self, ui: Ui, p: &PromptSettings, m: &'static Module, cx: &Context<'_, Self>) -> AnyElement {
        let on = p.module_on(m);
        let cfg = p.modules.get(m.id);
        let mut notes = Vec::new();
        if p.module_side(m) == Side::Right {
            notes.push("on the right");
        }
        if cfg.is_some_and(|c| c.symbol.is_some()) {
            notes.push("own symbol");
        }
        if cfg.is_some_and(|c| c.color.is_some()) {
            notes.push("own color");
        }
        let desc = if notes.is_empty() { m.id.to_owned() } else { format!("{} · {}", m.id, notes.join(", ")) };
        let fixed = matches!(m.id, "directory");
        let row_id: gpui::ElementId = SharedString::from(format!("prompt-module-{}", m.id)).into();
        let el = div()
            .id(row_id.clone())
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{} settings", m.label)))
            .flex()
            .items_center()
            .gap(px(14.))
            .min_h(px(58.))
            .px(px(16.))
            .py(px(10.))
            .cursor_pointer()
            .hover(|s| s.bg(ui.surface_hover))
            .child(self.module_badge(ui, p, m, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().text_size(px(text::BODY)).text_color(if on { ui.text } else { ui.muted }).child(m.label))
                            .when(fixed, |d| d.child(badge("Always", Tone::Neutral, ui))),
                    )
                    .child(div().text_size(px(text::SMALL)).text_color(ui.muted).truncate().child(SharedString::from(desc))),
            )
            .when(!fixed, |d| {
                d.child(
                    div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(
                        toggle(
                            SharedString::from(format!("prompt-on-{}", m.id)),
                            on,
                            ui,
                            self.host(cx, move |h| h.prompt.set_module_on(m, !on)),
                        )
                        .aria_label(SharedString::from(m.label)),
                    ),
                )
            })
            .child(Icon::ChevronRight.svg().size(px(16.)).text_color(ui.faint))
            .on_click(cx.listener(move |v, _, window, cx| v.open_module_dialog(m.id, window, cx)));
        focus::tab(el, &row_id, ui, Ring::Inner, Scroller::Page).into_any_element()
    }

    /// The open module's dialog (on/off, side, symbol, color), or the
    /// confirmation modal when a content preset would overwrite a custom
    /// module selection.
    pub(super) fn module_modal(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        if let Some(content) = self.prompt.confirm_content {
            let body = div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(div().text_size(px(text::BODY)).text_color(ui.text).child(SharedString::from(format!(
                    "Switch to “{}” ({})?",
                    content.label(),
                    content.description()
                ))))
                .child(
                    div()
                        .text_size(px(text::SMALL))
                        .text_color(ui.muted)
                        .child("This will replace your custom module selection, left/right placement and module order. Your visual look and per-module colors and symbols will stay."),
                );
            let footer = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(button("prompt-content-cancel", "Cancel", ButtonKind::Ghost, ui, self.act(cx, |v, cx| v.close_module_dialog(cx))))
                .child(button(
                    "prompt-content-confirm",
                    "Replace modules",
                    ButtonKind::Primary,
                    ui,
                    self.act(cx, |v, cx| v.confirm_content_preset(cx)),
                ));
            return Some(
                modal(ui, "prompt-content-confirm-modal", "Replace custom module layout?", body, footer)
                    .track_focus(&self.prompt.modal_focus)
                    .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| v.close_module_dialog(cx)))
                    .into_any_element(),
            );
        }
        let m = self.prompt.dialog.and_then(prompt::module)?;
        let h = self.host_value()?;
        let p = &h.prompt;
        let on = p.module_on(m);
        let cfg = p.modules.get(m.id).cloned().unwrap_or_default();
        let default_symbol = m.symbol(p.symbols);
        let lead = (m.lead() != m.id).then(|| prompt::module(m.lead())).flatten();
        let id = m.id;
        let symbol_row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().font(Self::mono_font(cx)).child(self.prompt.inputs.symbol.clone()))
            .when(cfg.symbol.is_some(), |d| {
                d.child(button(
                    "prompt-module-symbol-reset",
                    "Default",
                    ButtonKind::Ghost,
                    ui,
                    self.act_window(cx, move |v, window, cx| {
                        focus::hand_over(&v.prompt.modal_focus, focus::Handover::Control("prompt-module-color".into()), window, cx);
                        v.edit_host(cx, |h| h.prompt.edit_module(id, |c| c.symbol = None));
                        let shown = v
                            .host_value()
                            .and_then(|h| prompt::module(id).map(|m| h.prompt.module_symbol(m).to_owned()))
                            .unwrap_or_default();
                        v.prompt.inputs.symbol.update(cx, |i, cx| i.set_text(shown, cx));
                    }),
                ))
            });
        let symbol_note = if !m.has_symbol() && m.id != "os" {
            "This module has no symbol".to_owned()
        } else if default_symbol.trim().is_empty() {
            "Empty by default".to_owned()
        } else {
            format!("Default: {}", default_symbol.trim())
        };
        let color_note = match lead {
            Some(l) if p.style == PromptStyle::Rainbow => format!("In Segments it sits on {}'s color", l.label),
            _ if p.style == PromptStyle::Rainbow => "Its segment's background, from the terminal theme".to_owned(),
            _ if p.style == PromptStyle::Classic => "Its text, from the terminal theme".to_owned(),
            _ => "Its text".to_owned(),
        };
        let default_color = p.default_color(m);
        let fixed = m.id == "directory";
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(self.module_badge(ui, p, m, cx))
                    .child(div().flex_1().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(format!(
                        "Starship's {} module · {}",
                        m.id,
                        m.category.label()
                    ))))
                    .when(!fixed, |d| {
                        d.child(
                            toggle(
                                "prompt-module-on",
                                on,
                                ui,
                                self.host(cx, move |h| h.prompt.set_module_on(prompt::module(id).expect("module"), !on)),
                            )
                            .aria_label("Show it"),
                        )
                    }),
            )
            .child(field(
                ui,
                "Side",
                segmented(
                    "prompt-module-side",
                    &[(Side::Left, "Left"), (Side::Right, "Right")],
                    &p.module_side(m),
                    ui,
                    self.set_prompt(cx, move |p, s: Side| p.set_module_side(prompt::module(id).expect("module"), s)),
                ),
            ))
            .child(if fixed {
                field(ui, "Symbol", kit::hint(ui, "This module has no symbol")).opacity(0.55)
            } else {
                field(ui, "Symbol", symbol_row).child(kit::hint(ui, symbol_note))
            })
            .child(
                field(
                    ui,
                    "Color",
                    self.color_select("prompt-module-color", "Color", cfg.color.as_deref(), default_color, cx, move |h, c| {
                        h.prompt.edit_module(id, |m| m.color = c)
                    }),
                )
                .child(kit::hint(ui, color_note)),
            )
            .when(m.id == "time", |d| {
                d.child(field(
                    ui,
                    "Format",
                    segmented(
                        "prompt-time-format",
                        &TimeFormat::ALL.map(|f| (f, f.label())),
                        &p.time_format,
                        ui,
                        self.set_prompt(cx, |p, f| p.time_format = f),
                    ),
                ))
            });
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(kit::hint(ui, "Applied with the other shell changes").mr(px(8.)))
            .child(button("prompt-module-done", "Done", ButtonKind::Primary, ui, self.act(cx, |v, cx| v.close_module_dialog(cx))));
        Some(
            modal(ui, "prompt-module-modal", m.label, body, footer)
                .track_focus(&self.prompt.modal_focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| v.close_module_dialog(cx)))
                .into_any_element(),
        )
    }
}
