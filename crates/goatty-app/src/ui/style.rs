//! UI colors derived from the active terminal theme, so goatty's windows
//! match whatever theme the user picked, plus the type scale, radii and
//! spacing every goatty window shares.
//!
//! The colors follow Material 3's tonal surfaces: one background, then
//! containers a little closer to the foreground (cards, controls), an
//! accent for what's selected or primary, and a soft accent container for
//! selected-but-quiet things (the sidebar's current page, chips).

use goatty_config::{Color, ThemeColors};
use gpui::{App, BoxShadow, Hsla, point, px, rgb};

use crate::settings::AppSettings;

/// Type scale (px). Hierarchy comes from size *and* weight: a section
/// heading is never smaller than the labels under it.
pub mod text {
    /// Page title.
    pub const TITLE: f32 = 24.0;
    /// A section heading above a group, a dialog's title.
    pub const HEADING: f32 = 15.0;
    /// Row labels, body text, inputs.
    pub const BODY: f32 = 14.0;
    /// Buttons, segmented controls, menu items.
    pub const LABEL: f32 = 13.0;
    /// Descriptions under labels, notes.
    pub const SMALL: f32 = 12.5;
    /// Badges, keycaps, captions.
    pub const CAPTION: f32 = 11.5;
    /// A dialog's title: above the section headings in it, below a page title.
    pub const DIALOG: f32 = 19.0;
}

/// Corner radii (px), at the default roundness. Everything goatty rounds
/// goes through [`of`](radius::of) (or [`pill`](radius::pill)), which
/// scales by `window.roundness` (#471): 0 draws every corner square.
pub mod radius {
    use std::sync::atomic::{AtomicU32, Ordering};

    // Floating surfaces: one radius per `Elevation` level, growing with it
    // (`Elevation::radius`). Pills (floating bars, chips) stay pills.
    /// Dialogs.
    pub const DIALOG: f32 = 24.0;
    /// Notifications.
    pub const TOAST: f32 = 16.0;
    /// The command palette, pickers, floating bars.
    pub const POPOVER: f32 = 14.0;
    /// Tooltips, context menus, dropdowns, hint chips.
    pub const MENU: f32 = 10.0;
    /// A tone's icon badge (a notification's, a dialog's).
    pub const BADGE: f32 = 10.0;
    /// Cards / groups.
    pub const CARD: f32 = 14.0;
    /// Inputs, menus, list items.
    pub const CONTROL: f32 = 10.0;
    /// Keycaps, swatches, small chips.
    pub const SMALL: f32 = 6.0;
    /// A pill's radius below the default roundness: half the height of the
    /// tallest pills (switches, segmented controls, buttons), so they keep
    /// their shape until the roundness drops under 100 %.
    const PILL: f32 = 14.0;

