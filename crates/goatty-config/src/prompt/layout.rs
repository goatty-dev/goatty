//! What goes where in the prompt: the modules in order, the segment ends
//! and separators, frame, connection line and prompt character, as a tree
//! of [`Piece`]s. goatty-shell writes it as Starship format strings; the
//! settings window draws it with sample values. Keeping one description
//! keeps the preview honest.

use super::{AccentTier, Connection, Edge, Frame, Module, PromptSettings, PromptStyle, SegmentPalette, Side, accent_tier};

/// Starship's dynamic style token referring to the previous rendered span's
/// background color. Used to join adjacent powerline segments seamlessly even
/// when optional modules in between are hidden.
pub const PREV_BG: &str = "prev_bg";

/// Colors and weight, as Starship styles them (`bold fg:cyan bg:236`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Style {
    pub fg: Option<String>,
    pub bg: Option<String>,
    pub bold: bool,
    /// Foreground and background swapped (`inverted`): `fg` becomes the
    /// background and the text takes the terminal's background color.
    pub inverted: bool,
}

impl Style {
    pub fn fg(c: &str) -> Self {
        Self { fg: Some(c.to_owned()), ..Self::default() }
    }

    pub fn bg(c: &str) -> Self {
        Self { bg: Some(c.to_owned()), ..Self::default() }
    }

    pub fn on(fg: &str, bg: &str) -> Self {
        Self { fg: Some(fg.to_owned()), bg: Some(bg.to_owned()), ..Self::default() }
    }

    /// Text in the terminal's background color on `bg`.
    pub fn reversed(bg: &str) -> Self {
        Self { fg: Some(bg.to_owned()), inverted: true, ..Self::default() }
    }

    /// Text in `text` on `bg`, where "" is the terminal's background.
    pub fn segment(text: &str, bg: &str) -> Self {
        if text.is_empty() { Self::reversed(bg) } else { Self::on(text, bg) }
    }

    /// The background it draws, if not the terminal's.
    pub fn background(&self) -> Option<&str> {
        if self.inverted { self.fg.as_deref() } else { self.bg.as_deref() }
    }

    pub fn bold(mut self, b: bool) -> Self {
        self.bold = b;
        self
    }

    /// Apply `bold` only when it won't shift an inverted ANSI 0–7 segment's
    /// background via terminal `bold_is_bright` (e.g. `bold inverted fg:blue`
    /// turning into `bright-blue` while caps and adjacent text stay `blue`).
    pub fn bold_if_safe(self, b: bool) -> Self {
        let unsafe_bright = self.inverted
            && self.fg.as_deref().and_then(super::PromptColor::parse).is_some_and(|c| match c {
                super::PromptColor::Ansi(i) | super::PromptColor::Indexed(i) => i < 8,
                super::PromptColor::Rgb(..) => false,
            });
        self.bold(b && !unsafe_bright)
    }

    /// Starship's style string ("" for none).
    pub fn starship(&self) -> String {
        let mut parts = Vec::new();
        if self.bold {
            parts.push("bold".to_owned());
        }
        if self.inverted {
            parts.push("inverted".to_owned());
        }
        if let Some(fg) = &self.fg {
            parts.push(format!("fg:{fg}"));
        }
        if let Some(bg) = &self.bg {
            parts.push(format!("bg:{bg}"));
        }
        parts.join(" ")
    }
}

/// Part of the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// Literal text (segment ends, separators, frame).
    Text(String, Style),
    /// A module, drawn as its [`Look`] says.
    Module(&'static Module),
    /// Hidden when none of the modules in it shows.
    Group(Vec<Piece>),
    /// Stretches to push what follows to the right edge.
    Fill,
    LineBreak,
    /// The prompt character.
    Character,
}

impl Piece {
    fn text(s: &str, style: Style) -> Option<Self> {
        (!s.is_empty()).then(|| Self::Text(s.to_owned(), style))
    }
}

/// The whole prompt.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Layout {
    /// Starship's `format`: every line, ending with the prompt character.
    pub left: Vec<Piece>,
    /// Starship's `right_format`: right-aligned on the input line.
    pub right: Vec<Piece>,
}

/// How a module draws itself: `{word }{lead}{content}{trail}`, `lead` and
/// `content` in `style`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub word: &'static str,
    pub lead: &'static str,
    pub trail: &'static str,
    pub style: Style,
}

impl PromptSettings {
    /// The background of `m`'s segment in Segments/Rainbow: its lead module's color.
    pub fn segment_color<'a>(&'a self, m: &'a Module) -> &'a str {
        super::module(m.lead()).map_or_else(|| self.default_color(m), |lead| self.module_color(lead))
    }

