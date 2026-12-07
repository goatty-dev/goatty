//! Colors for the segment styles (Classic and Rainbow), taken from the
//! terminal theme's 16 colors so the prompt matches whatever theme is on.
//!
//! Starship colors that aren't one of the 16 (Starship's own `208` for
//! the package version, `#FFAFF3` for Gleam) are moved to the nearest of
//! the theme's six hues ([`theme_hue`]). Rainbow text defaults to the
//! terminal's background (Starship's `inverted`), which themes already keep
//! readable on their colors. [`fit_bar`] picks a Classic bar for a theme and
//! [`contrast_problems`] checks the text against it, with the theme editor's
//! WCAG ratio.

use serde::{Deserialize, Serialize};

use super::{MODULES, Module, PromptColor, PromptSettings, PromptStyle, xterm_rgb};
use crate::colorspace::contrast_ratio;
use crate::theme::{Color, ThemeColors};

/// Which of the theme's colors segments use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SegmentPalette {
    /// The theme's six normal colors.
    #[default]
    Normal,
    /// Their bright variants: softer, pastel segments.
    Bright,
}

impl SegmentPalette {
    pub const ALL: [Self; 2] = [Self::Normal, Self::Bright];

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Theme colors",
            Self::Bright => "Bright theme colors",
        }
    }
}

/// The base names of the theme's six hues (ANSI 1–6).
const HUES: [&str; 6] = ["red", "green", "yellow", "blue", "purple", "cyan"];

/// Segment colors that differ from "the module's own hue", following the
/// well-known powerline setups: blue directory, green branch, a purple OS
/// icon in front, a cyan clock on the right.
const SEGMENT: &[(&str, &str)] = &[
    ("os", "purple"),
    ("directory", "blue"),
    ("git_branch", "green"),
    ("git_commit", "green"),
    ("git_state", "yellow"),
    ("git_status", "yellow"),
    ("hg_branch", "green"),
    ("fossil_branch", "green"),
    ("pijul_channel", "green"),
    ("time", "cyan"),
    ("jobs", "cyan"),
    ("shell", "cyan"),
    ("memory_usage", "cyan"),
    ("helm", "cyan"),
    ("purescript", "cyan"),
];

/// The theme hue nearest to a Starship color, or `None` for black, white
/// and grays (which aren't hues and often sit near the background).
pub fn theme_hue(color: &str) -> Option<&'static str> {
    let (r, g, b) = match PromptColor::parse(color)? {
        PromptColor::Ansi(i) => return matches!(i % 8, 1..=6).then(|| HUES[usize::from(i % 8) - 1]),
        PromptColor::Indexed(i) => xterm_rgb(i),
        PromptColor::Rgb(r, g, b) => (r, g, b),
    };
    let (r, g, b) = (f32::from(r) / 255., f32::from(g) / 255., f32::from(b) / 255.);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let chroma = max - min;
    if chroma < 0.15 {
        return None;
    }
    let hue = if max == r {
        60. * ((g - b) / chroma).rem_euclid(6.)
    } else if max == g {
        60. * ((b - r) / chroma + 2.)
    } else {
        60. * ((r - g) / chroma + 4.)
    };
    Some(match hue {
        h if !(25. ..330.).contains(&h) => "red",
        h if h < 75. => "yellow",
        h if h < 165. => "green",
        h if h < 200. => "cyan",
        h if h < 265. => "blue",
        _ => "purple",
    })
}

/// `m`'s default color in Classic (its text) and Rainbow (its background):
/// one of the theme's colors.
pub fn segment_color(m: &Module, palette: SegmentPalette) -> &'static str {
    let base = SEGMENT.iter().find(|(id, _)| *id == m.id).map(|(_, c)| *c).or_else(|| theme_hue(m.color)).unwrap_or("cyan");
    match (palette, base) {
        (SegmentPalette::Normal, b) => b,
        (SegmentPalette::Bright, "red") => "bright-red",
        (SegmentPalette::Bright, "green") => "bright-green",
        (SegmentPalette::Bright, "yellow") => "bright-yellow",
        (SegmentPalette::Bright, "blue") => "bright-blue",
        (SegmentPalette::Bright, "purple") => "bright-purple",
        (SegmentPalette::Bright, _) => "bright-cyan",
    }
}

