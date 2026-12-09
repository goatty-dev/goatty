use super::*;

fn ids(pieces: &[Piece]) -> Vec<String> {
    let mut out = Vec::new();
    for p in pieces {
        match p {
            Piece::Text(t, _) => out.push(format!("'{t}'")),
            Piece::Module(m) => out.push(m.id.to_owned()),
            Piece::Group(g) => out.push(format!("({})", ids(g).join(" "))),
            Piece::Fill => out.push("FILL".into()),
            Piece::LineBreak => out.push("BR".into()),
            Piece::Character => out.push("CHAR".into()),
        }
    }
    out
}

/// Only these modules on (plus the directory).
fn only(p: &mut PromptSettings, on: &[&str]) {
    p.show = ModuleSet::Essential;
    p.duration_threshold_ms = 0;
    for m in MODULES {
        p.set_module_on(m, on.contains(&m.id));
    }
}

#[test]
fn catalog_is_consistent() {
    let mut seen = std::collections::HashSet::new();
    for m in MODULES {
        assert!(seen.insert(m.id), "{} twice", m.id);
        assert!(PromptColor::parse(m.color).is_some(), "{}: color {}", m.id, m.color);
        if let Some(lead) = m.segment {
            let at = |id: &str| MODULES.iter().position(|x| x.id == id).unwrap();
            assert!(at(lead) < at(m.id), "{}: its lead {lead} comes first", m.id);
        }
        assert!(!m.content.is_empty(), "{}", m.id);
    }
    assert!(module("directory").unwrap().always);
    assert_eq!(MODULES[0].id, "os", "the OS icon leads, as in p10k");
    for id in ESSENTIAL {
        assert!(module(id).is_some(), "{id}");
    }
}

#[test]
fn colors_parse_and_print() {
    assert_eq!(PromptColor::parse("cyan"), Some(PromptColor::Ansi(6)));
    assert_eq!(PromptColor::parse("Bright-Blue"), Some(PromptColor::Ansi(12)));
    assert_eq!(PromptColor::parse("magenta"), Some(PromptColor::Ansi(5)));
    assert_eq!(PromptColor::parse("9"), Some(PromptColor::Ansi(9)));
    assert_eq!(PromptColor::parse("236"), Some(PromptColor::Indexed(236)));
    assert_eq!(PromptColor::parse("#FFAFF3"), Some(PromptColor::Rgb(0xff, 0xaf, 0xf3)));
    for bad in ["", "256", "#fff", "grey", "bright-", "#gggggg"] {
        assert_eq!(PromptColor::parse(bad), None, "{bad}");
    }
    assert_eq!(PromptColor::Ansi(13).name(), "bright-purple");
    assert_eq!(PromptColor::Rgb(1, 2, 255).name(), "#0102ff");
    assert_eq!(PromptColor::Ansi(13).zsh(), "13");
    assert_eq!(xterm_rgb(16), (0, 0, 0));
    assert_eq!(xterm_rgb(208), (255, 135, 0));
    assert_eq!(xterm_rgb(236), (48, 48, 48));
}

#[test]
fn symbols_come_from_the_presets() {
    let rust = module("rust").unwrap();
    assert_eq!(rust.symbol(Symbols::Emoji), "🦀 ");
    assert_eq!(rust.symbol(Symbols::Nerd), "\u{f1617} ");
    assert_eq!(rust.symbol(Symbols::Text), "rs ");
    assert_eq!(rust.symbol(Symbols::None), "");
    assert_eq!(module("status").unwrap().symbol(Symbols::Text), "x", "styling markup is dropped");
    let mut p = PromptSettings::default();
    p.edit_module("rust", |c| c.symbol = Some("R ".into()));
    assert_eq!(p.module_symbol(rust), "R ");
    assert_eq!(p.character_symbols(), ["❯", "❯", "❮"]);
    p.symbols = Symbols::Text;
    assert_eq!(p.character_symbols(), [">", "x", "<"]);
    p.character.success = "λ".into();
    assert_eq!(p.character_symbols()[0], "λ");
}

