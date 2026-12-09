//! Finished prompts to start from, split into two orthogonal preset groups:
//!
//! - [`Preset`] (Look): style, palette, segment shapes, separators, symbols,
//!   line layout and colors — preserving what modules are shown and which side
//!   they sit on.
//! - [`ContentPreset`] (Content): which modules are on and where they go (all
//!   on the left, split left/right, full dashboard with OS & clock, or minimal
//!   essentials) — preserving the visual look.
//!
//! Picking either fills the normal prompt settings ([`Preset::apply`],
//! [`ContentPreset::apply`]), which all stay editable; nothing remembers which
//! preset was picked, so there's no second way to draw a prompt.

use super::{
    Category, Connection, Edge, Frame, MODULES, ModuleSet, PromptSettings, PromptStyle, SegmentPalette, Separator, Side, Symbols,
    accent_on_bg,
};
use crate::theme::ThemeColors;

/// Visual look presets: mix and match freely with any [`ContentPreset`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Preset {
    /// Signature goatty look: accent hero directory flowing seamlessly into
    /// stepped tonal powerline segments, rounded start, accent prompt arrow.
    Goatty,
    /// Separated rounded capsules in the theme's accent and tonal surfaces.
    Pills,
    /// Architectural diagonal-cut interlocking segments in theme accent + tones.
    Slanted,
    /// One unified rounded tonal bar with subtle hairline dividers and an
    /// accent directory.
    Bar,
    /// Starship's own rich text look (goatty's default).
    Starship,
    /// Airy two-line text prompt in the spirit of sindresorhus/pure, tinted
    /// with the theme's accent color.
    Pure,
    /// Compact one-line text prompt with theme accent path and prompt arrow.
    Minimal,
    /// Seamless interlocking multi-hue powerline in the theme's ANSI palette.
    Rainbow,
}

impl Preset {
    pub const ALL: [Self; 8] =
        [Self::Goatty, Self::Pills, Self::Slanted, Self::Bar, Self::Starship, Self::Pure, Self::Minimal, Self::Rainbow];