/// A Starship color as `theme` shows it.
pub fn resolve(color: &str, theme: &ThemeColors) -> Option<Color> {
    Some(match PromptColor::parse(color)? {
        PromptColor::Ansi(i) => theme.ansi[usize::from(i)],
        PromptColor::Indexed(i) => {
            let (r, g, b) = xterm_rgb(i);
            Color((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
        }
        PromptColor::Rgb(r, g, b) => Color((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)),
    })
}

/// Below this, segment text is hard to read: WCAG's ratio for large text
/// and UI parts, the bar the theme editor holds the ANSI colors to.
pub const MIN_CONTRAST: f32 = 3.0;

/// Text on a segment that's hard to read with `theme`.
#[derive(Debug, Clone, PartialEq)]
pub struct LowContrast {
    /// The modules drawn that way.
    pub modules: Vec<&'static str>,
    /// Text and background, as Starship colors ("" = the terminal's background).
    pub text: String,
    pub background: String,
    pub ratio: f32,
}

impl PromptSettings {
    /// The text color on `m`'s segment and the segment's background, in
    /// Classic and Rainbow ("" stands for the terminal's background).
    pub fn segment_colors(&self, m: &Module) -> Option<(String, String)> {
        match self.style {
            PromptStyle::Classic => Some((self.module_color(m).to_owned(), self.colors.segment.clone())),
            PromptStyle::Rainbow => Some((self.colors.segment_text.clone(), self.segment_color(m).to_owned())),
            _ => None,
        }
    }

    /// The segments whose text is hard to read with `theme`, worst first:
    /// every module that's on counts, wherever it shows.
    pub fn contrast_problems(&self, theme: &ThemeColors) -> Vec<LowContrast> {
        let mut out: Vec<LowContrast> = Vec::new();
        for m in MODULES.iter().filter(|m| self.module_on(m)) {
            let Some((text, bg)) = self.segment_colors(m) else { return Vec::new() };
            let color = |c: &str| if c.is_empty() { Some(theme.background) } else { resolve(c, theme) };
            let (Some(t), Some(b)) = (color(&text), color(&bg)) else { continue };
            let ratio = contrast_ratio(t, b);
            if ratio >= MIN_CONTRAST {
                continue;
            }
            match out.iter_mut().find(|l| l.text == text && l.background == bg) {
                Some(l) => l.modules.push(m.id),
                None => out.push(LowContrast { modules: vec![m.id], text, background: bg, ratio }),
            }
        }
        out.sort_by(|a, b| a.ratio.total_cmp(&b.ratio));
        out
    }

    /// Fit the colors to `theme`: a Classic bar the text reads well on
    /// ([`fit_bar`]) and Rainbow text in the terminal's background.
    pub fn fit_to_theme(&mut self, theme: &ThemeColors) {
        (self.colors.segment, self.colors.separator) = fit_bar(self, theme);
        self.colors.segment_text = String::new();
    }
}

/// The Classic bar for `theme` and the separators on it. The bar: of the
/// theme's black, bright black and shades of its background (toward the
/// text, or darker), the one the text reads best on among those that
/// stand out from the background. Black or bright black win when they're
/// about as good, since they follow the theme if it changes; a shade is
/// written as `#rrggbb`. The separators: the theme's bright black, white or
/// bright white, whichever shows on the bar first.
pub fn fit_bar(p: &PromptSettings, theme: &ThemeColors) -> (String, String) {
    let classic = PromptSettings { style: PromptStyle::Classic, ..p.clone() };
    let texts: Vec<Color> =
        MODULES.iter().filter(|m| classic.module_on(m)).filter_map(|m| resolve(classic.module_color(m), theme)).collect();
    let worst = |bar: Color| texts.iter().map(|&t| contrast_ratio(t, bar)).fold(f32::MAX, f32::min);
    let shows = |bar: Color| contrast_ratio(bar, theme.background) >= 1.1;
    let (bg, fg) = (theme.background, theme.foreground);
    // Shades near the background toward the text, and darker ones (darker
    // than a dark background, or a dark bar on a light one: p10k's look).
    let toward = [0.06, 0.1, 0.14, 0.18].map(|t| mix(bg, fg, t));
    let shades = toward.into_iter().chain([0.3, 0.45, 0.6, 0.8].map(|t| mix(bg, Color(0), t)));
    let best = shades.filter(|&c| shows(c)).max_by(|&a, &b| worst(a).total_cmp(&worst(b)));
    let best_score = best.map_or(0., worst);
    let ansi = ["black", "bright-black"]
        .into_iter()
        .map(|name| (name.to_owned(), resolve(name, theme).expect("an ANSI color")))
        .find(|&(_, c)| shows(c) && worst(c) >= MIN_CONTRAST.min(best_score - 0.2));
    let (bar, color) = ansi.or_else(|| best.map(|c| (format!("{c}"), c))).unwrap_or_else(|| ("black".into(), theme.ansi[0]));
    let separators = ["bright-black", "white", "bright-white"];
    let separator =
        separators.into_iter().find(|s| resolve(s, theme).is_some_and(|c| contrast_ratio(c, color) >= 1.6)).unwrap_or("bright-white");
    (bar, separator.to_owned())
}

/// `a` moved toward `b` by `t`, in RGB.
fn mix(a: Color, b: Color, t: f32) -> Color {
    let (ar, ag, ab) = a.rgb();
    let (br, bg, bb) = b.rgb();
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u32;
    Color((m(ar, br) << 16) | (m(ag, bg) << 8) | m(ab, bb))
}