    /// The text color drawn on `m`'s segment in Segments/Rainbow ("" = terminal bg).
    pub fn segment_text_color(&self, m: &Module) -> &str {
        if self.colors.palette != SegmentPalette::Accent {
            return &self.colors.segment_text;
        }
        let lead = super::module(m.lead()).unwrap_or(m);
        if self.modules.get(lead.id).and_then(|c| c.color.as_deref()).is_some() {
            return &self.colors.accent_text;
        }
        if accent_tier(lead) == AccentTier::Hero {
            return &self.colors.accent_text;
        }
        match m.id {
            "git_status" | "git_state" => &self.colors.accent,
            "status" => "red",
            _ if !self.colors.segment_text.is_empty() => &self.colors.segment_text,
            _ => "white",
        }
    }

    /// Whether multi-segment backgrounds (`PromptStyle::Rainbow`) draw as
    /// separated capsules with a space between them, rather than interlocking
    /// powerline transitions.
    pub fn separated_segments(&self) -> bool {
        self.tails != Edge::Flat && self.heads == self.tails
    }

    /// Whether `os` sits right after a shaped opening edge (e.g. `` in Pills,
    /// Goatty, Rainbow, Bar), where adding a leading space pushes the single
    /// icon glyph noticeably off-center to the right.
    fn os_follows_open(&self) -> bool {
        if !self.style.has_segments() {
            return false;
        }
        let Some(os) = super::module("os") else { return false };
        match self.module_side(os) {
            Side::Left => {
                if self.tails == Edge::Flat {
                    return false;
                }
                if self.style == PromptStyle::Rainbow && self.separated_segments() {
                    return true;
                }
                // Connected Rainbow / Classic: `os` sits right after `open` when
                // it is the first enabled module (or first always-on anchor) on
                // the left.
                let left_on: Vec<&'static Module> =
                    self.ordered().into_iter().filter(|m| self.module_on(m) && self.module_side(m) == Side::Left).collect();
                match self.style {
                    PromptStyle::Classic => left_on.first().is_some_and(|m| m.id == "os"),
                    PromptStyle::Rainbow => {
                        let first_always = left_on.iter().find(|m| m.always).map(|m| m.id);
                        first_always == Some("os") || left_on.first().is_some_and(|m| m.id == "os")
                    }
                    _ => false,
                }
            }
            Side::Right => self.heads != Edge::Flat,
        }
    }

    pub fn look(&self, m: &Module) -> Look {
        let color = self.module_color(m);
        let dir = m.id == "directory";
        let seg_lead = if m.id == "os" && self.os_follows_open() { "" } else { " " };
        match self.style {
            PromptStyle::Rich => Look { word: m.word, lead: "", trail: " ", style: Style::fg(color).bold(m.style.contains("bold")) },
            PromptStyle::Lean => Look { word: "", lead: "", trail: " ", style: Style::fg(color).bold(dir) },
            PromptStyle::Classic => Look { word: "", lead: seg_lead, trail: "", style: Style::on(color, &self.colors.segment).bold(dir) },
            PromptStyle::Rainbow => Look {
                word: "",
                lead: seg_lead,
                trail: "",
                style: Style::segment(self.segment_text_color(m), self.segment_color(m)).bold_if_safe(dir),
            },
        }
    }

    pub fn layout(&self) -> Layout {
        let on: Vec<&'static Module> = self.ordered().into_iter().filter(|m| self.module_on(m)).collect();
        self.layout_from(&on, true)
    }

    /// Compact layout for narrow terminals: drops right-side modules on two-line
    /// prompts (or keeps only directory + git when everything sits on the left).
    pub fn layout_compact(&self) -> Layout {
        let on: Vec<&'static Module> = self.ordered().into_iter().filter(|m| self.module_on(m)).collect();
        let has_right = on.iter().any(|m| self.module_side(m) == Side::Right);
        if self.two_line && has_right {
            let left_only: Vec<&'static Module> = on.into_iter().filter(|m| self.module_side(m) == Side::Left).collect();
            self.layout_from(&left_only, false)
        } else {
            let core: Vec<&'static Module> =
                on.into_iter().filter(|m| matches!(m.id, "directory" | "git_branch" | "git_state" | "git_status")).collect();
            self.layout_from(&core, false)
        }
    }

    /// Minimal layout for very narrow terminals: just the directory segment and
    /// prompt character.
    pub fn layout_minimal(&self) -> Layout {
        let dir: Vec<&'static Module> = super::module("directory").into_iter().collect();
        self.layout_from(&dir, false)
    }

