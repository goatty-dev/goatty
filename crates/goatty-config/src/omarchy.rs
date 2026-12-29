//! The desktop's theme on [Omarchy](https://omarchy.org), as a goatty theme.
//!
//! Omarchy keeps the theme in use in one place and replaces it on every
//! switch, so the theme `omarchy` always has the desktop's current colors.
//! goatty only reads it: no hook and no template in the user's Omarchy
//! config.
//!
//! The colors are the ones Omarchy gives its own terminals (its
//! `cmd/omarchy-theme/color.go` and `default/themed/ghostty.conf.tpl`), from
//! `colors.toml`, which every theme has once it's in use. A theme made of a
//! `theme.toml` or an old `alacritty.toml` gets one from Omarchy.

use std::path::{Path, PathBuf};

use crate::store::Issue;
use crate::theme::{Color, ThemeColors};
use crate::themes::ThemeEntry;

/// Id of the theme that follows Omarchy.
pub const OMARCHY_THEME: &str = "omarchy";

/// Where Omarchy keeps the current theme, below the home directory: since
/// version 4, then before it. Omarchy doesn't look at `$XDG_STATE_HOME` or
/// `$XDG_CONFIG_HOME` for these.
const CURRENT: [(&str, Version); 2] = [(".local/state/omarchy/current", Version::V4), (".config/omarchy/current", Version::V3)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Version {
    /// `colors.toml` names the colors; the terminals' black, white and
    /// cursor are the background and foregrounds.
    V4,
    /// `colors.toml` has `color0`–`color15` and `cursor`, used as they are.
    V3,
}

/// The home directory to look in: only Linux has Omarchy.
pub(crate) fn home() -> Option<PathBuf> {
    if cfg!(target_os = "linux") { crate::home_dir_for(false, &|k| std::env::var(k).ok()) } else { None }
}

/// What tells that the theme changed. The name's file too: Omarchy writes it
/// on every switch, also between two themes whose `colors.toml` have the same
/// size and time.
pub(crate) fn watched(home: &Path) -> impl Iterator<Item = PathBuf> {
    CURRENT.into_iter().flat_map(move |(dir, _)| [home.join(dir).join("theme/colors.toml"), home.join(dir).join("theme.name")])
}

/// Omarchy is set up in `home`, whether or not its theme can be read.
pub(crate) fn installed(home: &Path) -> bool {
    CURRENT.iter().any(|(dir, _)| home.join(dir).is_dir())
}

/// The theme in use in `home`; `None` without Omarchy.
pub(crate) fn load(home: &Path) -> Option<Result<ThemeEntry, Issue>> {
    CURRENT.iter().find_map(|&(dir, version)| {
        let path = home.join(dir).join("theme/colors.toml");
        let colors = match std::fs::read_to_string(&path) {
            Ok(text) => parse(&text, version),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => Err(e.to_string()),
        };
        Some(match colors {
            Ok(colors) => Ok(ThemeEntry { id: OMARCHY_THEME.into(), name: "Omarchy".into(), colors, user: false, based_on: None }),
            Err(e) => Err(Issue::new(path.display().to_string(), format!("can't use Omarchy's theme ({e})"))),
        })
    })
}

/// `key = "#rrggbb"` lines, read as loosely as Omarchy reads them: a file it
/// accepts needn't be valid TOML.
fn parse(text: &str, version: Version) -> Result<ThemeColors, String> {
    let keys: Vec<(String, Color)> = text
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            let value = match value.split_once(['"', '\'']) {
                Some((_, quoted)) => quoted.split(['"', '\'']).next()?,
                None => value,
            };
            Some((key.replace(['"', '\'', ' ', '\t'], ""), Color::parse(value.trim())?))
        })
        .collect();
    // The last of several, as in Omarchy.
    let get = |key: &str| keys.iter().rev().find(|(k, _)| k == key).map(|&(_, c)| c);
    let first = |names: &[&str]| names.iter().find_map(|n| get(n));
    let need = |names: &[&str]| first(names).ok_or_else(|| format!("no color {:?}", names[0]));

    let background = need(&["background", "bg", "color0"])?;
    let foreground = need(&["foreground", "fg", "color7"])?;
    let bright_foreground = first(&["bright_foreground", "bright_fg", "color15"]).unwrap_or(foreground);
    let muted = first(&["muted", "color8", "dark_foreground", "dark_fg"]).unwrap_or(foreground);
    let normal = [
        need(&["red", "color1"])?,
        need(&["green", "color2"])?,
        need(&["yellow", "color3"])?,
        need(&["blue", "color4"])?,
        need(&["magenta", "color5", "purple"])?,
        need(&["cyan", "color6"])?,
    ];
    let bright = [
        first(&["bright_red", "color9"]),
        first(&["bright_green", "color10"]),
        first(&["bright_yellow", "color11"]),
        first(&["bright_blue", "color12"]),
        first(&["bright_magenta", "color13", "bright_purple"]),
        first(&["bright_cyan", "color14"]),
    ];

    let mut ansi = [background; 16];
    ansi[7] = foreground;
    ansi[8] = muted;
    ansi[15] = bright_foreground;
    for (i, (normal, bright)) in normal.into_iter().zip(bright).enumerate() {
        ansi[i + 1] = normal;
        ansi[i + 9] = bright.unwrap_or_else(|| lighter(normal));
    }
    let mut cursor = bright_foreground;
    if version == Version::V3 {
        ansi[0] = get("color0").unwrap_or(ansi[0]);
        ansi[7] = get("color7").unwrap_or(ansi[7]);
        cursor = get("cursor").unwrap_or(cursor);
    }
    Ok(ThemeColors {
        ansi,
        foreground,
        background,
        cursor,
        selection_foreground: get("selection_foreground").unwrap_or(bright_foreground),
        selection_background: first(&["selection_background", "selection", "color8"]).unwrap_or(background),
        accent: get("accent"),
    })
}

