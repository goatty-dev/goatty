//! The app's own colors, derived from the terminal theme the way goatty's
//! desktop client does it (`goatty-app/src/ui/style.rs`), so that both look
//! alike with every theme.

use goatty_config::{Color, ThemeColors};

/// Colors as `0xAARRGGBB`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Tone {
    pub solid: u32,
    pub on_solid: u32,
    pub text: u32,
    pub icon: u32,
    pub container: u32,
    pub container_hover: u32,
    pub wash: u32,
}

/// Every color the app's own surfaces use, as `0xAARRGGBB`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UiColors {
    pub dark: bool,
    /// Behind lists and settings.
    pub bg: u32,
    pub sidebar: u32,
    pub card: u32,
    pub surface: u32,
    pub surface_hover: u32,
    pub field: u32,
    pub field_hover: u32,
    pub input_bg: u32,
    pub menu: u32,
    pub popover: u32,
    pub toast: u32,
    pub dialog: u32,
    pub inset: u32,
    pub divider: u32,
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub faint: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub accent_soft: u32,
    pub accent_text: u32,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
    pub scrim: u32,
    pub control: u32,
    pub control_hover: u32,
    pub primary: u32,
    pub on_primary: u32,
    pub neutral_tone: Tone,
    pub accent_tone: Tone,
    pub success_tone: Tone,
    pub warning_tone: Tone,
    pub danger_tone: Tone,
    /// The terminal's own colors: 16 ANSI, foreground, background, cursor,
    /// selected text, selection.
    pub terminal: Vec<u32>,
}

fn h(c: Color) -> u32 {
    0xff00_0000 | c.0
}

fn alpha(c: Color, a: f32) -> u32 {
    (((a.clamp(0., 1.) * 255.).round() as u32) << 24) | c.0
}

/// `a` moved towards `b` by `t` (0..1), in RGB.
fn mix(a: Color, b: Color, t: f32) -> Color {
    let (ar, ag, ab) = a.rgb();
    let (br, bg, bb) = b.rgb();
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u32;
    Color((m(ar, br) << 16) | (m(ag, bg) << 8) | m(ab, bb))
}