#[test]
fn module_switches_stay_sparse() {
    let mut p = PromptSettings::default();
    let rust = module("rust").unwrap();
    let time = module("time").unwrap();
    assert!(p.module_on(rust) && !p.module_on(time));
    p.set_module_on(rust, false);
    p.set_module_on(time, true);
    assert!(!p.module_on(rust) && p.module_on(time));
    p.set_module_on(rust, true);
    p.set_module_on(time, false);
    assert!(p.modules.is_empty(), "{:?}", p.modules);
    p.show = ModuleSet::Essential;
    assert!(!p.module_on(rust) && p.module_on(module("git_status").unwrap()));
    assert!(p.module_on(module("directory").unwrap()), "always on");
    p.set_module_on(module("cmd_duration").unwrap(), false);
    assert_eq!(p.duration_threshold_ms, 0, "the duration's switch is its threshold");
}

#[test]
fn lean_one_line_puts_the_right_side_in_right_format() {
    let mut p = PromptSettings { style: PromptStyle::Lean, two_line: false, ..Default::default() };
    only(&mut p, &["git_branch", "time"]);
    let l = p.layout();
    assert_eq!(ids(&l.left), ["directory", "git_branch", "CHAR"]);
    assert_eq!(ids(&l.right), ["time"]);
}

#[test]
fn two_lines_fill_toward_the_right_side_and_frame_it() {
    let mut p = PromptSettings { style: PromptStyle::Lean, frame: Frame::Full, connection: Connection::Dotted, ..Default::default() };
    only(&mut p, &["time"]);
    let l = p.layout();
    assert_eq!(ids(&l.left), ["'╭─'", "' '", "directory", "FILL", "' '", "time", "'─╮'", "BR", "'╰─'", "CHAR"]);
    assert_eq!(ids(&l.right), ["'─╯'"]);
    // Nothing on the right and no frame: no fill.
    p.frame = Frame::None;
    p.set_module_on(module("time").unwrap(), false);
    assert_eq!(ids(&p.layout().left), ["directory", "BR", "CHAR"]);
}

#[test]
fn classic_separators_sit_between_shown_segments() {
    let mut p = PromptSettings { style: PromptStyle::Classic, two_line: false, ..Default::default() };
    only(&mut p, &["os", "git_branch", "git_status", "rust"]);
    let l = p.layout();
    let sep = format!("' {}'", Separator::Angled.glyph(Side::Left));
    let close = format!("'{}'", Edge::Sharp.glyph(Side::Right));
    assert_eq!(
        ids(&l.left),
        [format!("(os ({sep} directory) ({sep} git_branch git_status) ({sep} rust) ' ' {close})"), "' '".into(), "CHAR".into()]
    );
    let Piece::Group(bar) = &l.left[0] else { panic!() };
    let Piece::Group(after) = &bar[2] else { panic!() };
    assert_eq!(after[0], Piece::Text(sep.trim_matches('\'').into(), Style::on("bright-black", "black")));
    assert_eq!(p.look(module("rust").unwrap()).style, Style::on("red", "black"));
    assert_eq!(p.look(module("os").unwrap()).style, Style::on("purple", "black"), "the theme's colors, not Starship's white");
}

#[test]
fn rainbow_segments_close_themselves_in_their_lead_color() {
    let mut p = PromptSettings { style: PromptStyle::Rainbow, heads: Edge::Round, tails: Edge::Round, ..Default::default() };
    only(&mut p, &["git_branch", "git_status", "time"]);
    p.edit_module("git_branch", |c| c.color = Some("green".into()));
    let l = p.layout();
    let (o, c) = (Edge::Round.glyph(Side::Left), Edge::Round.glyph(Side::Right));
    // Round+Round draws separated capsules with a clean space between them.
    assert_eq!(ids(&l.left)[0], format!("('{o}' directory ' ' '{c}')"));
    assert_eq!(ids(&l.left)[1], format!("(' ' '{o}' git_branch git_status ' ' '{c}')"));
    assert_eq!(ids(&l.left)[2], "FILL");
    let status = p.look(module("git_status").unwrap());
    assert_eq!(status.style, Style::reversed("green"), "git status sits on the branch's color, in the terminal's background");
    assert_eq!(status.style.starship(), "inverted fg:green");
    assert_eq!(status.style.background(), Some("green"));
    p.colors.segment_text = "white".into();
    assert_eq!(p.look(module("git_status").unwrap()).style, Style::on("white", "green"));
    assert_eq!((status.lead, status.trail), (" ", ""));
}