/// A fifth of the way to white: Omarchy's bright color for a theme without one.
fn lighter(c: Color) -> Color {
    let (r, g, b) = c.rgb();
    let mix = |v: u8| (u32::from(v) * 80 + 255 * 20 + 50) / 100;
    Color(mix(r) << 16 | mix(g) << 8 | mix(b))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Omarchy 4's Tokyo Night, without the keys no terminal uses.
    pub(crate) const V4: &str = r##"mode = "dark"

accent = "#7aa2f7"
selection = "#292e42"
muted = "#414868"

background = "#1a1b26"
dark_background = "#13141c"

foreground = "#a9b1d6"
dark_foreground = "#565f89"
bright_foreground = "#c0caf5"

red = "#f7768e"
yellow = "#e0af68"
orange = "#eb927b"
green = "#9ece6a"
cyan = "#449dab"
blue = "#7aa2f7"
magenta = "#ad8ee6"

bright_red = "#ff7a93"
bright_yellow = "#ff9e64"
bright_green = "#b9f27c"
bright_cyan = "#0db9d7"
bright_blue = "#7da6ff"
bright_magenta = "#bb9af7"
"##;

    /// Omarchy 3's Tokyo Night.
    const V3: &str = r##"accent = "#7aa2f7"
cursor = "#c0caf6"
foreground = "#a9b1d6"
background = "#1a1b26"
selection_foreground = "#c0caf5"
selection_background = "#7aa2f7"

color0 = "#32344a"
color1 = "#f7768e"
color2 = "#9ece6a"
color3 = "#e0af68"
color4 = "#7aa2f7"
color5 = "#ad8ee6"
color6 = "#449dab"
color7 = "#787c99"
color8 = "#444b6a"
color9 = "#ff7a93"
color10 = "#b9f27c"
color11 = "#ff9e64"
color12 = "#7da6ff"
color13 = "#bb9af7"
color14 = "#0db9d7"
color15 = "#acb0d0"
"##;

    #[test]
    fn version_4_colors_are_those_of_its_terminals() {
        let c = parse(V4, Version::V4).unwrap();
        assert_eq!(
            c.ansi.map(|c| c.0),
            [
                0x1a1b26, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xad8ee6, 0x449dab, 0xa9b1d6, //
                0x414868, 0xff7a93, 0xb9f27c, 0xff9e64, 0x7da6ff, 0xbb9af7, 0x0db9d7, 0xc0caf5,
            ]
        );
        assert_eq!((c.background, c.foreground, c.cursor), (Color(0x1a1b26), Color(0xa9b1d6), Color(0xc0caf5)));
        assert_eq!((c.selection_background, c.selection_foreground), (Color(0x292e42), Color(0xc0caf5)));
        assert_eq!(c.accent, Some(Color(0x7aa2f7)));
    }

    #[test]
    fn version_3_colors_are_used_as_they_are() {
        let c = parse(V3, Version::V3).unwrap();
        assert_eq!((c.ansi[0], c.ansi[7], c.ansi[8], c.ansi[15]), (Color(0x32344a), Color(0x787c99), Color(0x444b6a), Color(0xacb0d0)));
        assert_eq!((c.ansi[1], c.ansi[14]), (Color(0xf7768e), Color(0x0db9d7)));
        assert_eq!((c.cursor, c.selection_background), (Color(0xc0caf6), Color(0x7aa2f7)));

        // A theme made for version 3 on version 4: its terminals' rules win.
        let c = parse(V3, Version::V4).unwrap();
        assert_eq!((c.ansi[0], c.ansi[7], c.cursor), (Color(0x1a1b26), Color(0xa9b1d6), Color(0xacb0d0)));
    }

    #[test]
    fn a_short_palette_is_filled_in_and_a_useless_one_refused() {
        let short = "bg = '#000000' # comment\nfg=\"#ffffff\"\nred = \"#ff0000\"\ngreen = \"#00ff00\"\nyellow = \"#ffff00\"\n\
                     blue = \"#0000ff\"\npurple = \"#ff00ff\"\ncyan = \"#00ffff\"\nnot a line\n";
        let c = parse(short, Version::V4).unwrap();
        assert_eq!((c.background, c.ansi[5], c.ansi[15]), (Color(0), Color(0xff00ff), Color(0xffffff)));
        assert_eq!((c.ansi[9], c.ansi[12]), (Color(0xff3333), Color(0x3333ff)), "a fifth lighter");
        assert_eq!(c.accent, None);
        assert_eq!(parse("background = \"#000000\"", Version::V4), Err("no color \"foreground\"".into()));
    }
}
