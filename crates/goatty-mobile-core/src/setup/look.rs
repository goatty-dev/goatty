//! The prompt: goatty's looks for it, what it shows, and a picture of it
//! made from the same layout the shell gets. The picture follows the
//! desktop's (`goatty-app/src/ui/prompt_preview.rs`).

use goatty_config::prompt::{
    Category, ContentPreset, Edge, Frame, IconsElsewhere, Layout, MODULES, Module, PREV_BG, Piece, Preset, PromptSettings, PromptStyle,
    SegmentPalette, Separator, Side, Style, Symbols, TimeFormat, module, palette,
};
use goatty_config::{HostSettings, ThemeColors};

/// A piece of the picture, colors as `0xAARRGGBB`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptSpan {
    pub text: String,
    pub color: u32,
    pub background: Option<u32>,
    pub bold: bool,
    /// Stretches as far as there's room.
    pub fill: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptLook {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub chosen: bool,
    pub lines: Vec<PromptLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptLine {
    pub spans: Vec<PromptSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptOption {
    pub value: String,
    pub label: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PromptControl {
    Switch { on: bool },
    Pick { value: String, options: Vec<PromptOption> },
}

/// A setting of the prompt. Set it with [`crate::App::set_prompt`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptRow {
    pub key: String,
    pub label: String,
    pub detail: String,
    pub control: PromptControl,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptSection {
    pub title: String,
    pub rows: Vec<PromptRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptModule {
    pub id: String,
    pub label: String,
    pub group: String,
    pub on: bool,
    pub right: bool,
    /// What it looks like, like `main`.
    pub sample: Option<String>,
    /// Wherever one is. The others show up in a folder that's about them.
    pub everyday: bool,
    /// Every prompt has it; it can't be hidden.
    pub fixed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptSetup {
    /// `starship`, `simple` or `own` (the user's `starship.toml`).
    pub engine: PromptRow,
    /// After a command that failed, to show all of it.
    pub picture: Vec<PromptLine>,
    /// Empty unless it's `starship`.
    pub looks: Vec<PromptLook>,
    pub contents: Vec<PromptLook>,
    pub sections: Vec<PromptSection>,
    pub modules: Vec<PromptModule>,
    /// Those that are on, in their order on the left and on the right.
    pub left: Vec<String>,
    pub right: Vec<String>,
}

const OWN_CONFIG: &str = "prefer_user_config";

fn engine(h: &HostSettings) -> &'static str {
    if !h.plugin_enabled("starship") {
        "simple"
    } else if h.plugin_bool("starship", OWN_CONFIG, false) {
        "own"
    } else {
        "starship"
    }
}

// ---- the picture ----

struct Picture<'a> {
    p: &'a PromptSettings,
    theme: &'a ThemeColors,
}

fn argb(c: goatty_config::Color) -> u32 {
    0xff00_0000 | c.0
}

enum Item {
    Span(String, Style),
    Fill,
}

impl Picture<'_> {
    fn color(&self, name: &str) -> Option<u32> {
        // "": the terminal's background, for text on colored segments.
        if name.is_empty() { Some(argb(self.theme.background)) } else { palette::resolve(name, self.theme).map(argb) }
    }

    fn colors(&self, style: &Style, last: &mut Option<String>) -> (u32, Option<u32>) {
        let name = |c: &Option<String>, last: &Option<String>| if c.as_deref() == Some(PREV_BG) { last.clone() } else { c.clone() };
        let (fg, bg) = (name(&style.fg, last), name(&style.bg, last));
        let known = |c: &Option<String>| c.as_deref().and_then(|c| self.color(c));
        let (text, back) = (argb(self.theme.foreground), argb(self.theme.background));
        let out = if style.inverted {
            (known(&bg).unwrap_or(back), Some(known(&fg).unwrap_or(text)))
        } else {
            (known(&fg).unwrap_or(text), known(&bg))
        };
        *last = bg;
        out
    }

    fn sample(&self, m: &Module) -> Option<String> {
        match m.id {
            "cmd_duration" => (1..=4_000).contains(&self.p.duration_threshold_ms).then(|| "4s".into()),
            "status" => Some("101".into()),
            "git_status" if self.p.style == PromptStyle::Rich => Some("[!?]".into()),
            "time" => Some(self.p.time_format.label().into()),
            _ => m.sample.map(str::to_owned),
        }
    }

    fn shows(&self, pieces: &[Piece]) -> bool {
        pieces.iter().any(|p| match p {
            Piece::Module(m) => self.sample(m).is_some(),
            Piece::Group(g) => self.shows(g),
            _ => false,
        })
    }

    fn module(&self, m: &Module, out: &mut Vec<Item>) {
        let Some(sample) = self.sample(m) else { return };
        let look = self.p.look(m);
        if !look.word.is_empty() {
            out.push(Item::Span(format!("{} ", look.word), Style::default()));
        }
        if m.id == "directory" {
            let (before, root, after) = self.p.preview_directory();
            let base = if root.is_empty() { look.style.clone() } else { look.style.clone().bold(false) };
            out.push(Item::Span(format!("{}{before}", look.lead), base.clone()));
            if !root.is_empty() {
                out.push(Item::Span(root, look.style.clone().bold_if_safe(true)));
                out.push(Item::Span(after, base));
            }
        } else {
            let has = m.content.contains("$symbol") || m.content.contains("${symbol}");
            let mut symbol = if has { self.p.module_symbol(m) } else { "" };
            if self.p.style.has_segments() && matches!(m.content, "$symbol" | "${symbol}") {
                symbol = symbol.trim_end();
            }
            out.push(Item::Span(format!("{}{symbol}{sample}", look.lead), look.style.clone()));
        }
        if !look.trail.is_empty() {
            out.push(Item::Span(look.trail.into(), Style::default()));
        }
    }

    fn walk(&self, pieces: &[Piece], lines: &mut Vec<Vec<Item>>) {
        for piece in pieces {
            if matches!(piece, Piece::LineBreak) {
                lines.push(Vec::new());
                continue;
            }
            if let Piece::Group(g) = piece {
                if self.shows(g) {
                    self.walk(g, lines);
                }
                continue;
            }
            let Some(line) = lines.last_mut() else { return };
            match piece {
                Piece::Text(t, style) => line.push(Item::Span(t.clone(), style.clone())),
                Piece::Module(m) => self.module(m, line),
                Piece::Fill => line.push(Item::Fill),
                Piece::Character => {
                    let [ok, _, _] = self.p.character_symbols();
                    line.push(Item::Span(format!("{ok} "), Style::fg(&self.p.character.success_color).bold(true)));
                }
                Piece::Group(_) | Piece::LineBreak => {}
            }
        }
    }

    fn line(&self, items: Vec<Item>) -> PromptLine {
        let mut last = None;
        let span = |i: Item| match i {
            Item::Span(text, style) => {
                let (color, background) = self.colors(&style, &mut last);
                PromptSpan { text, color, background, bold: style.bold, fill: false }
            }
            Item::Fill => {
                last = None;
                let color = self.color(&self.p.colors.frame).unwrap_or(argb(self.theme.foreground));
                PromptSpan { text: self.p.connection.symbol().trim().into(), color, background: None, bold: false, fill: true }
            }
        };
        PromptLine { spans: items.into_iter().map(span).filter(|s| s.fill || !s.text.is_empty()).collect() }
    }

    fn lines(&self) -> Vec<PromptLine> {
        let Layout { left, right } = self.p.layout();
        let (mut lines, mut end) = (vec![Vec::new()], vec![Vec::new()]);
        self.walk(&left, &mut lines);
        self.walk(&right, &mut end);
        let end: Vec<Item> = end.into_iter().flatten().collect();
        let last = lines.len() - 1;
        let right = self.line(end).spans;
        let mut out: Vec<PromptLine> = lines.into_iter().map(|l| self.line(l)).collect();
        if !right.is_empty() {
            let gap = PromptSpan { text: String::new(), color: 0, background: None, bold: false, fill: true };
            out[last].spans.push(gap);
            out[last].spans.extend(right);
        }
        out
    }

    /// goatty's small prompt without Starship.
    fn simple(&self) -> Vec<PromptLine> {
        let dir = Item::Span("~/projects/goatty".into(), Style::fg("blue"));
        let mark = Item::Span("❯ ".into(), Style::fg("green")); // ui-text: the prompt itself
        if self.p.two_line {
            vec![self.line(vec![dir]), self.line(vec![mark])]
        } else {
            vec![self.line(vec![dir, Item::Span(" ".into(), Style::default()), mark])]
        }
    }
}

// ---- the settings ----

/// The stored name of one of goatty's enums.
fn name<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn named<T: serde::de::DeserializeOwned>(v: &str) -> Option<T> {
    serde_json::from_value(v.into()).ok()
}

fn switch(key: &str, label: &str, detail: &str, on: bool) -> PromptRow {
    PromptRow { key: key.into(), label: label.into(), detail: detail.into(), control: PromptControl::Switch { on } }
}

fn pick(key: &str, label: &str, detail: &str, value: String, options: Vec<(String, String, &str)>) -> PromptRow {
    let options = options.into_iter().map(|(value, label, detail)| PromptOption { value, label, detail: detail.into() }).collect();
    PromptRow { key: key.into(), label: label.into(), detail: detail.into(), control: PromptControl::Pick { value, options } }
}

/// The options of one of goatty's enums.
fn all<T: serde::Serialize + Copy>(values: &[T], label: impl Fn(T) -> &'static str) -> Vec<(String, String, &'static str)> {
    values.iter().map(|v| (name(v), label(*v).to_string(), "")).collect()
}

fn duration(ms: u32) -> String {
    match ms {
        0 => "Never".into(),
        ms if ms % 1000 == 0 => format!("After {} s", ms / 1000),
        ms => format!("After {ms} ms"),
    }
}

/// `known`, with `now` among them.
fn with<T: Ord + Copy>(known: &[T], now: T) -> Vec<T> {
    let mut v = known.to_vec();
    if !v.contains(&now) {
        v.push(now);
        v.sort();
    }
    v
}

fn sections(p: &PromptSettings, starship: bool) -> Vec<PromptSection> {
    let section = |title: &str, rows: Vec<PromptRow>| PromptSection { title: title.into(), rows };
    let mut layout = vec![switch("two_line", "Input on its own line", "", p.two_line)];
    layout.push(switch("newline_before", "Empty line before the prompt", "", p.newline_before));
    layout.push(switch("transient", "Shrink old prompts", "Only their last character stays", p.transient));
    if !starship {
        return vec![section("Layout", layout)];
    }
    if p.two_line {
        layout.push(pick("frame", "Frame", "", name(&p.frame), all(&Frame::ALL, Frame::label)));
        let lines = goatty_config::prompt::Connection::ALL;
        layout.push(pick("connection", "Line to the right side", "", name(&p.connection), all(&lines, |c| c.label())));
    }
    let times = with(&[0, 500, 1000, 2000, 5000, 10_000], p.duration_threshold_ms);
    let times = times.into_iter().map(|t| (t.to_string(), duration(t), "")).collect();
    layout.push(pick("duration", "Show how long commands took", "", p.duration_threshold_ms.to_string(), times));

    let mut shapes = vec![pick("symbols", "Symbols", "", name(&p.symbols), all(&Symbols::ALL, Symbols::label))];
    if p.style.has_segments() {
        shapes.push(pick("tails", "Segment start", "", name(&p.tails), all(&Edge::ALL, Edge::label)));
        shapes.push(pick("heads", "Segment end", "", name(&p.heads), all(&Edge::ALL, Edge::label)));
        shapes.push(pick("palette", "Segment colors", "", name(&p.colors.palette), all(&SegmentPalette::ALL, SegmentPalette::label)));
    }
    if p.style == PromptStyle::Classic {
        shapes.push(pick("separator", "Separators", "", name(&p.separator), all(&Separator::ALL, Separator::label)));
    }
    if p.symbols == Symbols::Nerd {
        let detail = "They need a Nerd Font there";
        shapes.push(pick(
            "elsewhere",
            "Icons in other terminals",
            detail,
            name(&p.icons_elsewhere),
            all(&IconsElsewhere::ALL, IconsElsewhere::label),
        ));
    }
    shapes.push(switch("follow_theme", "Match the terminal's theme", "When goatty on a computer changes its theme", p.colors.follow_theme));

    let d = &p.directory;
    let folders = with(&[0, 1, 2, 3, 4, 5, 8], d.truncation_length).into_iter().map(|n| {
        let label = match n {
            0 => "Whole path".into(),
            1 => "Last folder".into(),
            n => format!("Last {n} folders"),
        };
        (n.to_string(), label, "")
    });
    let cut = with(&[0, 1, 2, 3], d.abbreviate).into_iter().map(|n| {
        let label = match n {
            0 => "Hide them".into(),
            1 => "First letter".into(),
            n => format!("First {n} letters"),
        };
        (n.to_string(), label, "")
    });
    let mut folder = vec![pick("folders", "Folders shown", "", d.truncation_length.to_string(), folders.collect())];
    if d.truncation_length > 0 {
        folder.push(pick("abbreviate", "Other folders", "", d.abbreviate.to_string(), cut.collect()));
    }
    folder.push(switch("to_repo", "Start at the repository", "", d.truncate_to_repo));
    folder.push(switch("repo_root", "Highlight the repository", "", d.repo_root));
    folder.push(switch("read_only", "Lock on read-only folders", "", d.read_only));

    let mut out = vec![section("Layout", layout), section("Symbols and shapes", shapes), section("Folder", folder)];
    if module("time").is_some_and(|m| p.module_on(m)) {
        out.push(section("Clock", vec![pick("time", "Format", "", name(&p.time_format), all(&TimeFormat::ALL, TimeFormat::label))]));
    }
    out
}

pub(crate) fn view(h: &HostSettings, theme: &ThemeColors) -> PromptSetup {
    let (p, how) = (&h.prompt, engine(h));
    let starship = how == "starship";
    let picture = |p: &PromptSettings| Picture { p, theme }.lines();
    let engines = vec![
        ("starship".to_string(), "Starship".to_string(), "Git, languages and more, in the look you choose"),
        ("simple".into(), "Simple".into(), "Only the folder"),
        ("own".into(), "My own starship.toml".into(), "goatty changes nothing in it"),
    ];
    let looks = Preset::ALL.into_iter().map(|l| {
        let made = l.apply(p, Some(theme));
        PromptLook {
            id: name_of_look(l),
            label: l.label().into(),
            detail: l.description().into(),
            chosen: Preset::of(p) == Some(l),
            lines: picture(&made),
        }
    });
    let contents = ContentPreset::ALL.into_iter().map(|c| PromptLook {
        id: c.label().into(),
        label: c.label().into(),
        detail: c.description().replace(" · ", ", ").replace('&', "and"), // ui-text: goatty's own words, made plain
        chosen: ContentPreset::of(p) == Some(c),
        lines: picture(&c.apply(p)),
    });
    let row = |m: &Module| PromptModule {
        id: m.id.into(),
        label: m.label.into(),
        group: m.category.label().into(),
        on: p.module_on(m),
        right: p.module_side(m) == Side::Right,
        sample: m.sample.map(plain).filter(|s| !s.is_empty()),
        everyday: everyday(m),
        fixed: m.id == "directory",
    };
    let order = |side| p.arrange_rows(side).into_iter().map(|m| m.id.to_string()).collect();
    let modules = Category::ALL.into_iter().flat_map(|c| MODULES.iter().filter(move |m| m.category == c));
    PromptSetup {
        engine: pick("engine", "Prompt", "", how.into(), engines),
        picture: match how {
            "starship" => picture(p),
            "simple" => Picture { p, theme }.simple(),
            _ => vec![],
        },
        looks: if starship { looks.collect() } else { vec![] },
        contents: if starship { contents.collect() } else { vec![] },
        sections: if how == "own" { vec![] } else { sections(p, starship) },
        modules: if starship { modules.map(row).collect() } else { vec![] },
        left: order(Side::Left),
        right: order(Side::Right),
    }
}

/// Without the icons that only the terminal's font has.
fn plain(text: &str) -> String {
    let icon = |c: char| matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10ffff}');
    text.replace(icon, "").trim().to_string()
}

fn everyday(m: &Module) -> bool {
    matches!(m.category, Category::System | Category::Vcs | Category::Status)
}

/// Past the next one that's listed with it: only the everyday ones have a
/// place somebody chooses.
fn step(p: &mut PromptSettings, m: &Module, up: bool) -> bool {
    let mut moved = false;
    loop {
        let rows = p.arrange_rows(p.module_side(m));
        let Some(i) = rows.iter().position(|r| r.id == m.id) else { return moved };
        let Some(next) = (if up { i.checked_sub(1) } else { Some(i + 1) }).and_then(|j| rows.get(j)) else { return moved };
        let last = everyday(next) || !everyday(m);
        if !p.move_module(m.id, up) {
            return moved;
        }
        moved = true;
        if last {
            return true;
        }
    }
}

fn name_of_look(l: Preset) -> String {
    l.label().to_lowercase()
}

/// Set what a [`PromptRow`] or one of the lists is about. False if there's
/// nothing by that name.
pub(crate) fn set(h: &mut HostSettings, key: &str, value: &str, theme: &ThemeColors) -> bool {
    if key == "engine" {
        h.edit_plugin("starship", |p| {
            p.enabled = value != "simple";
            match value {
                "own" => drop(p.settings.insert(OWN_CONFIG.into(), true.into())),
                "starship" => drop(p.settings.remove(OWN_CONFIG)),
                _ => {}
            }
        });
        return true;
    }
    let p = &mut h.prompt;
    let on = value == "true";
    /// Leaves it alone if the value isn't one.
    fn put<T>(to: &mut T, v: Option<T>) -> bool {
        v.map(|v| *to = v).is_some()
    }
    if let Some((what, id)) = key.split_once('.') {
        let Some(m) = module(id) else { return false };
        match what {
            "module" => p.set_module_on(m, on),
            "side" => p.set_module_side(m, if value == "right" { Side::Right } else { Side::Left }),
            "move" => return step(p, m, value == "up"),
            _ => return false,
        }
        return true;
    }
    match key {
        "look" => {
            let Some(l) = Preset::ALL.into_iter().find(|l| name_of_look(*l) == value) else { return false };
            *p = l.apply(p, Some(theme));
        }
        "content" => {
            let Some(c) = ContentPreset::ALL.into_iter().find(|c| c.label() == value) else { return false };
            *p = c.apply(p);
        }
        "two_line" => p.two_line = on,
        "newline_before" => p.newline_before = on,
        "transient" => p.transient = on,
        "to_repo" => p.directory.truncate_to_repo = on,
        "repo_root" => p.directory.repo_root = on,
        "read_only" => p.directory.read_only = on,
        "follow_theme" => {
            p.colors.follow_theme = on;
            if on {
                p.fit_to_theme(theme);
            }
        }
        "frame" => return put(&mut p.frame, named(value)),
        "connection" => return put(&mut p.connection, named(value)),
        "duration" => return put(&mut p.duration_threshold_ms, value.parse().ok()),
        "symbols" => return put(&mut p.symbols, named(value)),
        "tails" => return put(&mut p.tails, named(value)),
        "heads" => return put(&mut p.heads, named(value)),
        "palette" => {
            if !put(&mut p.colors.palette, named(value)) {
                return false;
            }
            if p.colors.follow_theme {
                p.fit_to_theme(theme);
            }
        }
        "separator" => return put(&mut p.separator, named(value)),
        "elsewhere" => return put(&mut p.icons_elsewhere, named(value)),
        "folders" => return put(&mut p.directory.truncation_length, value.parse().ok()),
        "abbreviate" => return put(&mut p.directory.abbreviate, value.parse().ok()),
        "time" => return put(&mut p.time_format, named(value)),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme() -> ThemeColors {
        goatty_config::ThemeSettings::default().colors()
    }

    #[test]
    fn every_look_has_a_picture() {
        let mut h = HostSettings::default();
        for look in Preset::ALL {
            assert!(set(&mut h, "look", &name_of_look(look), &theme()));
            let v = view(&h, &theme());
            let text: String = v.picture.iter().flat_map(|l| &l.spans).map(|s| s.text.as_str()).collect();
            assert!(text.contains("goatty"), "{look:?}: {text}");
            assert_eq!(v.looks.iter().find(|l| l.chosen).map(|l| l.id.clone()), Some(name_of_look(look)));
        }
    }

    #[test]
    fn every_option_can_be_chosen() {
        for look in ["bar", "rainbow", "starship"] {
            let mut h = HostSettings::default();
            set(&mut h, "look", look, &theme());
            set(&mut h, "two_line", "true", &theme());
            set(&mut h, "module.time", "true", &theme());
            for row in view(&h, &theme()).sections.into_iter().flat_map(|s| s.rows) {
                let PromptControl::Pick { value, options } = row.control else {
                    assert!(set(&mut h.clone(), &row.key, "false", &theme()), "{}", row.key);
                    continue;
                };
                assert!(options.iter().any(|o| o.value == value), "{}: {value}", row.key);
                for o in options {
                    let mut h = h.clone();
                    assert!(set(&mut h, &row.key, &o.value, &theme()), "{} {}", row.key, o.value);
                    let rows: Vec<_> = view(&h, &theme()).sections.into_iter().flat_map(|s| s.rows).collect();
                    if let Some(PromptControl::Pick { value, .. }) = rows.into_iter().find(|r| r.key == row.key).map(|r| r.control) {
                        assert_eq!(value, o.value, "{}", row.key);
                    }
                }
            }
        }
    }

    #[test]
    fn only_what_can_be_hidden_says_so() {
        for m in view(&HostSettings::default(), &theme()).modules {
            for on in ["true", "false"] {
                let mut h = HostSettings::default();
                set(&mut h, &format!("module.{}", m.id), on, &theme());
                let now = view(&h, &theme()).modules.into_iter().find(|n| n.id == m.id).unwrap().on;
                assert!(m.sample.as_ref().is_none_or(|s| !s.is_empty() && s.chars().all(|c| !('\u{e000}'..='\u{f8ff}').contains(&c))));
                assert_eq!(now, on == "true" || m.fixed, "{} {on}", m.id);
            }
        }
    }

    #[test]
    fn the_other_prompts_show_less() {
        let mut h = HostSettings::default();
        set(&mut h, "engine", "simple", &theme());
        let v = view(&h, &theme());
        assert!(v.looks.is_empty() && v.modules.is_empty() && !v.picture.is_empty());
        set(&mut h, "engine", "own", &theme());
        assert!(view(&h, &theme()).sections.is_empty());
        set(&mut h, "engine", "starship", &theme());
        assert_eq!(h, HostSettings::default());
    }

    #[test]
    fn modules_move() {
        let mut h = HostSettings::default();
        let before = view(&h, &theme()).left;
        assert!(set(&mut h, &format!("move.{}", before[1]), "up", &theme()));
        let after = view(&h, &theme()).left;
        assert_eq!((&after[0], &after[1]), (&before[1], &before[0]));
        set(&mut h, &format!("side.{}", before[0]), "right", &theme());
        assert!(view(&h, &theme()).right.contains(&before[0]));
    }

    #[test]
    fn everyday_parts_step_over_the_rest() {
        let mut h = HostSettings::default();
        let listed = |h: &HostSettings| {
            let v = view(h, &theme());
            let near: Vec<_> = v.modules.iter().filter(|m| m.everyday).map(|m| m.id.clone()).collect();
            v.left.into_iter().filter(|id| near.contains(id)).collect::<Vec<_>>()
        };
        let mut want = listed(&h);
        let last = want.len() - 1;
        for i in (1..=last).rev() {
            assert!(set(&mut h, &format!("move.{}", want[i]), "up", &theme()));
            want.swap(i, i - 1);
            assert_eq!(listed(&h), want);
        }
        assert!(set(&mut h, &format!("move.{}", want[0]), "down", &theme()));
        want.swap(0, 1);
        assert_eq!(listed(&h), want);
    }
}