    fn layout_from(&self, on: &[&'static Module], allow_full_frame: bool) -> Layout {
        let side = |s: Side| -> Vec<Vec<&'static Module>> {
            // Neighbours sharing a lead form one segment.
            let mut segs: Vec<Vec<&'static Module>> = Vec::new();
            for m in on.iter().copied().filter(|m| self.module_side(m) == s) {
                match segs.last_mut() {
                    Some(seg) if seg[0].lead() == m.lead() => seg.push(m),
                    _ => segs.push(vec![m]),
                }
            }
            segs
        };
        let left_side = self.side_pieces(&side(Side::Left), Side::Left);
        let right_side = self.side_pieces(&side(Side::Right), Side::Right);
        let segments = self.style.has_segments();
        let frame = Style::fg(&self.colors.frame);
        let (two, framed) = (self.two_line, self.two_line && self.frame != Frame::None);
        let full = allow_full_frame && two && self.frame == Frame::Full;

        let mut left = Vec::new();
        if framed {
            left.push(Piece::Text("╭─".into(), frame.clone()));
            if !segments {
                left.push(Piece::Text(" ".into(), Style::default()));
            }
        }
        left.extend(left_side);
        let mut right = Vec::new();
        if two {
            if !right_side.is_empty() || full {
                let line = self.connection != Connection::None;
                if line && segments {
                    left.push(Piece::Text(" ".into(), Style::default()));
                }
                left.push(Piece::Fill);
                if line {
                    left.push(Piece::Text(" ".into(), Style::default()));
                }
                left.extend(right_side);
                if full {
                    left.push(Piece::Text("─╮".into(), frame.clone()));
                }
            }
            left.push(Piece::LineBreak);
            if framed {
                left.push(Piece::Text("╰─".into(), frame.clone()));
            }
            left.push(Piece::Character);
            if full {
                right.push(Piece::Text("─╯".into(), frame));
            }
        } else {
            if segments {
                left.push(Piece::Text(" ".into(), Style::default()));
            }
            left.push(Piece::Character);
            right = right_side;
        }
        Layout { left, right }
    }

