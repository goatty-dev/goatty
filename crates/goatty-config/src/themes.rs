//! The theme library: built-in themes plus user themes stored as
//! `$XDG_CONFIG_HOME/goatty/themes/<id>.json`:
//!
//! ```json
//! { "name": "My Night", "colors": { "foreground": "#c0caf5", "background": "#1a1b26",
//!   "cursor": "#c0caf5", "selection_foreground": "#c0caf5", "selection_background": "#283457",
//!   "accent": "#7aa2f7", "ansi": ["#15161e", "...16 colors..."] } }
//! ```
//!
//! A user theme with a built-in's id replaces that built-in. The settings
//! window's theme editor and `goatty theme import` write these files. A
//! copy of a built-in made in the editor names it in `based_on` (for "Reset
//! to …").
//!
//! On Omarchy there's one more, `omarchy`: the desktop's theme
//! (the `omarchy` module).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::omarchy::{self, OMARCHY_THEME};
use crate::store::{self, Issue};
use crate::theme::{DEFAULT_THEME, THEMES, ThemeColors, ThemeSettings, find_theme};

/// The on-disk form of a user theme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeFile {
    pub name: String,
    pub colors: ThemeColors,
    /// The theme this one was copied from (the editor's "Reset to …").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<String>,
}

impl ThemeFile {
    /// The file's text: pretty JSON with a final newline.
    pub fn to_text(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("json");
        text.push('\n');
        text
    }
}

/// A theme available to pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeEntry {
    pub id: String,
    pub name: String,
    pub colors: ThemeColors,
    /// From `themes/` (editable, deletable).
    pub user: bool,
    /// A user theme copied from another theme (its id).
    pub based_on: Option<String>,
}

impl ThemeEntry {
    /// This theme as a file (`name`, `colors`, `based_on`).
    pub fn file(&self) -> ThemeFile {
        ThemeFile { name: self.name.clone(), colors: self.colors, based_on: self.based_on.clone() }
    }

    /// The desktop's own theme: its colors change when the desktop's do.
    pub fn from_desktop(&self) -> bool {
        !self.user && self.id == OMARCHY_THEME
    }
}

#[derive(Debug, Clone, Default)]
pub struct ThemeLibrary {
    /// Where user themes live (`None`: no `$HOME`).
    pub dir: Option<PathBuf>,
    pub user: Vec<ThemeEntry>,
    /// The home directory whose Omarchy theme is offered (`None`: don't look).
    home: Option<PathBuf>,
    /// Omarchy's current theme, on a desktop that has one.
    omarchy: Option<ThemeEntry>,
    /// Theme files that couldn't be read.
    pub issues: Vec<Issue>,
}

/// `$XDG_CONFIG_HOME/goatty/themes`.
pub fn themes_dir() -> Option<PathBuf> {
    crate::config_dir().map(|d| d.join("themes"))
}

/// A file-name-safe id from a theme name: lowercase, `-` between words.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "theme".into() } else { out }
}

impl ThemeLibrary {
    /// Built-ins, the themes in [`themes_dir`] and the desktop's.
    pub fn load_default() -> Self {
        let lib = match themes_dir() {
            Some(d) => Self::load(&d),
            None => Self::default(),
        };
        match omarchy::home() {
            Some(home) => lib.with_desktop(&home),
            None => lib,
        }
    }

    /// Add the theme of the Omarchy desktop in `home`, if there's one.
    pub fn with_desktop(mut self, home: &Path) -> Self {
        self.home = Some(home.to_path_buf());
        match omarchy::load(home) {
            Some(Ok(theme)) => self.omarchy = Some(theme),
            Some(Err(issue)) => self.issues.push(issue),
            None => {}
        }
        self
    }

    /// Read everything again. While Omarchy's theme can't be read, the last
    /// one stays: version 3 deletes the old theme before it moves the new one
    /// in place, and that moment must not show the default theme.
    pub fn reload(&self) -> Self {
        let mut lib = self.dir.as_deref().map(Self::load).unwrap_or_default();
        if let Some(home) = &self.home {
            lib = lib.with_desktop(home);
            if lib.omarchy.is_none() && omarchy::installed(home) {
                lib.omarchy = self.omarchy.clone();
            }
        }
        lib
    }

