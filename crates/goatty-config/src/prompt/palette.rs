//! Colors for the segment styles (Classic and Segments/Rainbow), derived from
//! the terminal theme so the prompt matches whatever theme is on.
//!
//! Three segment palettes:
//! - [`SegmentPalette::Accent`]: the theme's accent color on the directory
//!   hero segment, paired with two stepped tonal surfaces for the rest.
//! - [`SegmentPalette::Normal`]: the theme's six ANSI hues (rainbow).
//! - [`SegmentPalette::Bright`]: their bright variants (pastel rainbow).
//!
//! Starship colors that aren't one of the 16 (Starship's own `208` for the
//! package version, `#FFAFF3` for Gleam) are moved to the nearest of the
//! theme's six hues ([`theme_hue`]). Rainbow text defaults to the terminal's
//! background (Starship's `inverted`), which themes already keep readable on
//! their colors. [`fit_bar`] picks a Classic bar for a theme, [`fit_accent`]
//! derives the accent and tonal surface ramp for [`SegmentPalette::Accent`],
//! and [`contrast_problems`] checks every showing segment with WCAG contrast.

use serde::{Deserialize, Serialize};

use super::{Category, MODULES, Module, PromptColor, PromptSettings, PromptStyle, xterm_rgb};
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
    /// The theme's accent color on the directory, paired with stepped tonal
    /// surfaces for the remaining segments.
    Accent,
}

impl SegmentPalette {
    pub const ALL: [Self; 3] = [Self::Accent, Self::Normal, Self::Bright];

    pub fn label(self) -> &'static str {
        match self {
            Self::Accent => "Accent & tonal",
            Self::Normal => "Theme hues",
            Self::Bright => "Bright hues",
        }
    }
}

/// Which tonal tier a module uses in [`SegmentPalette::Accent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccentTier {
    /// The hero segment (`directory`): theme accent background + `accent_text`.
    Hero,
    /// Primary elevated surface (`colors.segment`).
    Primary,
    /// Secondary elevated surface (`colors.surface`), alternating with Primary
    /// so adjacent tonal segments stay visibly distinct.
    Secondary,
}

