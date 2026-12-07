//! Finished prompts to start from: a style with its symbols, modules,
//! order, colors and layout. Picking one fills the normal prompt settings
//! ([`Preset::apply`]), which all stay editable; nothing remembers which
//! preset it was, so there's no second way to draw a prompt.

use super::{
    Connection, Edge, Frame, ModuleSet, PromptSettings, PromptStyle, Separator, Side, Symbols, TimeFormat, fit_bar, palette::SegmentPalette,
};
use crate::theme::ThemeColors;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Preset {
    /// Starship's own look (goatty's default).
    Starship,
    /// One line of plain colored text: directory, git, duration.
    Minimal,
    /// Two lines in the spirit of sindresorhus/pure: blue path, gray
    /// branch, a purple prompt character on its own line.
    Pure,
    /// A p10k-style bar on a theme-matched background, with a frame.
    Powerline,
    /// Every segment on its own theme color.
    Rainbow,
    /// Round pills in the theme's bright colors.
    Pastel,
    /// Starship's look with words instead of icons: any font.
    PlainText,
}

impl Preset {
    pub const ALL: [Self; 7] = [Self::Starship, Self::Minimal, Self::Pure, Self::Powerline, Self::Rainbow, Self::Pastel, Self::PlainText];

    pub fn label(self) -> &'static str {
        match self {
            Self::Starship => "Starship",
            Self::Minimal => "Minimal",
            Self::Pure => "Pure",
            Self::Powerline => "Powerline",
            Self::Rainbow => "Rainbow",
            Self::Pastel => "Pastel",
            Self::PlainText => "Plain text",
        }
    }

    /// Needs a Nerd Font outside goatty (goatty draws the glyphs itself).
    pub fn nerd_font(self) -> bool {
        matches!(self, Self::Starship | Self::Powerline | Self::Rainbow | Self::Pastel)
    }

    /// The settings this preset makes from `from`: everything about the
    /// look is replaced, while what isn't (path replacements, the
    /// transient prompt, icons in other terminals) stays. With a `theme`,
    /// a bar's color is fitted to it ([`fit_bar`]).
    pub fn apply(self, from: &PromptSettings, theme: Option<&ThemeColors>) -> PromptSettings {
        let mut p = PromptSettings { transient: from.transient, icons_elsewhere: from.icons_elsewhere, ..PromptSettings::default() };
        p.directory.substitutions = from.directory.substitutions.clone();
        let on = |p: &mut PromptSettings, id: &str| p.edit_module(id, |c| c.enabled = Some(true));
        let color = |p: &mut PromptSettings, id: &str, c: &str| p.edit_module(id, |m| m.color = Some(c.to_owned()));
        match self {
            Self::Starship => {}
            Self::Minimal => {
                (p.style, p.symbols, p.show, p.two_line) = (PromptStyle::Lean, Symbols::None, ModuleSet::Essential, false);
            }
            Self::Pure => {
                (p.style, p.symbols, p.show, p.newline_before) = (PromptStyle::Lean, Symbols::None, ModuleSet::Essential, true);
                color(&mut p, "directory", "blue");
                color(&mut p, "git_branch", "bright-black");
                color(&mut p, "git_state", "bright-black");
                color(&mut p, "git_status", "cyan");
                p.character.success_color = "purple".into();
            }
            Self::Powerline => {
                p.style = PromptStyle::Classic;
                (p.frame, p.connection) = (Frame::Left, Connection::Dotted);
                (p.separator, p.heads, p.tails) = (Separator::Angled, Edge::Sharp, Edge::Flat);
                p.directory.repo_root = true;
                on(&mut p, "os");
                on(&mut p, "time");
            }
            Self::Rainbow => {
                (p.style, p.two_line) = (PromptStyle::Rainbow, false);
                (p.heads, p.tails) = (Edge::Sharp, Edge::Flat);
                on(&mut p, "os");
                on(&mut p, "time");
            }
            Self::Pastel => {
                (p.style, p.two_line) = (PromptStyle::Rainbow, false);
                (p.heads, p.tails) = (Edge::Round, Edge::Round);
                p.colors.palette = SegmentPalette::Bright;
                on(&mut p, "os");
                on(&mut p, "time");
                p.time_format = TimeFormat::Hours12;
            }
            Self::PlainText => p.symbols = Symbols::Text,
        }
        debug_assert!(p.module_side(super::module("time").expect("time")) == Side::Right);
        if let Some(t) = theme.filter(|_| p.style == PromptStyle::Classic) {
            (p.colors.segment, p.colors.separator) = fit_bar(&p, t);
        }
        p
    }

    /// Whether `p` is this preset untouched (a bar fitted to any theme counts).
    pub fn matches(self, p: &PromptSettings) -> bool {
        let mut made = self.apply(p, None);
        if made.style == PromptStyle::Classic {
            made.colors.segment.clone_from(&p.colors.segment);
            made.colors.separator.clone_from(&p.colors.separator);
        }
        made == *p
    }

    /// The preset `p` is, if it's one untouched.
    pub fn of(p: &PromptSettings) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.matches(p))
    }
}