    pub fn label(self) -> &'static str {
        match self {
            Self::Goatty => "Goatty",
            Self::Pills => "Pills",
            Self::Slanted => "Slanted",
            Self::Bar => "Bar",
            Self::Starship => "Starship",
            Self::Pure => "Pure",
            Self::Minimal => "Minimal",
            Self::Rainbow => "Rainbow",
        }
    }

    /// Short description of this look.
    pub fn description(self) -> &'static str {
        match self {
            Self::Goatty => "Accent powerline on tonal surfaces",
            Self::Pills => "Rounded accent & tonal capsules",
            Self::Slanted => "Diagonal interlocking segments",
            Self::Bar => "Single rounded tonal pill bar",
            Self::Starship => "Starship's classic colored text",
            Self::Pure => "Airy two-line accent minimalist",
            Self::Minimal => "Compact single-line text",
            Self::Rainbow => "Interlocking theme-hue powerline",
        }
    }

    /// Needs a Nerd Font outside goatty (goatty draws the glyphs itself).
    pub fn nerd_font(self) -> bool {
        !matches!(self, Self::Pure | Self::Minimal)
    }

    /// Apply this look onto `from`: replaces the visual style, colors, shapes,
    /// symbols and line layout while preserving content choices (which modules
    /// are on, which side they sit on, module order, duration threshold, clock
    /// format, path settings, transient prompt and `icons_elsewhere`).
    pub fn apply(self, from: &PromptSettings, theme: Option<&ThemeColors>) -> PromptSettings {
        let mut p = PromptSettings {
            show: from.show,
            transient: from.transient,
            duration_threshold_ms: from.duration_threshold_ms,
            directory: from.directory.clone(),
            order: from.order.clone(),
            time_format: from.time_format,
            icons_elsewhere: from.icons_elsewhere,
            ..PromptSettings::default()
        };
        p.directory.repo_root = false;
        // Preserve per-module enabled/side (content); reset per-module color/symbol (look).
        for (id, cfg) in &from.modules {
            if cfg.enabled.is_some() || cfg.side.is_some() {
                p.edit_module(id, |c| {
                    c.enabled = cfg.enabled;
                    c.side = cfg.side;
                });
            }
        }
        let color = |p: &mut PromptSettings, id: &str, c: &str| p.edit_module(id, |m| m.color = Some(c.to_owned()));
        let accent_text_fg = theme.map(accent_on_bg);
        match self {
            Self::Goatty => {
                p.style = PromptStyle::Rainbow;
                p.colors.palette = SegmentPalette::Accent;
                (p.tails, p.heads) = (Edge::Round, Edge::Sharp);
                p.directory.repo_root = true;
                p.character.success_color = accent_text_fg.clone().unwrap_or_else(|| p.colors.accent.clone());
            }
            Self::Pills => {
                p.style = PromptStyle::Rainbow;
                p.colors.palette = SegmentPalette::Accent;
                (p.tails, p.heads) = (Edge::Round, Edge::Round);
                p.directory.repo_root = true;
                p.character.success_color = accent_text_fg.clone().unwrap_or_else(|| p.colors.accent.clone());
            }
            Self::Slanted => {
                p.style = PromptStyle::Rainbow;
                p.colors.palette = SegmentPalette::Accent;
                (p.tails, p.heads) = (Edge::Flat, Edge::Slanted);
                p.directory.repo_root = true;
                p.character.success_color = accent_text_fg.clone().unwrap_or_else(|| p.colors.accent.clone());
            }
            Self::Bar => {
                p.style = PromptStyle::Classic;
                p.colors.palette = SegmentPalette::Accent;
                (p.tails, p.heads, p.separator) = (Edge::Round, Edge::Round, Separator::Vertical);
                p.directory.repo_root = true;
                p.character.success_color = accent_text_fg.clone().unwrap_or_else(|| p.colors.accent.clone());
            }
            Self::Starship => {}
            Self::Pure => {
                (p.style, p.symbols, p.two_line, p.newline_before) = (PromptStyle::Lean, Symbols::None, true, true);
                let accent = accent_text_fg.as_deref().unwrap_or("blue");
                color(&mut p, "directory", accent);
                color(&mut p, "git_branch", "bright-black");
                color(&mut p, "git_state", "bright-black");
                color(&mut p, "git_status", "cyan");
                p.character.success_color = accent_text_fg.unwrap_or_else(|| "purple".into());
            }
            Self::Minimal => {
                (p.style, p.symbols, p.two_line, p.newline_before) = (PromptStyle::Lean, Symbols::None, false, false);
                if let Some(accent) = accent_text_fg {
                    color(&mut p, "directory", &accent);
                    p.character.success_color = accent;
                }
            }
            Self::Rainbow => {
                p.style = PromptStyle::Rainbow;
                p.colors.palette = SegmentPalette::Normal;
                (p.tails, p.heads) = (Edge::Round, Edge::Sharp);
                p.directory.repo_root = true;
            }
        }
        if let Some(t) = theme
            && p.colors.palette == SegmentPalette::Accent
        {
            p.fit_to_theme(t);
            p.character.success_color = accent_on_bg(t);
        }
        debug_assert!(p.frame == Frame::None && p.connection == Connection::None);
        p
    }

    /// Whether `p`'s visual look is this preset untouched (theme-fitted colors
    /// from any theme count, and content choices are independent).
    pub fn matches(self, p: &PromptSettings) -> bool {
        let mut made = self.apply(p, None);
        // Allow theme-fitted palette colors so switching terminal themes doesn't
        // unexpectedly un-select the active Look preset.
        made.colors.follow_theme = p.colors.follow_theme;
        if made.colors.palette == SegmentPalette::Accent {
            made.colors.accent.clone_from(&p.colors.accent);
            made.colors.accent_text.clone_from(&p.colors.accent_text);
            made.colors.segment.clone_from(&p.colors.segment);
            made.colors.surface.clone_from(&p.colors.surface);
            made.colors.segment_text.clone_from(&p.colors.segment_text);
            made.colors.separator.clone_from(&p.colors.separator);
            made.character.success_color.clone_from(&p.character.success_color);
        } else if matches!(self, Self::Pure | Self::Minimal) {
            if let Some(dir_color) = p.modules.get("directory").and_then(|c| c.color.clone()) {
                made.edit_module("directory", |m| m.color = Some(dir_color));
            }
            made.character.success_color.clone_from(&p.character.success_color);
        }
        made == *p
    }

    /// The look preset `p` matches, if untouched.
    pub fn of(p: &PromptSettings) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.matches(p))
    }
}