/// Tonal tier for `m` in [`SegmentPalette::Accent`]: directory is the hero,
/// and common neighbours (`os → dir → git → pkg → lang → duration → time`)
/// alternate between Primary and Secondary surfaces.
pub fn accent_tier(m: &Module) -> AccentTier {
    match m.id {
        "directory" => AccentTier::Hero,
        "username" | "hostname" => AccentTier::Primary,
        "os" | "cmd_duration" | "status" | "jobs" | "time" => AccentTier::Secondary,
        _ => match m.category {
            Category::Vcs | Category::Languages => AccentTier::Primary,
            Category::Build | Category::Environment | Category::Cloud | Category::System | Category::Status => AccentTier::Secondary,
        },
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
/// one of the theme's colors. For [`SegmentPalette::Accent`], callers use
/// [`PromptSettings::segment_bg`] / [`PromptSettings::default_color`] which
/// read the fitted accent and tonal surface colors from [`PromptColors`].
pub fn segment_color(m: &Module, palette: SegmentPalette) -> &'static str {
    let base = SEGMENT.iter().find(|(id, _)| *id == m.id).map(|(_, c)| *c).or_else(|| theme_hue(m.color)).unwrap_or("cyan");
    match (palette, base) {
        (SegmentPalette::Normal | SegmentPalette::Accent, b) => b,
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

/// Fitted colors for [`SegmentPalette::Accent`] derived from a terminal theme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccentColors {
    pub accent: String,
    pub accent_text: String,
    pub segment: String,
    pub surface: String,
    pub segment_text: String,
    pub separator: String,
}

/// Derive a cohesive accent + stepped tonal surface palette from `theme`,
/// ensuring high WCAG contrast on both dark and light themes.
pub fn fit_accent(theme: &ThemeColors) -> AccentColors {
    let (bg, fg, accent) = (theme.background, theme.foreground, theme.accent());
    let dark = theme.is_dark();

    // Primary and secondary tonal surfaces: subtly tinted toward the accent
    // so they harmonize with the theme while remaining clearly distinct steps.
    let (t_primary, t_secondary, tint_p, tint_s) = if dark { (0.17, 0.085, 0.05, 0.03) } else { (0.095, 0.045, 0.035, 0.02) };
    let primary = mix(mix(bg, fg, t_primary), accent, tint_p);
    let secondary = mix(mix(bg, fg, t_secondary), accent, tint_s);

    // Ensure the accent stays readable when drawn as text on `primary` (e.g.
    // git status indicators and Bar's directory label) without losing its hue.
    let accent_fit = ensure_contrast(accent, primary, fg, 3.2);

    // High-contrast ink on the accent hero segment.
    let accent_text = best_ink(accent_fit, bg, dark);
    // High-contrast ink on tonal surfaces (prefer the theme's foreground).
    let segment_text =
        if contrast_ratio(fg, primary) >= 4.5 && contrast_ratio(fg, secondary) >= 4.5 { fg } else { best_ink(primary, fg, dark) };
    let separator = mix(primary, fg, if dark { 0.34 } else { 0.38 });

    AccentColors {
        accent: format!("{accent_fit}"),
        accent_text: format!("{accent_text}"),
        segment: format!("{primary}"),
        surface: format!("{secondary}"),
        segment_text: format!("{segment_text}"),
        separator: format!("{separator}"),
    }
}

/// Nudge `color` toward `target` until it reaches `min_ratio` contrast on `bg`.
pub fn ensure_contrast(color: Color, bg: Color, target: Color, min_ratio: f32) -> Color {
    if contrast_ratio(color, bg) >= min_ratio {
        return color;
    }
    for step in 1..=24 {
        let cand = mix(color, target, step as f32 / 24.0);
        if contrast_ratio(cand, bg) >= min_ratio {
            return cand;
        }
    }
    target
}

/// A readable accent color for text drawn directly on `theme.background`
/// (used by accent-tinted Lean presets like Pure and Minimal).
pub fn accent_on_bg(theme: &ThemeColors) -> String {
    format!("{}", ensure_contrast(theme.accent(), theme.background, theme.foreground, MIN_CONTRAST))
}

/// A readable accent color for text drawn on a tonal surface `bar` (Classic + Accent).
pub fn accent_on_surface(theme: &ThemeColors, bar: Color) -> String {
    format!("{}", ensure_contrast(theme.accent(), bar, theme.foreground, 3.5))
}

/// Best readable text color on `surface` (preferring `preferred` when dark
/// and already >= 4.5:1 so dark themes get cohesive terminal-bg ink).
fn best_ink(surface: Color, preferred: Color, dark: bool) -> Color {
    let dark_ink = Color(0x101014);
    let light_ink = Color(0xffffff);
    if dark && contrast_ratio(preferred, surface) >= 4.5 && contrast_ratio(preferred, surface) >= contrast_ratio(light_ink, surface) {
        return preferred;
    }
    if contrast_ratio(dark_ink, surface) >= contrast_ratio(light_ink, surface) { dark_ink } else { light_ink }
}

impl PromptSettings {
    /// The text color on `m`'s segment and the segment's background, in
    /// Classic and Segments/Rainbow ("" stands for the terminal's background).
    pub fn segment_colors(&self, m: &Module) -> Option<(String, String)> {
        if !self.style.has_segments() {
            return None;
        }
        let look = self.look(m);
        let style = &look.style;
        if style.inverted {
            Some((style.bg.clone().unwrap_or_default(), style.fg.clone().unwrap_or_default()))
        } else {
            Some((style.fg.clone().unwrap_or_default(), style.bg.clone().unwrap_or_default()))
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

    /// Sync theme-derived prompt colors to `theme` when `colors.follow_theme`
    /// is enabled. Returns `true` if any field changed.
    ///
    /// - [`SegmentPalette::Accent`]: updates accent, tonal surfaces, text,
    ///   separator, and prompt character color.
    /// - `Lean` with accent-tinted presets (`Pure` / `Minimal`) or hex accent
    ///   colors: updates the directory and prompt character accent color.
    /// - `Classic` with hue palettes: updates the bar and separator via [`fit_bar`].
    /// - `Rich` (`Starship`) and `Rainbow` with ANSI hue palettes already
    ///   follow the terminal's ANSI palette dynamically, so nothing changes.
    pub fn sync_to_theme(&mut self, theme: &ThemeColors) -> bool {
        if !self.colors.follow_theme {
            return false;
        }
        let before = self.clone();
        if self.style.has_segments() && self.colors.palette == SegmentPalette::Accent {
            let fitted = fit_accent(theme);
            let bar_color = resolve(&fitted.segment, theme).unwrap_or(theme.background);
            self.colors.accent = if self.style == PromptStyle::Classic { accent_on_surface(theme, bar_color) } else { fitted.accent };
            self.colors.accent_text = fitted.accent_text;
            self.colors.segment = fitted.segment;
            self.colors.surface = fitted.surface;
            self.colors.segment_text = fitted.segment_text;
            self.colors.separator = fitted.separator;
            self.character.success_color = accent_on_bg(theme);
        } else if self.style == PromptStyle::Lean {
            let accent_tinted = matches!(super::Preset::of(self), Some(super::Preset::Pure | super::Preset::Minimal))
                || self.modules.get("directory").and_then(|c| c.color.as_deref()).is_some_and(|c| c.starts_with('#'))
                || self.character.success_color.starts_with('#');
            if accent_tinted {
                let accent = accent_on_bg(theme);
                self.edit_module("directory", |m| m.color = Some(accent.clone()));
                self.character.success_color = accent;
            }
        } else if self.style == PromptStyle::Classic {
            (self.colors.segment, self.colors.separator) = fit_bar(self, theme);
            self.colors.segment_text = String::new();
        }
        *self != before
    }

    /// Fit the prompt's colors to `theme` and enable `colors.follow_theme`:
    /// - For [`SegmentPalette::Accent`], updates the accent, tonal surfaces,
    ///   text, separator and prompt character.
    /// - For `Classic` with hue palettes, fits the bar and separator ([`fit_bar`]).
    /// - For `Rainbow` with hue palettes, resets segment text to the terminal's
    ///   background (`inverted`).
    pub fn fit_to_theme(&mut self, theme: &ThemeColors) {
        self.colors.follow_theme = true;
        self.sync_to_theme(theme);
        if self.style == PromptStyle::Rainbow && self.colors.palette != SegmentPalette::Accent {
            self.colors.segment_text = String::new();
        }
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