#[test]
fn connected_segments_interlock_via_prev_bg() {
    let mut p = PromptSettings { style: PromptStyle::Rainbow, tails: Edge::Round, heads: Edge::Sharp, ..Default::default() };
    only(&mut p, &["git_branch", "git_status", "rust", "time"]);
    let l = p.layout();
    let open = Edge::Round.glyph(Side::Left);
    let arrow_r = Edge::Sharp.glyph(Side::Right);
    let arrow_l = Edge::Sharp.glyph(Side::Left);
    let close_r = Edge::Round.glyph(Side::Right);
    // Directory anchors the left bar; git and rust interlock with prev_bg.
    assert_eq!(l.left[0], Piece::Text(open.into(), Style::fg("blue")));
    assert_eq!(l.left[1], Piece::Module(module("directory").unwrap()));
    assert_eq!(l.left[2], Piece::Text(" ".into(), Style::bg("blue")));
    let Piece::Group(git_g) = &l.left[3] else { panic!("expected git group") };
    assert_eq!(git_g[0], Piece::Text(arrow_r.into(), Style::on(PREV_BG, "green")));
    let Piece::Group(rust_g) = &l.left[4] else { panic!("expected rust group") };
    assert_eq!(rust_g[0], Piece::Text(arrow_r.into(), Style::on(PREV_BG, "red")));
    assert_eq!(l.left[5], Piece::Text(arrow_r.into(), Style::fg(PREV_BG)));
    assert_eq!(l.left[6], Piece::Fill);
    // Right side opens each segment with fg:bg bg:prev_bg and closes with fg:prev_bg.
    let Piece::Group(right_bar) = &l.left[7] else { panic!("expected right bar group") };
    let Piece::Group(time_g) = &right_bar[0] else { panic!("expected time group") };
    assert_eq!(time_g[0], Piece::Text(arrow_l.into(), Style::on("cyan", PREV_BG)));
    assert_eq!(right_bar[1], Piece::Text(close_r.into(), Style::fg(PREV_BG)));
}

#[test]
fn moved_modules_form_their_own_segments() {
    let mut p = PromptSettings { style: PromptStyle::Rainbow, ..Default::default() };
    only(&mut p, &["git_branch", "git_status"]);
    p.edit_module("git_status", |c| c.side = Some(Side::Right));
    let l = p.layout();
    let flat = ids(&l.left).join(" ");
    assert!(flat.contains("git_branch ' '"), "{flat}");
    assert!(flat.contains("FILL (") && flat.contains("git_status"), "{flat}");
}

#[test]
fn directory_preview_follows_the_settings() {
    let mut p = PromptSettings::default();
    assert_eq!(p.preview_directory().0, "…/goatty/src", "as Starship shows it inside a repository");
    p.directory.substitutions.push(Substitution { from: "goatty".into(), to: "demo".into() });
    assert_eq!(p.preview_directory().0, "…/demo/src");
    p.directory.substitutions.clear();
    p.directory.truncation_length = 1;
    assert_eq!(p.preview_directory().0, "…/src");
    p.directory.abbreviate = 1;
    assert_eq!(p.preview_directory().0, "~/c/g/src");
    p.directory = DirectoryPrompt { truncate_to_repo: false, truncation_length: 0, home_symbol: "🏠".into(), ..Default::default() };
    assert_eq!(p.preview_directory().0, "🏠/code/goatty/src");
    p.directory.repo_root = true;
    assert_eq!(p.preview_directory(), ("🏠/code/".into(), "goatty".into(), "/src".into()));
    p.directory.substitutions.push(Substitution { from: "🏠/code".into(), to: "C".into() });
    assert_eq!(p.preview_directory().0, "C/goatty/src");
}