    /// The roundness as an `f32`'s bits (1.0 by default). Mirrored from
    /// `AppSettings` (which every render reads anyway) so the hundreds of
    /// places that draw a corner don't each need the `App`.
    static SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);

    /// Set the roundness: `window.roundness / 100`.
    pub fn set_scale(scale: f32) {
        SCALE.store(scale.max(0.0).to_bits(), Ordering::Relaxed);
    }

    pub fn scale() -> f32 {
        f32::from_bits(SCALE.load(Ordering::Relaxed))
    }

    /// `base` (a radius at the default roundness) at the current roundness.
    pub fn of(base: f32) -> f32 {
        (base * scale()).max(0.0)
    }

    /// A fully round end (switches, chips, dots): a pill at the default
    /// roundness and above, flatter below it.
    pub fn pill() -> f32 {
        let s = scale();
        if s >= 1.0 { 9999.0 } else { PILL * s }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn scales_radii_and_pills() {
            set_scale(1.0);
            assert_eq!(of(CARD), CARD);
            assert_eq!(pill(), 9999.0);
            set_scale(0.0);
            assert_eq!(of(CARD), 0.0);
            assert_eq!(pill(), 0.0);
            set_scale(0.5);
            assert_eq!(of(CONTROL), 5.0);
            assert_eq!(pill(), 7.0);
            set_scale(2.0);
            assert_eq!(of(SMALL), 12.0);
            assert_eq!(pill(), 9999.0);
            set_scale(1.0);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Ui {
    pub dark: bool,
    /// Window background (the page under the cards).
    pub bg: Hsla,
    /// The settings sidebar, dialogs' footers.
    pub sidebar: Hsla,
    /// Cards / preference groups.
    pub card: Hsla,
    /// Generic raised surface (popovers use `menu`).
    pub surface: Hsla,
    pub surface_hover: Hsla,
    /// Filled controls on a card: segmented track, steppers, tonal buttons.
    pub field: Hsla,
    pub field_hover: Hsla,
    pub input_bg: Hsla,
    /// Popover menus and tooltips.
    pub menu: Hsla,
    /// Lines inside a card (between rows).
    pub divider: Hsla,
    /// Outlines (inputs, unselected controls).
    pub border: Hsla,
    pub text: Hsla,
    /// Secondary text: descriptions.
    pub muted: Hsla,
    /// Tertiary text: placeholders, captions, disabled.
    pub faint: Hsla,
    pub accent: Hsla,
    /// Text on an accent background.
    pub on_accent: Hsla,
    /// A quiet accent container (selected nav item, chips).
    pub accent_soft: Hsla,
    /// Accent-colored text that reads on `bg` and `accent_soft`.
    pub accent_text: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    /// Behind dialogs.
    pub scrim: Hsla,
    /// The command palette and pickers (menus and tooltips use `menu`).
    pub popover: Hsla,
    /// Notifications.
    pub toast: Hsla,
    /// Dialogs.
    pub dialog: Hsla,
    /// A dialog's action bar: a step below the dialog, so the actions read
    /// as their own zone without a rule. Only dialogs use it.
    pub action_bar: Hsla,
    /// Recessed areas: a well inside a raised surface (a dialog body's
    /// preview or option row) and the hint band at the bottom of a popover.
    /// Visibly darker than both the popover and a dialog's action bar.
    pub inset: Hsla,
    tones: [ToneColors; 5],
}

/// A color role for status: badges, banners, notifications, dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
}

impl Tone {
    /// The tone as text on goatty's surfaces (readable at small sizes).
    pub fn color(self, ui: Ui) -> Hsla {
        ui.tone(self).text
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// One tone's colors. Containers are translucent so they sit on any
/// surface (a card, a notification, a dialog) and keep its character.
#[derive(Debug, Clone, Copy)]
pub struct ToneColors {
    /// The tone itself: filled buttons, the dot of a status.
    pub solid: Hsla,
    /// Text and icons on `solid`.
    pub on_solid: Hsla,
    /// The tone as text: at least 4.5:1 (WCAG AA for small text) on the
    /// page, cards and raised surfaces, also inside `container`.
    pub text: Hsla,
    /// The tone as an icon or a large glyph: at least 3:1 on the same
    /// surfaces, so it stays closer to the theme's own color than `text`.
    pub icon: Hsla,
    /// A soft fill: icon badges, tonal buttons.
    pub container: Hsla,
    /// `container` under the pointer.
    pub container_hover: Hsla,
    /// A faint wash of the tone, for a surface's tinted edge (a
    /// notification's leading side, a dialog's header).
    pub wash: Hsla,
}

/// How far a surface floats above what's under it. Higher surfaces get a
/// lighter tone in dark themes (shadows barely show on dark backgrounds:
/// `Menu` < `Popover` < `Toast` < `Dialog`, tested), a longer, softer
/// shadow and a larger radius; every level has a hairline contact edge
/// drawn as a shadow, so no surface needs an outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elevation {
    /// Tooltips, context menus, dropdowns.
    Menu,
    /// The command palette, pickers, floating bars.
    Popover,
    /// Notifications.
    Toast,
    /// Dialogs over a scrim.
    Dialog,
}

impl Elevation {
    /// The surface color at this level.
    pub fn surface(self, ui: Ui) -> Hsla {
        match self {
            Elevation::Menu => ui.menu,
            Elevation::Popover => ui.popover,
            Elevation::Toast => ui.toast,
            Elevation::Dialog => ui.dialog,
        }
    }

    /// The corner radius at this level, at the current roundness.
    pub fn radius(self) -> f32 {
        radius::of(match self {
            Elevation::Menu => radius::MENU,
            Elevation::Popover => radius::POPOVER,
            Elevation::Toast => radius::TOAST,
            Elevation::Dialog => radius::DIALOG,
        })
    }

    /// The shadows at this level: a contact edge, then a key and an ambient
    /// shadow growing with the level, plus (dark themes) a faint lit top
    /// edge inside.
    pub fn shadow(self, ui: Ui) -> Vec<BoxShadow> {
        let black = |a: f32| Hsla { h: 0., s: 0., l: 0., a };
        let sh = |a: f32, y: f32, blur: f32, spread: f32| BoxShadow {
            color: black(a),
            offset: point(px(0.), px(y)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: false,
        };
        // (key alpha, key y, key blur), (ambient alpha, ambient y, ambient blur)
        let (key, ambient) = match (self, ui.dark) {
            (Elevation::Menu, true) => ((0.32, 4., 10.), (0.28, 10., 24.)),
            (Elevation::Menu, false) => ((0.08, 2., 6.), (0.10, 8., 20.)),
            (Elevation::Popover, true) => ((0.34, 6., 14.), (0.34, 18., 40.)),
            (Elevation::Popover, false) => ((0.08, 3., 8.), (0.12, 14., 36.)),
            (Elevation::Toast, true) => ((0.36, 6., 14.), (0.38, 16., 36.)),
            (Elevation::Toast, false) => ((0.08, 3., 8.), (0.13, 12., 32.)),
            (Elevation::Dialog, true) => ((0.40, 10., 24.), (0.45, 28., 64.)),
            (Elevation::Dialog, false) => ((0.10, 6., 16.), (0.18, 24., 60.)),
        };
        let mut v = vec![
            // The contact edge: defines the shape against a background of
            // the same tone (a dark popover over a dark terminal, a white
            // menu over a white terminal: light surfaces all sit on `bg`,
            // so this edge is what an outline used to do).
            sh(if ui.dark { 0.5 } else { 0.11 }, 0., 0., 1.),
            sh(key.0, key.1, key.2, -2.),
            sh(ambient.0, ambient.1, ambient.2, -6.),
        ];
        if ui.dark {
            v.push(BoxShadow {
                color: Hsla { h: 0., s: 0., l: 1., a: 0.06 },
                offset: point(px(0.), px(1.)),
                blur_radius: px(0.),
                spread_radius: px(0.),
                inset: true,
            });
        }
        v
    }
}

/// `a` moved towards `b` by `t` (0..1), in RGB.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let (ar, ag, ab) = a.rgb();
    let (br, bg, bb) = b.rgb();
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u32;
    Color((m(ar, br) << 16) | (m(ag, bg) << 8) | m(ab, bb))
}

fn relative_luminance(c: Color) -> f32 {
    let linear = |channel: u8| {
        let v = channel as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = c.rgb();
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn contrast_ratio(a: Color, b: Color) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Derive `accent_text` from an explicit `accent` so it keeps readable contrast
/// against `page`, `card`, and `accent_soft` without changing `accent` itself.
fn derive_accent_text(accent: Color, fg: Color, page: Color, card: Color, accent_soft: Color, dark: bool) -> Color {
    const MIN_CONTRAST: f32 = 3.0;
    let min_contrast = |c: Color| contrast_ratio(c, page).min(contrast_ratio(c, card)).min(contrast_ratio(c, accent_soft));
    let readable = |c: Color| min_contrast(c) >= MIN_CONTRAST;
    let base_t = if dark { 0.15 } else { 0.12 };
    let target = if dark { if readable(fg) { fg } else { Color(0xffffff) } } else { Color(0) };
    let base = mix(accent, target, base_t);
    if readable(base) {
        return base;
    }
    for step in 1..=32 {
        let t = base_t + (1.0 - base_t) * (step as f32 / 32.0);
        let cand = mix(accent, target, t);
        if readable(cand) {
            return cand;
        }
    }
    let opposite = if dark { Color(0) } else { Color(0xffffff) };
    for step in 1..=32 {
        let cand = mix(accent, opposite, step as f32 / 32.0);
        if readable(cand) {
            return cand;
        }
    }
    if min_contrast(opposite) > min_contrast(target) { opposite } else { target }
}

/// Text contrast for small text (WCAG AA).
const TEXT_CONTRAST: f32 = 4.5;
/// Contrast for icons and large text (WCAG AA, non-text).
const ICON_CONTRAST: f32 = 3.0;

/// Black-ish or white, whichever reads better on `c` (a filled button).
fn on_color(c: Color) -> Color {
    let (dark, light) = (Color(0x101010), Color(0xffffff));
    if contrast_ratio(c, dark) >= contrast_ratio(c, light) { dark } else { light }
}

/// `c`, or the nearest color towards the text (or away from it) that keeps
/// `min` contrast against every color in `against`: a yellow warning on a
/// white card turns ochre, a dark red error on a black one turns brighter.
fn readable(c: Color, fg: Color, against: &[Color], dark: bool, min: f32) -> Color {
    let min_contrast = |x: Color| against.iter().map(|&b| contrast_ratio(x, b)).fold(f32::MAX, f32::min);
    if min_contrast(c) >= min {
        return c;
    }
    let toward = if dark { if min_contrast(fg) >= min { fg } else { Color(0xffffff) } } else { Color(0) };
    for target in [toward, if dark { Color(0) } else { Color(0xffffff) }] {
        for step in 1..=32 {
            let cand = mix(c, target, step as f32 / 32.0);
            if min_contrast(cand) >= min {
                return cand;
            }
        }
    }
    toward
}

pub fn h(c: Color) -> Hsla {
    rgb(c.0).into()
}

impl Ui {
    pub fn from_theme(c: &ThemeColors) -> Self {
        let (bg, fg) = (c.background, c.foreground);
        let dark = c.is_dark();
        let accent = c.accent();
        let tone = |t: f32| h(mix(bg, fg, t));
        // Light themes: the page sits a step darker and cards are the
        // theme's background, like Material's light surfaces.
        let (page, card) = if dark { (bg, mix(bg, fg, 0.055)) } else { (mix(bg, fg, 0.045), bg) };
        let card_c = card;
        let accent_soft_c = mix(page, accent, if dark { 0.2 } else { 0.16 });
        let accent_text = if c.accent.is_some() {
            derive_accent_text(accent, fg, page, card_c, accent_soft_c, dark)
        } else if dark {
            mix(accent, fg, 0.15)
        } else {
            mix(accent, Color(0), 0.12)
        };
        // Floating surfaces. Dark: one scale from `bg` towards `fg`, a
        // visible step per level, so higher reads lighter (the card is
        // 0.055). Light: all on the theme's background; shadows and the
        // contact edge carry the depth.
        let lift = |t: f32| if dark { mix(bg, fg, t) } else { card_c };
        let (menu_c, popover_c, toast_c, dialog_c) = (lift(0.08), lift(0.10), lift(0.12), lift(0.14));
        // A step below the dialog for its action bar; recessed wells and
        // popover bands further down, so they never match the bar.
        let action_bar = if dark { mix(bg, fg, 0.10) } else { mix(bg, fg, 0.035) };
        let inset = if dark { mix(bg, fg, 0.06) } else { mix(bg, fg, 0.065) };
        // Tone text must read on everything it's drawn on.
        let surfaces = [page, card_c, menu_c, popover_c, toast_c, dialog_c, action_bar, inset];
        let neutral = mix(bg, fg, 0.66);
        let tone_of = |solid: Color, text: Color| {
            let container_on = mix(toast_c, solid, if dark { 0.2 } else { 0.14 });
            let mut against = surfaces.to_vec();
            against.push(container_on);
            ToneColors {
                solid: h(solid),
                on_solid: h(on_color(solid)),
                text: h(readable(text, fg, &against, dark, TEXT_CONTRAST)),
                icon: h(readable(text, fg, &against, dark, ICON_CONTRAST)),
                container: h(solid).opacity(if dark { 0.2 } else { 0.14 }),
                container_hover: h(solid).opacity(if dark { 0.28 } else { 0.2 }),
                wash: h(solid).opacity(if dark { 0.13 } else { 0.09 }),
            }
        };
        let mut tones = [
            tone_of(neutral, neutral),
            tone_of(accent, accent_text),
            tone_of(c.ansi[2], c.ansi[2]),
            tone_of(c.ansi[3], c.ansi[3]),
            tone_of(c.ansi[1], c.ansi[1]),
        ];
        // Neutral: quiet fills from the surface tones, not a gray "color".
        tones[0].container = h(mix(card_c, fg, if dark { 0.07 } else { 0.06 }));
        tones[0].container_hover = h(mix(card_c, fg, if dark { 0.12 } else { 0.1 }));
        tones[0].wash = h(fg).opacity(0.0);
        tones[0].solid = h(mix(bg, fg, 0.8));
        tones[0].on_solid = h(bg);
        // Accent icons keep `accent_text`'s own derivation (tested per
        // theme); accent text is held to the text bar from there.
        tones[1].icon = h(accent_text);
        let mut against = surfaces.to_vec();
        against.push(mix(toast_c, accent, if dark { 0.2 } else { 0.14 }));
        tones[1].text = h(readable(accent_text, fg, &against, dark, TEXT_CONTRAST));
        Self {
            dark,
            bg: h(page),
            sidebar: if dark { tone(0.03) } else { tone(0.07) },
            card: h(card),
            surface: h(mix(card_c, fg, 0.03)),
            surface_hover: h(mix(card_c, fg, if dark { 0.07 } else { 0.06 })),
            field: h(mix(card_c, fg, if dark { 0.07 } else { 0.06 })),
            field_hover: h(mix(card_c, fg, if dark { 0.12 } else { 0.1 })),
            input_bg: h(mix(card_c, fg, if dark { 0.03 } else { 0.0 })),
            menu: h(menu_c),
            divider: h(mix(card_c, fg, if dark { 0.075 } else { 0.08 })),
            border: h(mix(card_c, fg, if dark { 0.16 } else { 0.18 })),
            text: h(fg),
            muted: h(mix(bg, fg, 0.66)),
            faint: h(mix(bg, fg, 0.45)),
            accent: h(accent),
            on_accent: h(on_color(accent)),
            accent_soft: h(accent_soft_c),
            accent_text: h(accent_text),
            success: h(c.ansi[2]),
            warning: h(c.ansi[3]),
            danger: h(c.ansi[1]),
            scrim: Hsla { h: 0.0, s: 0.0, l: 0.0, a: if dark { 0.56 } else { 0.3 } },
            popover: h(popover_c),
            toast: h(toast_c),
            dialog: h(dialog_c),
            action_bar: h(action_bar),
            inset: h(inset),
            tones,
        }
    }

    /// The colors of `tone`.
    pub fn tone(&self, tone: Tone) -> ToneColors {
        self.tones[tone.index()]
    }

    /// Colors for the current theme.
    pub fn get(cx: &App) -> Self {
        Self::from_theme(&cx.global::<AppSettings>().colors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lum(c: Hsla) -> f32 {
        let rgba = c.to_rgb();
        let to = |v: f32| (v * 255.).round() as u32;
        relative_luminance(Color((to(rgba.r) << 16) | (to(rgba.g) << 8) | to(rgba.b)))
    }

    #[test]
    fn dark_elevation_climbs_with_the_level() {
        let mut checked = 0;
        for theme in goatty_config::THEMES.iter().filter(|t| t.colors.is_dark()) {
            let ui = Ui::from_theme(&theme.colors);
            let levels = [ui.card, ui.menu, ui.popover, ui.toast, ui.dialog].map(lum);
            for w in levels.windows(2) {
                assert!(w[1] > w[0], "{}: each level is lighter than the one below ({levels:?})", theme.id);
            }
            assert!(lum(ui.action_bar) < lum(ui.dialog), "{}: the action bar sits below the dialog", theme.id);
            assert!(lum(ui.inset) < lum(ui.action_bar), "{}: insets never match the action bar", theme.id);
            checked += 1;
        }
        assert!(checked >= 3, "a few dark themes are checked");
    }

    #[test]
    fn tone_text_reads_as_small_text_and_icons_as_icons() {
        for theme in goatty_config::THEMES {
            let ui = Ui::from_theme(&theme.colors);
            let surfaces = [ui.bg, ui.card, ui.menu, ui.popover, ui.toast, ui.dialog, ui.action_bar, ui.inset];
            for tone in [Tone::Neutral, Tone::Accent, Tone::Success, Tone::Warning, Tone::Danger] {
                let t = ui.tone(tone);
                for s in surfaces {
                    let ratio = |c: Hsla| {
                        let (a, b) = (lum(c), lum(s));
                        (a.max(b) + 0.05) / (a.min(b) + 0.05)
                    };
                    // A hair under the bar: the Hsla round trip loses a little.
                    assert!(ratio(t.text) >= 4.4, "{} {tone:?} text: {:.2}:1", theme.id, ratio(t.text));
                    assert!(ratio(t.icon) >= 2.9, "{} {tone:?} icon: {:.2}:1", theme.id, ratio(t.icon));
                }
            }
        }
    }

    #[test]
    fn text_on_a_filled_tone_picks_the_better_contrast() {
        // Dracula's red: white reads at ~3.1:1, near-black at ~6.7:1.
        let red = Color(0xff5555);
        assert_eq!(on_color(red), Color(0x101010));
        assert_eq!(on_color(Color(0x1e66f5)), Color(0xffffff));
        for theme in goatty_config::THEMES {
            let ui = Ui::from_theme(&theme.colors);
            for tone in [Tone::Accent, Tone::Success, Tone::Warning, Tone::Danger] {
                let t = ui.tone(tone);
                let (a, b) = (lum(t.solid), lum(t.on_solid));
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(ratio >= 3.0, "{} {tone:?}: {ratio:.2}:1 on the filled tone", theme.id);
            }
        }
    }

    #[test]
    fn elevation_radii_grow_with_the_level() {
        let r = [Elevation::Menu, Elevation::Popover, Elevation::Toast, Elevation::Dialog].map(|e| match e {
            Elevation::Menu => radius::MENU,
            Elevation::Popover => radius::POPOVER,
            Elevation::Toast => radius::TOAST,
            Elevation::Dialog => radius::DIALOG,
        });
        assert!(r.windows(2).all(|w| w[1] > w[0]), "{r:?}");
    }

    #[test]
    fn ui_accent_defaults_to_ansi_blue_and_honors_override() {
        let nord = goatty_config::find_theme("nord").unwrap().colors;
        assert_eq!(Ui::from_theme(&nord).accent, h(nord.ansi[4]));

        let mut colors = goatty_config::find_theme("goatty-night").unwrap().colors;
        let default_ui = Ui::from_theme(&colors);
        assert_eq!(default_ui.accent, h(Color(0xe08558)));

        let green = colors.ansi[2];
        colors.accent = Some(green);
        let green_ui = Ui::from_theme(&colors);
        assert_eq!(green_ui.accent, h(green));
        assert_ne!(green_ui.accent, default_ui.accent);
        assert_eq!(green_ui.accent_soft, h(mix(colors.background, green, 0.2)));
        assert_eq!(green_ui.accent_text, h(mix(green, colors.foreground, 0.15)));
        assert_eq!(green_ui.on_accent, h(Color(0x101010)), "bright green uses dark text on accent");
    }

    #[test]
    fn builtin_themes_keep_original_accent_text_and_readable_contrast() {
        for theme in goatty_config::THEMES {
            let c = &theme.colors;
            let dark = c.is_dark();
            let (page, card) = if dark {
                (c.background, mix(c.background, c.foreground, 0.055))
            } else {
                (mix(c.background, c.foreground, 0.045), c.background)
            };
            let accent = c.accent();
            let accent_soft = mix(page, accent, if dark { 0.2 } else { 0.16 });
            let expected = if dark { mix(accent, c.foreground, 0.15) } else { mix(accent, Color(0), 0.12) };
            let actual = derive_accent_text(accent, c.foreground, page, card, accent_soft, dark);
            assert_eq!(actual, expected, "built-in theme {} should keep its existing accent_text", theme.id);
        }
    }

    #[test]
    fn existing_themes_without_accent_keep_original_accent_text_even_with_low_contrast_ansi_blue() {
        let mut dark_theme = goatty_config::find_theme("goatty-night").unwrap().colors;
        dark_theme.accent = None;
        dark_theme.ansi[4] = Color(0x000000);
        let dark_ui = Ui::from_theme(&dark_theme);
        assert_eq!(dark_ui.accent_text, h(mix(dark_theme.ansi[4], dark_theme.foreground, 0.15)));

        let mut light_theme = goatty_config::find_theme("goatty-day").unwrap().colors;
        light_theme.accent = None;
        light_theme.ansi[4] = Color(0xffffff);
        let light_ui = Ui::from_theme(&light_theme);
        assert_eq!(light_ui.accent_text, h(mix(light_theme.ansi[4], Color(0), 0.12)));
    }

    #[test]
    fn low_contrast_accents_adjust_accent_text_for_both_dark_and_light_themes() {
        let mut dark_theme = goatty_config::find_theme("goatty-night").unwrap().colors;
        for bad in [Color(0x000000), dark_theme.background] {
            dark_theme.accent = Some(bad);
            let ui = Ui::from_theme(&dark_theme);
            assert_eq!(ui.accent, h(bad), "configured accent is preserved");
            let page = dark_theme.background;
            let card = mix(dark_theme.background, dark_theme.foreground, 0.055);
            let accent_soft = mix(page, bad, 0.2);
            let at = derive_accent_text(bad, dark_theme.foreground, page, card, accent_soft, true);
            assert!(contrast_ratio(at, page) >= 3.0);
            assert!(contrast_ratio(at, card) >= 3.0);
            assert!(contrast_ratio(at, accent_soft) >= 3.0);
        }

        let mut light_theme = goatty_config::find_theme("goatty-day").unwrap().colors;
        for bad in [Color(0xffffff), light_theme.background, Color(0xffff00)] {
            light_theme.accent = Some(bad);
            let ui = Ui::from_theme(&light_theme);
            assert_eq!(ui.accent, h(bad), "configured accent is preserved");
            let page = mix(light_theme.background, light_theme.foreground, 0.045);
            let card = light_theme.background;
            let accent_soft = mix(page, bad, 0.16);
            let at = derive_accent_text(bad, light_theme.foreground, page, card, accent_soft, false);
            assert!(contrast_ratio(at, page) >= 3.0);
            assert!(contrast_ratio(at, card) >= 3.0);
            assert!(contrast_ratio(at, accent_soft) >= 3.0);
        }
    }

    #[test]
    fn mid_gray_theme_falls_back_to_opposite_extreme_when_primary_target_lacks_contrast() {
        let mut mid_gray_dark = goatty_config::find_theme("goatty-night").unwrap().colors;
        mid_gray_dark.background = Color(0x7f7f7f);
        mid_gray_dark.foreground = Color(0xffffff);
        mid_gray_dark.accent = Some(Color(0xffffff));
        let page = mid_gray_dark.background;
        let card = mix(mid_gray_dark.background, mid_gray_dark.foreground, 0.055);
        let accent_soft = mix(page, Color(0xffffff), 0.2);
        let at = derive_accent_text(Color(0xffffff), mid_gray_dark.foreground, page, card, accent_soft, true);
        assert!(contrast_ratio(at, page) >= 3.0);
        assert!(contrast_ratio(at, card) >= 3.0);
        assert!(contrast_ratio(at, accent_soft) >= 3.0);

        let mut mid_gray_light = goatty_config::find_theme("goatty-day").unwrap().colors;
        mid_gray_light.background = Color(0x808080);
        mid_gray_light.foreground = Color(0x000000);
        mid_gray_light.accent = Some(Color(0x000000));
        let page = mix(mid_gray_light.background, mid_gray_light.foreground, 0.045);
        let card = mid_gray_light.background;
        let accent_soft = mix(page, Color(0x000000), 0.16);
        let at = derive_accent_text(Color(0x000000), mid_gray_light.foreground, page, card, accent_soft, false);
        assert!(contrast_ratio(at, page) >= 3.0);
        assert!(contrast_ratio(at, card) >= 3.0);
        assert!(contrast_ratio(at, accent_soft) >= 3.0);
    }
}