    /// Built-ins plus the `*.json` themes in `dir` (a missing dir is fine).
    pub fn load(dir: &Path) -> Self {
        let mut lib = Self { dir: Some(dir.to_path_buf()), ..Self::default() };
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        files.sort();
        for path in files {
            let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let parsed = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<ThemeFile>(&t).map_err(|e| e.to_string()));
            match parsed {
                Ok(f) => lib.user.push(ThemeEntry { id, name: f.name, colors: f.colors, user: true, based_on: f.based_on }),
                Err(e) => lib.issues.push(Issue::new(format!("themes/{id}.json"), format!("not a goatty theme ({e}); skipped"))),
            }
        }
        lib
    }

    /// Colors in the user theme files that read with a loss (see
    /// [`crate::colorspace::lossy_colors`]), for `goatty settings validate`.
    pub fn lossy_colors(&self) -> Vec<Issue> {
        let Some(dir) = &self.dir else { return Vec::new() };
        let mut out = Vec::new();
        for t in &self.user {
            let file = format!("themes/{}.json", t.id);
            let Ok(text) = std::fs::read_to_string(dir.join(format!("{}.json", t.id))) else { continue };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
            if let Some(colors) = v.get("colors") {
                out.extend(
                    crate::colorspace::lossy_colors(colors, "colors")
                        .into_iter()
                        .map(|(path, what)| Issue::new(&file, format!("{path}: {what}"))),
                );
            }
        }
        out
    }

    /// Every theme: the desktop's, built-ins (both replaced by a user theme
    /// of the same id), then the other user themes.
    pub fn all(&self) -> Vec<ThemeEntry> {
        let mut v: Vec<ThemeEntry> = self.omarchy.iter().filter(|o| !self.user.iter().any(|u| u.id == o.id)).cloned().collect();
        v.extend(THEMES.iter().map(|t| {
            self.user.iter().find(|u| u.id == t.id).cloned().unwrap_or(ThemeEntry {
                id: t.id.into(),
                name: t.name.into(),
                colors: t.colors,
                user: false,
                based_on: None,
            })
        }));
        v.extend(self.user.iter().filter(|u| find_theme(&u.id).is_none()).cloned());
        v
    }

    pub fn get(&self, id: &str) -> Option<ThemeEntry> {
        self.user.iter().chain(&self.omarchy).find(|t| t.id == id).cloned().or_else(|| {
            find_theme(id).map(|t| ThemeEntry { id: t.id.into(), name: t.name.into(), colors: t.colors, user: false, based_on: None })
        })
    }

    /// The colors to use: the active theme (by appearance when following
    /// the system) with the overrides applied. An unknown id falls back to
    /// the default theme and comes back as an issue.
    pub fn resolve(&self, s: &ThemeSettings, system_dark: bool) -> (ThemeColors, Option<Issue>) {
        let id = s.active_id(system_dark);
        let field = match (s.follow_system, system_dark) {
            (false, _) => "theme.name",
            (true, true) => "theme.dark",
            (true, false) => "theme.light",
        };
        let (base, issue) = match self.get(id) {
            Some(t) => (t.colors, None),
            None => (find_theme(DEFAULT_THEME).expect("default theme").colors, Some(unknown(field, id))),
        };
        let colors = match s.overrides_for(id) {
            Some(o) => o.apply(base),
            None => base,
        };
        (colors, issue)
    }

    /// Every theme `s` names that doesn't exist: `theme.name`, or both
    /// `theme.light` and `theme.dark` when following the system (the one
    /// not in use now too, before the desktop switches to it).
    pub fn check(&self, s: &ThemeSettings) -> Vec<Issue> {
        let fields: &[(&str, &str)] =
            if s.follow_system { &[("theme.light", &s.light), ("theme.dark", &s.dark)] } else { &[("theme.name", &s.name)] };
        fields.iter().filter(|(_, id)| self.get(id).is_none()).map(|(field, id)| unknown(field, id)).collect()
    }

    /// An id for a new theme called `name` that doesn't clash with existing
    /// themes (built-in or user).
    pub fn unique_id(&self, name: &str) -> String {
        let base = slugify(name);
        let taken = |id: &str| self.get(id).is_some();
        if !taken(&base) {
            return base;
        }
        (2..).map(|n| format!("{base}-{n}")).find(|id| !taken(id)).expect("unbounded")
    }

    /// A name for a copy of `name` that no theme has yet: "Nord (custom)",
    /// then "Nord (custom 2)", … for `tag` "custom". Names compare
    /// ignoring case.
    pub fn copy_name(&self, name: &str, tag: &str) -> String {
        let names: Vec<String> = self.all().into_iter().map(|t| t.name.to_lowercase()).collect();
        let taken = |n: &str| names.contains(&n.to_lowercase());
        let first = format!("{name} ({tag})");
        if !taken(&first) {
            return first;
        }
        (2..).map(|n| format!("{name} ({tag} {n})")).find(|n| !taken(n)).expect("unbounded")
    }

    /// Write `themes/<id>.json` (replacing it if present). Returns its path.
    pub fn save(&self, id: &str, name: &str, colors: &ThemeColors) -> std::io::Result<PathBuf> {
        self.save_file(id, &ThemeFile { name: name.into(), colors: *colors, based_on: None })
    }

    /// Write `file` as `themes/<id>.json` (replacing it if present). Returns its path.
    pub fn save_file(&self, id: &str, file: &ThemeFile) -> std::io::Result<PathBuf> {
        let dir = self.dir.as_ref().ok_or_else(|| std::io::Error::other("no $HOME: nowhere to store themes"))?;
        let path = dir.join(format!("{}.json", slugify(id)));
        store::write_text(&path, &file.to_text())?;
        Ok(path)
    }

    /// Where `themes/<id>.json` is (whether or not it exists).
    pub fn path_of(&self, id: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(format!("{}.json", slugify(id))))
    }

    /// Remove a user theme. Returns whether it existed.
    pub fn delete(&self, id: &str) -> std::io::Result<bool> {
        let Some(dir) = &self.dir else { return Ok(false) };
        match std::fs::remove_file(dir.join(format!("{id}.json"))) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Cheap change detection for polling the themes directory and the
    /// desktop's theme.
    pub fn stamp(&self) -> Vec<(PathBuf, store::FileStamp)> {
        let mut v: Vec<(PathBuf, store::FileStamp)> = self
            .dir
            .iter()
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flatten()
            .flatten()
            .map(|e| e.path())
            .chain(self.home.iter().flat_map(|h| omarchy::watched(h)))
            .map(|p| (p.clone(), store::FileStamp::of(&p)))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }
}