#[test]
fn validation_cleans_up() {
    let mut p = PromptSettings::default();
    p.directory.truncation_length = 99;
    p.directory.home_symbol = "a\nb".into();
    p.character.success_color = "nope".into();
    p.character.error_color = "magenta".into();
    p.directory.substitutions.push(Substitution::default());
    p.edit_module("rust", |c| {
        c.symbol = Some("x".repeat(40));
        c.color = Some("Bright-Blue".into());
    });
    let mut issues = Vec::new();
    p.validate(&mut issues);
    assert_eq!(issues.len(), 5, "{issues:?}");
    assert_eq!(p.directory.truncation_length, DirectoryPrompt::MAX_LENGTH);
    assert_eq!(p.directory.home_symbol, "ab");
    assert_eq!(p.character.success_color, "green");
    assert_eq!(p.character.error_color, "purple");
    assert!(p.directory.substitutions.is_empty());
    assert_eq!(p.modules["rust"].symbol.as_ref().unwrap().len(), MAX_TEXT);
    assert_eq!(p.modules["rust"].color.as_deref(), Some("bright-blue"));
}

#[test]
fn plain_prompt_needs_no_nerd_font() {
    let mut p = PromptSettings { style: PromptStyle::Rainbow, heads: Edge::Round, tails: Edge::Slanted, ..Default::default() };
    p.directory.home_symbol = "\u{f015}".into();
    p.character.success = "\u{e0b0}".into();
    p.edit_module("git_branch", |c| {
        c.symbol = Some("\u{f418} ".into());
        c.color = Some("red".into());
    });
    p.edit_module("rust", |c| c.symbol = Some("R ".into()));
    p.directory.substitutions =
        vec![Substitution { from: "goatty".into(), to: "\u{f418}".into() }, Substitution { from: "work".into(), to: "w".into() }];
    assert!(p.needs_nerd_font() && p.elsewhere() == IconsElsewhere::Auto);
    let plain = p.plain();
    assert_eq!(plain.symbols, Symbols::Text);
    assert_eq!((plain.separator, plain.heads, plain.tails), (Separator::Angled, Edge::Flat, Edge::Flat), "Rainbow draws no separators");
    assert_eq!(plain.directory.home_symbol, "~");
    assert!(plain.character.success.is_empty());
    assert_eq!(plain.modules["git_branch"].symbol, None, "a Nerd Font symbol goes back to the default");
    assert_eq!(plain.modules["git_branch"].color.as_deref(), Some("red"), "the rest stays");
    assert_eq!(plain.modules["rust"].symbol.as_deref(), Some("R "));
    assert_eq!(plain.directory.substitutions.len(), 1, "a Nerd Font glyph in a substitution goes, the others stay");
    assert!(!plain.needs_nerd_font());
    assert_eq!(plain.plain(), plain);

    let emoji = PromptSettings { symbols: Symbols::Emoji, separator: Separator::Slanted, heads: Edge::Flat, ..Default::default() };
    assert!(!emoji.needs_nerd_font(), "emoji and box drawing are in common fonts");
    // Shapes a style doesn't draw don't count (the defaults are Powerline glyphs).
    for (style, symbols) in [(PromptStyle::Rich, Symbols::Text), (PromptStyle::Lean, Symbols::Emoji), (PromptStyle::Rich, Symbols::None)] {
        let p = PromptSettings { style, symbols, ..Default::default() };
        assert!(!p.needs_nerd_font(), "{style:?} with {symbols:?}");
        assert_eq!(p.plain(), p);
    }
    let rainbow = PromptSettings { style: PromptStyle::Rainbow, symbols: Symbols::Text, heads: Edge::Flat, ..Default::default() };
    assert!(!rainbow.needs_nerd_font(), "Rainbow has no separators");
    let classic = PromptSettings { style: PromptStyle::Classic, symbols: Symbols::Text, heads: Edge::Flat, ..Default::default() };
    assert!(classic.needs_nerd_font(), "Classic draws the Angled separator");
    let kept = PromptSettings { icons_elsewhere: IconsElsewhere::Never, ..Default::default() };
    assert_eq!(kept.elsewhere(), IconsElsewhere::Never);
    assert_eq!(PromptSettings { icons_elsewhere: IconsElsewhere::Never, ..plain }.elsewhere(), IconsElsewhere::Always, "nothing to drop");
}