fn srgb_to_linear(channel: u8) -> f32 {
    let v = channel as f32 / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// OKLab (L, a, b) of `c`: perceptually even, unlike the RGB mixes, so a
/// step in it looks the same in every theme.
fn oklab(c: Color) -> (f32, f32, f32) {
    let (r, g, b) = c.rgb();
    let (r, g, b) = (srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    (
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    )
}

/// The sRGB color at OKLab (L, a, b), or `None` outside the sRGB gamut.
fn from_oklab(l: f32, a: f32, b: f32) -> Option<Color> {
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let rgb = [
        4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
        -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
    ];
    if rgb.iter().any(|&v| !(-0.001..=1.001).contains(&v)) {
        return None;
    }
    let [r, g, b] = rgb.map(|v| (linear_to_srgb(v.clamp(0., 1.)) * 255.).round() as u32);
    Some(Color((r << 16) | (g << 8) | b))
}

/// OKLab lightness (0 black … 1 white).
fn oklab_l(c: Color) -> f32 {
    oklab(c).0
}

/// A color of `hue`'s hue (OKLCH) at lightness `l` with at most `chroma`,
/// less where sRGB can't show it: a tinted fill that keeps the tone's
/// color without the mud of a translucent blend over gray.
fn tint(hue: Color, l: f32, chroma: f32) -> Color {
    let (_, a, b) = oklab(hue);
    let (c, h) = ((a * a + b * b).sqrt(), b.atan2(a));
    let mut c = c.min(chroma);
    loop {
        if let Some(out) = from_oklab(l.clamp(0., 1.), c * h.cos(), c * h.sin()) {
            return out;
        }
        c *= 0.9;
        if c < 0.001 {
            return from_oklab(l.clamp(0., 1.), 0., 0.).unwrap_or(hue);
        }
    }
}

/// `a` with `b` laid over it at `alpha` (what a translucent fill shows as).
fn over(a: Color, b: Color, alpha: f32) -> Color {
    mix(a, b, alpha)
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
/// goatty's own primary text (labels, titles, button text): well above
/// the bar, so it holds up in low-contrast themes (solarized's base00).
const PRIMARY_CONTRAST: f32 = 7.0;
/// How far a secondary button's fill sits from the dialog, in OKLab
/// lightness: enough to see the pill without an outline.
const CONTROL_STEP: f32 = 0.075;
/// Contrast for icons and large text (WCAG AA, non-text).
const ICON_CONTRAST: f32 = 3.0;

/// Black-ish or white, whichever reads better on `c` (a filled button).
fn on_color(c: Color) -> Color {
    let (dark, light) = (Color(0x101010), Color(0xffffff));
    if contrast_ratio(c, dark) >= contrast_ratio(c, light) { dark } else { light }
}

/// A hue reference for [`tint`]: `c` itself, or for a yellow-green
/// (OKLCH 90°–130°) an amber (about 70°), since [`tint`] only takes the
/// hue and caps the chroma. Built at a modest lightness and chroma so it
/// stays inside sRGB.
fn warmed(c: Color) -> Color {
    let (_, a, b) = oklab(c);
    let (chroma, hue) = ((a * a + b * b).sqrt(), b.atan2(a).to_degrees());
    if !(90.0..=130.0).contains(&hue) || chroma < 0.02 {
        return c;
    }
    let hue = (70. + (hue - 90.) * 0.15).to_radians();
    from_oklab(0.7, 0.1 * hue.cos(), 0.1 * hue.sin()).unwrap_or(c)
}

/// A filled button's color and label for `c`. In light themes a label in
/// white reads crisper than near-black on a saturated fill, so `c` deepens
/// (in OKLCH, up to 0.12 of lightness) when that gets white to 4.5:1;
/// otherwise, and in dark themes, `c` keeps its color and takes
/// [`on_color`].
fn filled(c: Color, dark: bool) -> (Color, Color) {
    let white = Color(0xffffff);
    if dark || contrast_ratio(c, white) >= TEXT_CONTRAST {
        return (c, on_color(c));
    }
    let l = oklab_l(c);
    (1..=12)
        .map(|i| tint(c, l - i as f32 / 100., 1.0))
        .find(|&d| contrast_ratio(d, white) >= TEXT_CONTRAST)
        .map_or((c, on_color(c)), |d| (d, white))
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

impl UiColors {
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
        // step per level, so higher reads lighter (the card is 0.055), but
        // all close to the terminal: a pale gray card looks chalky over a
        // dark scrim; the hairline ring and the shadows carry the edge.
        // Light: a little brighter than the theme's background (towards
        // white), so a toast over a terminal of the same color keeps its
        // top edge; the shadows carry the rest.
        let lift = |t: f32| if dark { mix(bg, fg, t) } else { mix(card_c, Color(0xffffff), t * 7.) };
        let (menu_c, popover_c, toast_c, dialog_c) = (lift(0.065), lift(0.07), lift(0.078), lift(0.085));
        // Recessed wells and popover bands: a step below the surfaces.
        let inset = if dark { mix(bg, fg, 0.06) } else { mix(bg, fg, 0.05) };
        // Text must read on everything it's drawn on.
        let surfaces = [page, card_c, menu_c, popover_c, toast_c, dialog_c, inset];
        // A secondary button: an ink in the surface's own hue (warm on
        // solarized's parchment, cool on nord) laid over the dialog, as
        // faint as still reads as a pill.
        let ink = tint(dialog_c, if dark { 0.97 } else { 0.25 }, 1.0);
        let control_alpha = (6..=40)
            .map(|i| i as f32 / 100.)
            .find(|&a| (oklab_l(over(dialog_c, ink, a)) - oklab_l(dialog_c)).abs() >= CONTROL_STEP)
            .unwrap_or(0.4);
        let control_c = over(dialog_c, ink, control_alpha);
        let mut on_surfaces = surfaces.to_vec();
        on_surfaces.push(control_c);
        // Primary text keeps the theme's foreground unless it's faint on
        // goatty's surfaces; secondary and tertiary text are held to the
        // small-text and non-text bars.
        let text_c = readable(fg, fg, &on_surfaces, dark, PRIMARY_CONTRAST);
        let muted_c = readable(mix(bg, fg, 0.66), text_c, &surfaces, dark, TEXT_CONTRAST);
        let faint_c = readable(mix(bg, fg, 0.45), text_c, &surfaces, dark, ICON_CONTRAST);
        let neutral = mix(bg, fg, 0.66);
        // Tone fills are built in OKLCH from the dialog's lightness: the
        // tone's hue, a fixed step lighter (dark) or darker (light), with
        // capped chroma, so a warning badge reads as soft amber rather
        // than an olive blend, and every theme gets the same step.
        let base_l = oklab_l(dialog_c);
        let fill = |solid: Color, step: f32, chroma: f32| {
            // Yellow at a dark fill's lightness turns olive: dark themes
            // pull a yellow-green hue (dracula's) towards amber.
            let hue = if dark { warmed(solid) } else { solid };
            tint(hue, base_l + if dark { step } else { -step * 0.8 }, chroma)
        };
        let primary = filled(accent, dark);
        let tone_of = |solid: Color, text: Color| {
            let (solid, on_solid) = filled(solid, dark);
            let container = fill(solid, 0.07, if dark { 0.075 } else { 0.065 });
            let container_hover = fill(solid, 0.11, if dark { 0.09 } else { 0.08 });
            let mut against = surfaces.to_vec();
            against.push(container);
            // On its own soft fill (a Danger button) the tone's text gets
            // more room than the bar, or it reads as disabled.
            let label = readable(readable(text, fg, &against, dark, TEXT_CONTRAST), fg, &[container, container_hover], dark, 5.5);
            Tone {
                solid: h(solid),
                on_solid: h(on_solid),
                text: h(label),
                // From the theme's own color, not the label: an icon on a
                // plain surface keeps its saturation.
                icon: h(readable(text, fg, &against, dark, ICON_CONTRAST)),
                container: h(container),
                container_hover: h(container_hover),
                wash: h(fill(solid, 0.03, if dark { 0.035 } else { 0.045 })),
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
        tones[0].wash = 0;
        tones[0].solid = h(mix(bg, fg, 0.8));
        tones[0].on_solid = h(bg);
        // Accent icons keep `accent_text`'s own derivation (tested per
        // theme); accent text is held to the text bar from there.
        tones[1].icon = h(accent_text);
        let mut against = surfaces.to_vec();
        against.push(fill(accent, 0.07, if dark { 0.075 } else { 0.065 }));
        tones[1].text = h(readable(accent_text, fg, &against, dark, TEXT_CONTRAST));
        let [neutral_tone, accent_tone, success_tone, warning_tone, danger_tone] = tones;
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
            text: h(text_c),
            muted: h(muted_c),
            faint: h(faint_c),
            accent: h(accent),
            on_accent: h(on_color(accent)),
            accent_soft: h(accent_soft_c),
            accent_text: h(accent_text),
            success: h(c.ansi[2]),
            warning: h(c.ansi[3]),
            danger: h(c.ansi[1]),
            scrim: alpha(Color(0), if dark { 0.56 } else { 0.24 }),
            popover: h(popover_c),
            toast: h(toast_c),
            dialog: h(dialog_c),
            inset: h(inset),
            control: alpha(ink, control_alpha),
            control_hover: alpha(ink, control_alpha * 1.6),
            primary: h(primary.0),
            on_primary: h(primary.1),
            neutral_tone,
            accent_tone,
            success_tone,
            warning_tone,
            danger_tone,
            terminal: c.to_vec().into_iter().map(|v| 0xff00_0000 | v).collect(),
        }
    }
}
