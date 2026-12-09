//! Draws the prompt the way the prompt settings make Starship draw it, with
//! sample values (a repository `goatty`, a Rust crate, a command that took
//! 4 s and failed). It walks the same [`Layout`] goatty-shell turns into
//! `starship.toml`, so the preview and the shell agree on what goes where.
//!
//! Powerline caps/arrows (`U+E0B0..=U+E0BF`) and box-drawing separators/frames
//! (`U+2500..=U+257F`) are rendered with [`crate::terminal::box_drawing`], the
//! exact same vector renderer goatty's terminal uses, at the exact line height
//! of adjacent background spans so edges never step or drift.

use goatty_config::ThemeColors;
use goatty_config::prompt::{Connection, Layout, Module, PREV_BG, Piece, PromptSettings, PromptStyle, Style, palette};
use gpui::{
    AnyElement, ContentMask, Div, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled, canvas, div, prelude::*, px, rgb,
};

use crate::terminal::box_drawing;

/// A color from the settings, in the theme's palette ("" is the
/// terminal's background, as for text on Rainbow segments).
pub fn resolve(color: &str, t: &ThemeColors) -> Option<Hsla> {
    let c = if color.is_empty() { t.background } else { palette::resolve(color, t)? };
    Some(rgb(c.0).into())
}

/// What happened before the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// A new shell: no duration, no status.
    Fresh,
    /// A command that ran 4 s and failed with 101.
    Failed,
}

/// One drawn piece of a line.
enum Item {
    Span(String, Style),
    Fill,
}

/// Draws prompts for one set of settings.
pub struct Preview<'a> {
    pub p: &'a PromptSettings,
    pub theme: &'a ThemeColors,
    /// Starship is on (else goatty's small built-in prompt).
    pub starship: bool,
    pub line_height: f32,
}