#[test]
fn icons_elsewhere_reads_the_old_toggle() {
    let read = |v: serde_json::Value| serde_json::from_value::<IconsElsewhere>(v).unwrap();
    assert_eq!(read(serde_json::json!(true)), IconsElsewhere::Always);
    assert_eq!(read(serde_json::json!(false)), IconsElsewhere::Auto);
    assert_eq!(read(serde_json::json!("never")), IconsElsewhere::Never);
    assert!(serde_json::from_value::<IconsElsewhere>(serde_json::json!("nope")).is_err());
    assert_eq!(serde_json::to_value(IconsElsewhere::Always).unwrap(), "always");
}

#[test]
fn theme_hues_replace_fixed_colors() {
    for (color, hue) in [
        ("208", Some("yellow")),
        ("202", Some("red")),
        ("149", Some("green")),
        ("#FFAFF3", Some("purple")),
        ("#0093A7", Some("cyan")),
        ("105", Some("blue")),
        ("bright-blue", Some("blue")),
        ("purple", Some("purple")),
        ("white", None),
        ("black", None),
        ("236", None),
        ("#808080", None),
    ] {
        assert_eq!(palette::theme_hue(color), hue, "{color}");
    }
    for m in MODULES {
        for (palette, range) in [(SegmentPalette::Normal, 1..=6), (SegmentPalette::Bright, 9..=14)] {
            let c = palette::segment_color(m, palette);
            assert!(matches!(PromptColor::parse(c), Some(PromptColor::Ansi(i)) if range.contains(&i)), "{}: {c}", m.id);
        }
    }
    let p = PromptSettings { style: PromptStyle::Rainbow, ..Default::default() };
    let package = module("package").unwrap();
    assert_eq!(p.module_color(package), "yellow", "Starship's 208 becomes the theme's yellow");
    assert_eq!(PromptSettings::default().module_color(package), "208", "Starship's own look keeps its colors");
}

/// The worst contrast of a style's segment text in `theme`.
fn worst(p: &PromptSettings, theme: &crate::ThemeColors) -> f32 {
    MODULES
        .iter()
        .filter(|m| p.module_on(m))
        .filter_map(|m| {
            let (text, bg) = p.segment_colors(m)?;
            let c = |c: &str| if c.is_empty() { Some(theme.background) } else { palette::resolve(c, theme) };
            Some(crate::colorspace::contrast_ratio(c(&text)?, c(&bg)?))
        })
        .fold(f32::MAX, f32::min)
}

/// Accent/tonal presets, Rainbow and Classic bars read well on every bundled
/// theme (dark and light).
/// `cargo test -p goatty-config segment_text -- --nocapture` prints the table.
#[test]
fn segment_text_reads_on_every_bundled_theme() {
    for theme in crate::THEMES {
        let t = &theme.colors;
        let goatty = Preset::Goatty.apply(&PromptSettings::default(), Some(t));
        let bar = Preset::Bar.apply(&PromptSettings::default(), Some(t));
        let rainbow = Preset::Rainbow.apply(&PromptSettings::default(), Some(t));
        let mut old = rainbow.clone();
        old.colors.segment_text = "black".into();
        let mut classic = PromptSettings { style: PromptStyle::Classic, ..Default::default() };
        classic.fit_to_theme(t);
        let mut old_classic = classic.clone();
        old_classic.colors.segment = "236".into();
        let row = [worst(&goatty, t), worst(&bar, t), worst(&rainbow, t), worst(&old, t), worst(&classic, t), worst(&old_classic, t)];
        println!(
            "{:18} goatty {:.1}  bar {:.1}  rainbow {:.1} (black text {:.1})  classic {:.1} on {} (236: {:.1})",
            theme.id, row[0], row[1], row[2], row[3], row[4], classic.colors.segment, row[5]
        );
        assert!(row[0] >= palette::MIN_CONTRAST, "{}: goatty accent contrast {:.1}", theme.id, row[0]);
        assert!(row[1] >= palette::MIN_CONTRAST, "{}: bar accent contrast {:.1}", theme.id, row[1]);
        assert!(row[2] >= row[3].min(palette::MIN_CONTRAST), "{}: rainbow", theme.id);
        assert!(row[4] + 0.25 >= row[5].min(palette::MIN_CONTRAST), "{}: classic", theme.id);
    }
}