/// The problem with a setting that names a theme there isn't.
fn unknown(field: &str, id: &str) -> Issue {
    let what = if id == OMARCHY_THEME { "there's no Omarchy theme on this computer".into() } else { format!("unknown theme {id:?}") };
    Issue::new(field, format!("{what}; using the default"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Color, ColorSlot};

    #[test]
    fn slugs() {
        assert_eq!(slugify("My Night Theme!"), "my-night-theme");
        assert_eq!(slugify("  Tokyo  Night (Storm) "), "tokyo-night-storm");
        assert_eq!(slugify("???"), "theme");
    }

    #[test]
    fn check_reports_every_unknown_theme() {
        let lib = ThemeLibrary::default();
        let mut s = ThemeSettings::default();
        assert!(lib.check(&s).is_empty());
        s.follow_system = false;
        s.name = "nope".into();
        s.dark = "also-nope".into();
        assert_eq!(lib.check(&s).iter().map(|i| i.path.as_str()).collect::<Vec<_>>(), ["theme.name"]);
        s.follow_system = true;
        assert_eq!(lib.check(&s).iter().map(|i| i.path.as_str()).collect::<Vec<_>>(), ["theme.dark"], "the unused one too");
    }

    #[test]
    fn user_themes_load_save_shadow_and_resolve() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("themes");
        let lib = ThemeLibrary::load(&dir);
        assert!(lib.user.is_empty() && lib.issues.is_empty());
        assert_eq!(lib.all().len(), THEMES.len());

        let mut colors = find_theme("nord").unwrap().colors;
        colors.background = Color(0x000000);
        colors.accent = Some(Color(0xa3be8c));
        lib.save("my-nord", "My Nord", &colors).unwrap();
        lib.save("dracula", "Dracula (mine)", &colors).unwrap();
        std::fs::write(dir.join("broken.json"), "{\"name\": 1}").unwrap();

        let lib = ThemeLibrary::load(&dir);
        assert_eq!(lib.user.len(), 2);
        assert_eq!(lib.issues.len(), 1);
        let all = lib.all();
        assert_eq!(all.len(), THEMES.len() + 1, "dracula replaced, my-nord added");
        assert!(all.iter().find(|t| t.id == "dracula").unwrap().user);
        assert_eq!(lib.unique_id("My Nord"), "my-nord-2");
        assert_eq!(lib.unique_id("Nord"), "nord-2");
        assert_eq!(lib.unique_id("Fresh"), "fresh");

        let s = ThemeSettings { name: "my-nord".into(), ..Default::default() };
        let (c, issue) = lib.resolve(&s, true);
        assert_eq!(c.background, Color(0));
        assert_eq!(c.accent, Some(Color(0xa3be8c)));
        assert_eq!(c.accent(), Color(0xa3be8c));
        assert!(issue.is_none());

        let s = ThemeSettings { follow_system: true, light: "nope".into(), ..Default::default() };
        let (c, issue) = lib.resolve(&s, false);
        assert_eq!(issue.unwrap().path, "theme.light");
        assert_eq!(c, find_theme(DEFAULT_THEME).unwrap().colors);

        assert!(lib.delete("my-nord").unwrap());
        assert!(!lib.delete("my-nord").unwrap());
    }

    #[test]
    fn follows_the_omarchy_theme() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, dir) = (tmp.path(), tmp.path().join("themes"));
        let s = ThemeSettings { name: OMARCHY_THEME.into(), ..Default::default() };

        // Not on Omarchy: no such theme, and a setting that names it says so.
        let lib = ThemeLibrary::load(&dir).with_desktop(home);
        assert_eq!(lib.all().len(), THEMES.len());
        assert!(lib.issues.is_empty());
        assert!(lib.check(&s)[0].to_string().contains("no Omarchy theme"), "{:?}", lib.check(&s));

        // Omarchy sets a theme.
        let current = home.join(".local/state/omarchy/current");
        let set = |name: &str, colors: &str| {
            std::fs::create_dir_all(current.join("theme")).unwrap();
            std::fs::write(current.join("theme/colors.toml"), colors).unwrap();
            std::fs::write(current.join("theme.name"), name).unwrap();
        };
        let before = lib.stamp();
        set("tokyo-night", crate::omarchy::tests::V4);
        assert_ne!(lib.stamp(), before);
        let lib = lib.reload();
        let first = &lib.all()[0];
        assert!(first.from_desktop() && first.id == OMARCHY_THEME);
        assert!(lib.check(&s).is_empty());
        assert_eq!(lib.resolve(&s, true).0.background, Color(0x1a1b26));

        // Another one: noticed, and in use after a reload.
        let before = lib.stamp();
        assert_eq!(lib.stamp(), before);
        set("another-night", &crate::omarchy::tests::V4.replace("#1a1b26", "#000011"));
        assert_ne!(lib.stamp(), before);
        let lib = lib.reload();
        assert_eq!(lib.resolve(&s, true).0.background, Color(0x000011));

        // Halfway through a switch, or with a broken file, the last one stays.
        std::fs::remove_dir_all(current.join("theme")).unwrap();
        let lib = lib.reload();
        assert!(lib.issues.is_empty());
        assert_eq!(lib.resolve(&s, true).0.background, Color(0x000011));
        set("broken", "background = \"#ffffff\"");
        let lib = lib.reload();
        assert_eq!(lib.issues.len(), 1);
        assert_eq!(lib.resolve(&s, true).0.background, Color(0x000011));

        // A user theme with its id replaces it, as with the built-in ones.
        lib.save(OMARCHY_THEME, "Mine", &find_theme("nord").unwrap().colors).unwrap();
        let lib = lib.reload();
        assert_eq!(lib.all().iter().filter(|t| t.id == OMARCHY_THEME).count(), 1);
        assert!(!lib.get(OMARCHY_THEME).unwrap().from_desktop());

        // Omarchy is gone.
        lib.delete(OMARCHY_THEME).unwrap();
        std::fs::remove_dir_all(home.join(".local/state/omarchy")).unwrap();
        assert!(lib.reload().get(OMARCHY_THEME).is_none());

        // Version 3 keeps it below ~/.config.
        let v3 = home.join(".config/omarchy/current/theme");
        std::fs::create_dir_all(&v3).unwrap();
        std::fs::write(v3.join("colors.toml"), crate::omarchy::tests::V4).unwrap();
        assert!(lib.reload().get(OMARCHY_THEME).unwrap().from_desktop());
    }

    #[test]
    fn copies_get_a_free_name_and_remember_their_source() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("themes");
        let lib = ThemeLibrary::load(&dir);
        assert_eq!(lib.copy_name("Nord", "custom"), "Nord (custom)");
        let nord = lib.get("nord").unwrap();
        let name = lib.copy_name(&nord.name, "custom");
        let file = ThemeFile { name: name.clone(), colors: nord.colors, based_on: Some("nord".into()) };
        lib.save_file(&lib.unique_id(&name), &file).unwrap();

        let lib = ThemeLibrary::load(&dir);
        let copy = lib.get("nord-custom").unwrap();
        assert_eq!((copy.name.as_str(), copy.based_on.as_deref(), copy.user), ("Nord (custom)", Some("nord"), true));
        assert_eq!(lib.copy_name("Nord", "custom"), "Nord (custom 2)");
        assert_eq!(lib.copy_name("nord", "custom"), "nord (custom 2)", "names compare ignoring case");
        assert_eq!(lib.unique_id(&lib.copy_name("Nord", "custom")), "nord-custom-2");

        // Files from before `based_on` (and imports) load without it.
        lib.save("plain", "Plain", &nord.colors).unwrap();
        assert!(!std::fs::read_to_string(dir.join("plain.json")).unwrap().contains("based_on"));
        assert_eq!(ThemeLibrary::load(&dir).get("plain").unwrap().based_on, None);
    }

    #[test]
    fn resolve_applies_overrides_per_theme() {
        let lib = ThemeLibrary::default();
        let mut s = ThemeSettings { follow_system: true, dark: "nord".into(), light: "solarized-light".into(), ..Default::default() };
        s.set_override("nord", ColorSlot::Background, Some(Color(0x111111)));
        s.set_override("solarized-light", ColorSlot::Accent, Some(Color(0x222222)));

        let (dark, _) = lib.resolve(&s, true);
        assert_eq!(dark.background, Color(0x111111));
        assert_eq!(dark.accent, None);

        let (light, _) = lib.resolve(&s, false);
        assert_eq!(light.background, find_theme("solarized-light").unwrap().colors.background);
        assert_eq!(light.accent, Some(Color(0x222222)));

        // Switching fixed theme doesn't carry over nord's or solarized-light's overrides.
        s.follow_system = false;
        s.name = "dracula".into();
        let (dracula, _) = lib.resolve(&s, true);
        assert_eq!(dracula, find_theme("dracula").unwrap().colors);
    }
}