    /// One side's segments, with ends and separators for the style.
    fn side_pieces(&self, segs: &[Vec<&'static Module>], side: Side) -> Vec<Piece> {
        let modules = |seg: &[&'static Module]| seg.iter().map(|m| Piece::Module(m)).collect::<Vec<_>>();
        // A segment's left and right end: the left side points right, toward
        // the input; the right side points left.
        let (open, close) = match side {
            Side::Left => (self.tails.glyph(Side::Left), self.heads.glyph(Side::Right)),
            Side::Right => (self.heads.glyph(Side::Left), self.tails.glyph(Side::Right)),
        };
        match self.style {
            PromptStyle::Rich | PromptStyle::Lean => segs.iter().flat_map(|s| modules(s)).collect(),
            PromptStyle::Rainbow => {
                if segs.is_empty() {
                    return Vec::new();
                }
                if self.separated_segments() {
                    return self.separated_rainbow_pieces(segs, open, close);
                }
                self.connected_rainbow_pieces(segs, side, open, close)
            }
            PromptStyle::Classic => {
                if segs.is_empty() {
                    return Vec::new();
                }
                let bg = &self.colors.segment;
                let sep = Piece::Text(format!(" {}", self.separator.glyph(side)), Style::on(&self.colors.separator, bg));
                // Separators go between segments that show: before the
                // anchor (a segment that always shows) they follow their
                // segment, after it they precede it.
                let anchor = segs.iter().position(|s| s.iter().any(|m| m.always));
                let mut inner = Vec::new();
                for (i, seg) in segs.iter().enumerate() {
                    match anchor {
                        Some(a) if i == a => inner.extend(modules(seg)),
                        Some(a) if i < a => {
                            let mut g = modules(seg);
                            g.push(sep.clone());
                            inner.push(Piece::Group(g));
                        }
                        None if i == 0 => inner.push(Piece::Group(modules(seg))),
                        _ => {
                            let mut g = vec![sep.clone()];
                            g.extend(modules(seg));
                            inner.push(Piece::Group(g));
                        }
                    }
                }
                let mut bar: Vec<Piece> = Piece::text(open, Style::fg(bg)).into_iter().collect();
                bar.extend(inner);
                bar.push(Piece::Text(" ".into(), Style::bg(bg)));
                bar.extend(Piece::text(close, Style::fg(bg)));
                vec![Piece::Group(bar)]
            }
        }
    }

    /// Separated capsules (`Round`+`Round` pills, `Sharp`+`Sharp` ribbons,
    /// `Slanted`+`Slanted` badges, or `Blurred`): each segment gets both caps
    /// and a clean space between neighbours.
    fn separated_rainbow_pieces(&self, segs: &[Vec<&'static Module>], open: &str, close: &str) -> Vec<Piece> {
        let modules = |seg: &[&'static Module]| seg.iter().map(|m| Piece::Module(m)).collect::<Vec<_>>();
        let anchor = segs.iter().position(|s| s.iter().any(|m| m.always));
        let space = Piece::Text(" ".into(), Style::default());
        let mut out = Vec::new();
        for (i, seg) in segs.iter().enumerate() {
            let bg = self.segment_color(seg[0]).to_owned();
            let mut g = Vec::new();
            let lead_space = match anchor {
                Some(a) => i > a,
                None => i > 0,
            };
            let trail_space = anchor.is_some_and(|a| i < a);
            if lead_space {
                g.push(space.clone());
            }
            g.extend(Piece::text(open, Style::fg(&bg)));
            g.extend(modules(seg));
            g.push(Piece::Text(" ".into(), Style::bg(&bg)));
            g.extend(Piece::text(close, Style::fg(&bg)));
            if trail_space {
                g.push(space.clone());
            }
            out.push(Piece::Group(g));
        }
        out
    }

    /// Seamless interlocking powerline segments joined via Starship's
    /// `prev_bg` token, so hidden optional modules never leave notches or
    /// mismatched colors.
    fn connected_rainbow_pieces(&self, segs: &[Vec<&'static Module>], side: Side, open: &str, close: &str) -> Vec<Piece> {
        let modules = |seg: &[&'static Module]| seg.iter().map(|m| Piece::Module(m)).collect::<Vec<_>>();
        match side {
            Side::Left => {
                let Some(a) = segs.iter().position(|s| s.iter().any(|m| m.always)) else {
                    // No always-on anchor on the left: fall back to separated
                    // capsules so `prev_bg` is never read while unset.
                    return self.separated_rainbow_pieces(segs, open, close);
                };
                let mut out = Vec::new();
                // Any optional segments placed before the anchor render as
                // self-contained badges with a space so the anchor's opening
                // edge starts cleanly.
                for seg in &segs[..a] {
                    let bg = self.segment_color(seg[0]).to_owned();
                    let mut g = Vec::new();
                    g.extend(Piece::text(open, Style::fg(&bg)));
                    g.extend(modules(seg));
                    g.push(Piece::Text(" ".into(), Style::bg(&bg)));
                    g.extend(Piece::text(close, Style::fg(&bg)));
                    g.push(Piece::Text(" ".into(), Style::default()));
                    out.push(Piece::Group(g));
                }
                // The anchor always shows: opens the connected bar and sets `prev_bg`.
                let anchor_bg = self.segment_color(segs[a][0]).to_owned();
                out.extend(Piece::text(open, Style::fg(&anchor_bg)));
                out.extend(modules(&segs[a]));
                out.push(Piece::Text(" ".into(), Style::bg(&anchor_bg)));
                // Every segment after the anchor transitions seamlessly from `prev_bg`.
                for seg in &segs[a + 1..] {
                    let bg = self.segment_color(seg[0]).to_owned();
                    let mut g = Vec::new();
                    g.extend(Piece::text(close, Style::on(PREV_BG, &bg)));
                    g.extend(modules(seg));
                    g.push(Piece::Text(" ".into(), Style::bg(&bg)));
                    out.push(Piece::Group(g));
                }
                // Closing edge of the last visible segment onto the terminal background.
                out.extend(Piece::text(close, Style::fg(PREV_BG)));
                out
            }
            Side::Right => {
                // Right-side segments point left: each opens with `fg:this bg:prev_bg`.
                // When `prev_bg` is unset (the first visible right segment), Starship
                // leaves the background transparent; after that it carries the
                // previous segment's color seamlessly.
                let mut bar = Vec::new();
                for seg in segs {
                    let bg = self.segment_color(seg[0]).to_owned();
                    let mut g = Vec::new();
                    g.extend(Piece::text(open, Style::on(&bg, PREV_BG)));
                    g.extend(modules(seg));
                    g.push(Piece::Text(" ".into(), Style::bg(&bg)));
                    bar.push(Piece::Group(g));
                }
                bar.extend(Piece::text(close, Style::fg(PREV_BG)));
                vec![Piece::Group(bar)]
            }
        }
    }
}