#[test]
fn contrast_problems_name_the_segments() {
    let theme = crate::find_theme(crate::DEFAULT_THEME).unwrap().colors;
    let mut p = Preset::Rainbow.apply(&PromptSettings::default(), Some(&theme));
    assert!(p.contrast_problems(&theme).is_empty(), "{:?}", p.contrast_problems(&theme));
    p.colors.segment_text = "blue".into();
    p.edit_module("directory", |c| c.color = Some("blue".into()));
    let problems = p.contrast_problems(&theme);
    assert_eq!(problems[0].ratio, 1.0);
    assert!(problems[0].modules.contains(&"directory") && problems[0].text == "blue", "{problems:?}");
    p.fit_to_theme(&theme);
    assert!(p.contrast_problems(&theme).is_empty());
    assert!(PromptSettings::default().contrast_problems(&theme).is_empty(), "only segment styles");
}

#[test]
fn presets_are_whole_looks_that_stay_editable() {
    let mut mine = PromptSettings { transient: true, icons_elsewhere: IconsElsewhere::Never, ..Default::default() };
    mine.directory.substitutions.push(Substitution { from: "~/work".into(), to: "w".into() });
    mine.edit_module("rust", |c| c.color = Some("blue".into()));
    let theme = crate::find_theme(crate::DEFAULT_LIGHT_THEME).unwrap().colors;
    let mut seen = Vec::new();
    for preset in Preset::ALL {
        let p = preset.apply(&mine, Some(&theme));
        assert!(preset.matches(&p), "{preset:?}");
        assert_eq!(Preset::of(&p), Some(preset));
        assert!(
            p.transient && p.icons_elsewhere == IconsElsewhere::Never && p.directory.substitutions.len() == 1,
            "{preset:?} keeps the rest"
        );
        assert!(!p.modules.contains_key("rust"), "{preset:?} replaces per-module color");
        assert_eq!(p.needs_nerd_font(), preset.nerd_font(), "{preset:?}");
        let mut checked = p.clone();
        let mut issues = Vec::new();
        checked.validate(&mut issues);
        assert!(issues.is_empty() && checked == p, "{preset:?}: {issues:?}");
        assert!(!seen.contains(&p), "{preset:?} is its own look");
        seen.push(p);
    }
    assert_eq!(Preset::of(&PromptSettings::default()), Some(Preset::Starship));
    let mut edited = Preset::Pure.apply(&mine, None);
    edited.two_line = false;
    assert_eq!(Preset::of(&edited), None, "an edited preset is just settings");
    let mut fitted = Preset::Goatty.apply(&mine, None);
    fitted.colors.accent = "#268bd2".into();
    fitted.colors.segment = "#202020".into();
    assert_eq!(Preset::of(&fitted), Some(Preset::Goatty), "an accent look fitted to another theme");
}

#[test]
fn look_and_content_presets_are_orthogonal() {
    let theme = crate::find_theme(crate::DEFAULT_THEME).unwrap().colors;
    assert_eq!(ContentPreset::of(&PromptSettings::default()), Some(ContentPreset::AllLeft));
    for look in Preset::ALL {
        for content in ContentPreset::ALL {
            let p = content.apply(&look.apply(&PromptSettings::default(), Some(&theme)));
            assert_eq!(Preset::of(&p), Some(look), "content {content:?} kept look {look:?}");
            assert_eq!(ContentPreset::of(&p), Some(content), "content {content:?} matched");

            // Applying in reverse order yields the same match on both axes.
            let q = look.apply(&content.apply(&PromptSettings::default()), Some(&theme));
            assert_eq!(Preset::of(&q), Some(look), "look {look:?} matched");
            assert_eq!(ContentPreset::of(&q), Some(content), "look {look:?} kept content {content:?}");
            assert_eq!(p, q, "Look and Content presets commute for ({look:?}, {content:?})");
        }
    }
    // Split puts python/rust/duration on the right and keeps directory/git on the left.
    let split = ContentPreset::Split.apply(&PromptSettings::default());
    assert_eq!(split.module_side(module("directory").unwrap()), Side::Left);
    assert_eq!(split.module_side(module("git_branch").unwrap()), Side::Left);
    assert_eq!(split.module_side(module("python").unwrap()), Side::Right);
    assert_eq!(split.module_side(module("rust").unwrap()), Side::Right);
    assert_eq!(split.module_side(module("cmd_duration").unwrap()), Side::Right);
    // Full additionally enables OS (left), status (right) and time (right).
    let full = ContentPreset::Full.apply(&PromptSettings::default());
    assert!(full.module_on(module("os").unwrap()) && full.module_side(module("os").unwrap()) == Side::Left);
    assert!(full.module_on(module("time").unwrap()) && full.module_side(module("time").unwrap()) == Side::Right);
    assert!(full.module_on(module("status").unwrap()) && full.module_side(module("status").unwrap()) == Side::Right);
}