/// Content & placement presets: which modules are shown and whether they sit
/// on the left or right. Orthogonal to [`Preset`] (Look).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentPreset {
    /// Starship's default: all relevant modules flow on the left.
    AllLeft,
    /// Path and git on the left; runtimes, venv, cloud and duration on the right.
    Split,
    /// OS icon, path and git on the left; runtimes, venv, exit status and clock on the right.
    Full,
    /// Essentials only: directory, git and command duration on the left.
    Minimal,
}

impl ContentPreset {
    pub const ALL: [Self; 4] = [Self::AllLeft, Self::Split, Self::Full, Self::Minimal];

    pub fn label(self) -> &'static str {
        match self {
            Self::AllLeft => "All left",
            Self::Split => "Split",
            Self::Full => "Full",
            Self::Minimal => "Minimal",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::AllLeft => "Path, git, tools and duration on the left",
            Self::Split => "Path & git left · tools, venv & duration right",
            Self::Full => "OS, path & git left · tools, status & clock right",
            Self::Minimal => "Just path, git and command duration",
        }
    }

    /// Whether `m` belongs on the right side in the split layouts ([`Split`] and [`Full`]).
    fn is_right_category(category: Category) -> bool {
        matches!(category, Category::Languages | Category::Environment | Category::Build | Category::Cloud | Category::Status)
    }

    /// Apply this content layout onto `from`: sets which modules are on, which
    /// side they sit on, and resets module order, while keeping every visual
    /// setting (style, colors, shapes, symbols, frame, directory, character).
    pub fn apply(self, from: &PromptSettings) -> PromptSettings {
        let mut p = from.clone();
        p.order.clear();
        if p.duration_threshold_ms == 0 {
            p.duration_threshold_ms = PromptSettings::default().duration_threshold_ms;
        }
        // Clear per-module enabled & side overrides while keeping per-module color & symbol.
        let ids: Vec<String> = p.modules.keys().cloned().collect();
        for id in ids {
            p.edit_module(&id, |c| {
                c.enabled = None;
                c.side = None;
            });
        }
        match self {
            Self::AllLeft => {
                p.show = ModuleSet::All;
            }
            Self::Minimal => {
                p.show = ModuleSet::Essential;
            }
            Self::Split => {
                p.show = ModuleSet::All;
                for m in MODULES {
                    if Self::is_right_category(m.category) && p.module_on(m) {
                        p.set_module_side(m, Side::Right);
                    }
                }
            }
            Self::Full => {
                p.show = ModuleSet::All;
                p.edit_module("os", |c| c.enabled = Some(true));
                p.edit_module("status", |c| c.enabled = Some(true));
                p.edit_module("time", |c| c.enabled = Some(true));
                for m in MODULES {
                    if Self::is_right_category(m.category) && p.module_on(m) {
                        p.set_module_side(m, Side::Right);
                    }
                }
            }
        }
        p
    }

    /// Whether `p`'s content and placement match this preset untouched.
    pub fn matches(self, p: &PromptSettings) -> bool {
        let mut made = self.apply(p);
        // Duration threshold (as long as it's on) doesn't break the preset match.
        if p.duration_threshold_ms > 0 {
            made.duration_threshold_ms = p.duration_threshold_ms;
        }
        made == *p
    }

    /// The content preset `p` matches, if untouched.
    pub fn of(p: &PromptSettings) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.matches(p))
    }
}