impl Preview<'_> {
    fn hsla(&self, c: Option<&str>, fallback: Hsla) -> Hsla {
        c.and_then(|c| resolve(c, self.theme)).unwrap_or(fallback)
    }

    fn fg(&self) -> Hsla {
        rgb(self.theme.foreground.0).into()
    }

    fn bg(&self) -> Hsla {
        rgb(self.theme.background.0).into()
    }

    /// Resolve a span's effective `(fg, bg)` using `prev_bg`, and update
    /// `prev_bg` to match Starship's `prev_bg` tracking.
    fn resolve_span_colors(&self, style: &Style, prev_bg: &mut Option<String>) -> (Hsla, Option<Hsla>) {
        let fg_name = match style.fg.as_deref() {
            Some(PREV_BG) => prev_bg.as_deref(),
            other => other,
        };
        let bg_name = match style.bg.as_deref() {
            Some(PREV_BG) => prev_bg.as_deref(),
            other => other,
        };
        let (fg, bg) = if style.inverted {
            // Swapped: the text takes the background (the terminal's if none).
            (self.hsla(bg_name, self.bg()), Some(self.hsla(fg_name, self.fg())))
        } else {
            (self.hsla(fg_name, self.fg()), bg_name.and_then(|c| resolve(c, self.theme)))
        };
        // Starship's `prev_bg` tracks the explicit background color (not `inverted` fg).
        *prev_bg = bg_name.map(str::to_owned);
        (fg, bg)
    }

    /// Render one span, splitting out geometric glyphs (Powerline caps/arrows
    /// and box-drawing lines) so they paint at exact cell height via
    /// `box_drawing::draw` while regular text shares the exact same height.
    fn render_span(&self, text: &str, style: &Style, prev_bg: &mut Option<String>) -> Vec<AnyElement> {
        let (fg, bg) = self.resolve_span_colors(style, prev_bg);
        let bold = style.bold;
        let lh = self.line_height;
        let mut out = Vec::new();
        let mut buf = String::new();
        let flush = |buf: &mut String, out: &mut Vec<AnyElement>| {
            if buf.is_empty() {
                return;
            }
            let chunk = std::mem::take(buf);
            out.push(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .h(px(lh))
                    .text_color(fg)
                    .when_some(bg, |d, bg| d.bg(bg))
                    .when(bold, |d| d.font_weight(FontWeight::BOLD))
                    .child(SharedString::from(chunk))
                    .into_any_element(),
            );
        };
        for ch in text.chars() {
            if box_drawing::is_custom(ch) {
                flush(&mut buf, &mut out);
                out.push(self.geometric_glyph(ch, fg, bg));
            } else {
                buf.push(ch);
            }
        }
        flush(&mut buf, &mut out);
        out
    }

    /// Paint a single Powerline or box-drawing glyph using `box_drawing::draw`,
    /// spanning the exact `line_height` so caps and arrows align seamlessly
    /// with adjacent segment backgrounds.
    fn geometric_glyph(&self, ch: char, fg: Hsla, bg: Option<Hsla>) -> AnyElement {
        let lh = self.line_height;
        let cw = (lh * 0.5).round().max(6.0);
        let font_size = (lh * 0.65).max(10.0);
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let scale = window.scale_factor();
                if let Some(bg) = bg {
                    window.paint_quad(gpui::fill(bounds, bg));
                }
                let grid = box_drawing::CellGrid::new(bounds.origin, bounds.size.width, bounds.size.height, px(font_size), scale);
                let cell = grid.cell(0, 0);
                let mut rects = Vec::new();
                let mut paths = Vec::new();
                box_drawing::draw(ch, cell, &grid, fg, &mut rects, &mut paths);
                for r in rects {
                    window.paint_quad(gpui::fill(r.to_bounds(scale), r.color));
                }
                for p in paths {
                    if let Some(clip) = p.clip {
                        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                            window.paint_path(p.path, p.color);
                        });
                    } else {
                        window.paint_path(p.path, p.color);
                    }
                }
            },
        )
        .flex_shrink_0()
        .w(px(cw))
        .h(px(lh))
        .into_any_element()
    }

    /// The prompt's lines; the last one ends with `input` (what's typed,
    /// the cursor) and the right prompt.
    pub fn prompt(&self, moment: Moment, input: impl IntoElement) -> Vec<Div> {
        let failed = moment == Moment::Failed;
        if !self.starship {
            return self.builtin(failed, input);
        }
        let Layout { left, right } = self.p.layout();
        let mut lines: Vec<Vec<Item>> = vec![Vec::new()];
        self.walk(&left, moment, &mut lines);
        let mut right_items = vec![Vec::new()];
        self.walk(&right, moment, &mut right_items);
        let n = lines.len();
        let mut input = Some(input.into_any_element());
        lines
            .into_iter()
            .enumerate()
            .map(|(i, items)| {
                let mut line = self.line(items);
                if i + 1 == n {
                    line = line.children(input.take());
                    let r: Vec<Item> = right_items.drain(..).flatten().collect();
                    if !r.is_empty() {
                        line = line.child(div().flex_1().min_w(px(8.))).children(self.render_items(r));
                    }
                }
                line
            })
            .collect()
    }

    /// An accepted command's prompt when the transient prompt is on: just
    /// the prompt character.
    pub fn transient(&self, failed: bool, input: impl IntoElement) -> Div {
        let mut items = Vec::new();
        self.character(failed, &mut items);
        self.line(items).child(input)
    }

    fn line(&self, items: Vec<Item>) -> Div {
        div()
            .flex()
            .items_center()
            .h(px(self.line_height))
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .children(self.render_items(items))
    }

    fn render_items(&self, items: Vec<Item>) -> Vec<AnyElement> {
        let mut prev_bg: Option<String> = None;
        let mut out = Vec::new();
        for it in items {
            match it {
                Item::Span(text, style) => out.extend(self.render_span(&text, &style, &mut prev_bg)),
                Item::Fill => {
                    prev_bg = None;
                    let c = &self.p.connection;
                    let fill = div().flex_1().min_w(px(8.)).h(px(self.line_height)).flex().items_center().overflow_hidden();
                    let el = if *c == Connection::None {
                        fill.into_any_element()
                    } else {
                        fill.text_color(self.hsla(Some(&self.p.colors.frame), self.fg()))
                            .child(SharedString::from(c.symbol().repeat(240)))
                            .into_any_element()
                    };
                    out.push(el);
                }
            }
        }
        out
    }

    fn walk(&self, pieces: &[Piece], moment: Moment, lines: &mut Vec<Vec<Item>>) {
        for piece in pieces {
            match piece {
                Piece::Text(t, style) => push(lines, Item::Span(t.clone(), style.clone())),
                Piece::Module(m) => {
                    if let Some(items) = self.module(m, moment) {
                        for it in items {
                            push(lines, it);
                        }
                    }
                }
                Piece::Group(g) => {
                    if self.shows(g, moment) {
                        self.walk(g, moment, lines);
                    }
                }
                Piece::Fill => push(lines, Item::Fill),
                Piece::LineBreak => lines.push(Vec::new()),
                Piece::Character => {
                    let mut items = Vec::new();
                    self.character(moment == Moment::Failed, &mut items);
                    for it in items {
                        push(lines, it);
                    }
                }
            }
        }
    }

    /// A group shows when a module in it does.
    fn shows(&self, pieces: &[Piece], moment: Moment) -> bool {
        pieces.iter().any(|p| match p {
            Piece::Module(m) => self.sample(m, moment).is_some(),
            Piece::Group(g) => self.shows(g, moment),
            _ => false,
        })
    }

    fn sample(&self, m: &Module, moment: Moment) -> Option<String> {
        let after = moment == Moment::Failed;
        match m.id {
            "cmd_duration" => (after && self.p.duration_threshold_ms <= 4_000).then(|| "4s".into()),
            "status" => after.then(|| "101".into()),
            "git_status" if self.p.style == PromptStyle::Rich => Some("[!?]".into()),
            // Its labels are samples.
            "time" => Some(self.p.time_format.label().into()),
            _ => m.sample.map(str::to_owned),
        }
    }

    fn module(&self, m: &Module, moment: Moment) -> Option<Vec<Item>> {
        let sample = self.sample(m, moment)?;
        let look = self.p.look(m);
        let mut items = Vec::new();
        if !look.word.is_empty() {
            items.push(Item::Span(format!("{} ", look.word), Style::default()));
        }
        if m.id == "directory" {
            let (before, root, after) = self.p.preview_directory();
            let base = if root.is_empty() { look.style.clone() } else { look.style.clone().bold(false) };
            items.push(Item::Span(format!("{}{before}", look.lead), base.clone()));
            if !root.is_empty() {
                items.push(Item::Span(root, look.style.clone().bold_if_safe(true)));
                items.push(Item::Span(after, base));
            }
        } else {
            let mut symbol = if m.content.contains("$symbol") || m.content.contains("${symbol}") { self.p.module_symbol(m) } else { "" };
            if self.p.style.has_segments() && matches!(m.content, "$symbol" | "${symbol}") {
                symbol = symbol.trim_end();
            }
            items.push(Item::Span(format!("{}{symbol}{sample}", look.lead), look.style.clone()));
        }
        if !look.trail.is_empty() {
            items.push(Item::Span(look.trail.into(), Style::default()));
        }
        Some(items)
    }

    fn character(&self, failed: bool, items: &mut Vec<Item>) {
        let [ok, err, _] = self.p.character_symbols();
        let c = &self.p.character;
        let (sym, color) = if failed { (err, &c.error_color) } else { (ok, &c.success_color) };
        items.push(Item::Span(format!("{sym} "), Style::fg(color).bold(true)));
    }

    /// goatty's small prompt without Starship.
    fn builtin(&self, failed: bool, input: impl IntoElement) -> Vec<Div> {
        let dir = Item::Span("~/projects/goatty".into(), Style::fg("blue"));
        let mark = Item::Span("❯ ".into(), Style::fg(if failed { "red" } else { "green" }));
        if self.p.two_line {
            vec![self.line(vec![dir]), self.line(vec![mark]).child(input)]
        } else {
            vec![self.line(vec![dir, Item::Span(" ".into(), Style::default()), mark]).child(input)]
        }
    }
}

fn push(lines: &mut [Vec<Item>], it: Item) {
    if let Some(l) = lines.last_mut() {
        l.push(it);
    }
}