#[test]
fn modules_follow_the_users_order() {
    let mut p = PromptSettings { style: PromptStyle::Lean, two_line: false, ..Default::default() };
    only(&mut p, &["git_branch", "git_status", "rust", "time"]);
    let names = |rows: Vec<&'static Module>| rows.iter().map(|m| m.id).collect::<Vec<_>>();
    assert_eq!(names(p.arrange_rows(Side::Left)), ["directory", "git_branch", "rust"], "git status rides with the branch");
    assert_eq!(names(p.followers(module("git_branch").unwrap())), ["git_status"]);
    assert!(p.move_module("git_branch", true));
    assert_eq!(ids(&p.layout().left), ["git_branch", "git_status", "directory", "rust", "CHAR"]);
    assert!(!p.move_module("git_branch", true), "already first");
    assert!(!p.move_module("time", false), "already last on its side");
    assert!(p.move_module("rust", true));
    assert_eq!(ids(&p.layout().left), ["git_branch", "git_status", "rust", "directory", "CHAR"]);
    // A module switched on later keeps its place after the one before it.
    p.set_module_on(module("package").unwrap(), true);
    assert_eq!(ids(&p.layout().left), ["git_branch", "git_status", "package", "rust", "directory", "CHAR"]);
    p.set_module_on(module("package").unwrap(), false);
    // Moving back to Starship's order leaves nothing stored.
    assert!(p.move_module("directory", true));
    assert!(p.move_module("directory", true));
    assert_eq!(ids(&p.layout().left), ["directory", "git_branch", "git_status", "rust", "CHAR"]);
    assert!(p.order.is_empty(), "{:?}", p.order);
    // Sides keep their own order.
    p.set_module_side(module("rust").unwrap(), Side::Right);
    assert_eq!(ids(&p.layout().right), ["rust", "time"]);
    assert!(p.move_module("time", true));
    assert_eq!(ids(&p.layout().right), ["time", "rust"]);
    assert_eq!(ids(&p.layout().left), ["directory", "git_branch", "git_status", "CHAR"]);
    let mut bad = PromptSettings { order: vec!["rust".into(), "nope".into(), "rust".into()], ..Default::default() };
    let mut issues = Vec::new();
    bad.validate(&mut issues);
    assert_eq!((bad.order.as_slice(), issues.len()), (&["rust".to_owned()][..], 1));
}

#[test]
fn rainbow_normal_palette_does_not_bold_inverted_ansi_directory() {
    let dir = module("directory").unwrap();
    let rainbow = Preset::Rainbow.apply(&PromptSettings::default(), None);
    let look = rainbow.look(dir);
    assert!(look.style.inverted);
    assert!(!look.style.bold, "bold + inverted ANSI 0..7 triggers bold_is_bright color mismatch");
    assert_eq!(look.style.starship(), "inverted fg:blue");
    assert_eq!(look.style.clone().bold_if_safe(true).starship(), "inverted fg:blue");

    // Bright palette (ANSI 8..15) and Accent (#rrggbb) keep bold cleanly.
    let mut bright = rainbow.clone();
    bright.colors.palette = SegmentPalette::Bright;
    assert_eq!(bright.look(dir).style.starship(), "bold inverted fg:bright-blue");

    let theme = crate::find_theme(crate::DEFAULT_THEME).unwrap().colors;
    let goatty = Preset::Goatty.apply(&PromptSettings::default(), Some(&theme));
    assert!(goatty.look(dir).style.bold);
}

#[test]
fn os_icon_drops_leading_space_after_shaped_open_cap() {
    let os = module("os").unwrap();
    let theme = crate::find_theme(crate::DEFAULT_THEME).unwrap().colors;
    for preset in [Preset::Goatty, Preset::Pills, Preset::Rainbow, Preset::Bar] {
        let p = ContentPreset::Full.apply(&preset.apply(&PromptSettings::default(), Some(&theme)));
        assert_eq!(p.look(os).lead, "", "{preset:?} has a shaped open cap, so os needs no extra leading space");
    }
    // Slanted opens flat (no opening cap), so os keeps its leading space.
    let slanted = ContentPreset::Full.apply(&Preset::Slanted.apply(&PromptSettings::default(), Some(&theme)));
    assert_eq!(slanted.look(os).lead, " ");

    // Moving os past directory in connected Goatty puts it behind ``, so it regains its leading space.
    let mut moved = ContentPreset::Full.apply(&Preset::Goatty.apply(&PromptSettings::default(), Some(&theme)));
    moved.order = vec!["directory".into(), "os".into()];
    assert_eq!(moved.look(os).lead, " ");
}

#[test]
fn sync_to_theme_tracks_theme_changes_and_respects_manual_override() {
    let dark = crate::find_theme("goatty-night").unwrap().colors;
    let light = crate::find_theme("catppuccin-latte").unwrap().colors;
    let tokyo = crate::find_theme("tokyo-night").unwrap().colors;

    for preset in [Preset::Goatty, Preset::Pills, Preset::Slanted, Preset::Bar, Preset::Pure, Preset::Minimal] {
        let mut p = preset.apply(&PromptSettings::default(), Some(&dark));
        assert!(p.colors.follow_theme);
        assert!(!p.sync_to_theme(&dark), "{preset:?} already matches dark");
        assert!(p.sync_to_theme(&light), "{preset:?} should update on theme switch");
        assert!(!p.sync_to_theme(&light), "{preset:?} already matches light");
        assert_eq!(Preset::of(&p), Some(preset), "{preset:?} keeps its preset identity");

        // Turning off follow_theme protects manual custom colors.
        p.colors.follow_theme = false;
        let snapshot = p.clone();
        assert!(!p.sync_to_theme(&tokyo), "{preset:?} must not overwrite manual colors");
        assert_eq!(p, snapshot);
    }

    // ANSI-driven presets (Starship, Rainbow) need no baked hex updates.
    for preset in [Preset::Starship, Preset::Rainbow] {
        let mut p = preset.apply(&PromptSettings::default(), Some(&dark));
        assert!(!p.sync_to_theme(&light), "{preset:?} follows ANSI palette natively");
    }
}

#[test]
fn compact_and_minimal_layouts_shed_modules_for_narrow_terminals() {
    let flat = |pieces: &[Piece]| ids(pieces).join(" ");
    let theme = crate::find_theme(crate::DEFAULT_THEME).unwrap().colors;
    let full = ContentPreset::Full.apply(&Preset::Goatty.apply(&PromptSettings::default(), Some(&theme)));
    let compact = flat(&full.layout_compact().left);
    assert!(compact.contains("os") && compact.contains("directory") && compact.contains("git_branch"), "{compact}");
    assert!(!compact.contains("time") && !compact.contains("rust") && !compact.contains("FILL"), "{compact}");
    let minimal = flat(&full.layout_minimal().left);
    assert!(minimal.contains("directory") && !minimal.contains("os") && !minimal.contains("git_branch"), "{minimal}");
    assert!(minimal.ends_with("BR CHAR"), "{minimal}");

    // When all modules are on the left, compact sheds tools and keeps directory + git.
    let all_left = ContentPreset::AllLeft.apply(&Preset::Goatty.apply(&PromptSettings::default(), Some(&theme)));
    let compact_left = flat(&all_left.layout_compact().left);
    assert!(compact_left.contains("directory") && compact_left.contains("git_branch"), "{compact_left}");
    assert!(!compact_left.contains("rust") && !compact_left.contains("python"), "{compact_left}");
}
