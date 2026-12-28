//! Themes of the user's own, and settings that come from or go to another
//! goatty: a backup file, or the desktop client on a computer.

use goatty_client::Connection;
use goatty_config::themes::ThemeFile;
use goatty_config::{ClientSettings, Color, ColorSlot, HostSettings, ThemeColors, ThemeLibrary, ThemeSettings, profile, theme_import};
use serde_json::Value;

use crate::CoreError;
use crate::settings::{Mobile, Store};
use crate::setup::first_line;
use crate::setup::lists::sentence;

/// A color of a theme, for the editor.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ThemeSlot {
    pub label: String,
    /// `0xAARRGGBB`
    pub color: u32,
    /// Too close to what it's read on.
    pub hard_to_read: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ThemeDraft {
    /// Empty: a new one.
    pub id: String,
    pub name: String,
    pub based_on: Option<String>,
    /// In [`theme_slots`]' order.
    pub colors: Vec<u32>,
}

fn colors_of(slots: &[u32]) -> ThemeColors {
    let mut t = ThemeSettings::default().colors();
    for (slot, c) in ColorSlot::all().into_iter().zip(slots) {
        // The accent is the theme's blue unless it's another color.
        t.set(slot, Color(c & 0xff_ffff));
    }
    if t.accent == Some(t.ansi[4]) {
        t.accent = None;
    }
    t
}

fn slots_of(t: &ThemeColors) -> Vec<u32> {
    ColorSlot::all().into_iter().map(|s| 0xff00_0000 | t.get(s).0).collect()
}

fn luminance(c: Color) -> f32 {
    let (r, g, b) = c.rgb();
    let f = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
}

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The colors of a theme by their names.
#[uniffi::export]
pub fn theme_slots(colors: Vec<u32>) -> Vec<ThemeSlot> {
    let t = colors_of(&colors);
    let slot = |s: ColorSlot| ThemeSlot {
        label: s.label(),
        color: 0xff00_0000 | t.get(s).0,
        hard_to_read: s
            .contrast_checks()
            .iter()
            .any(|c| c.edited_is_text && c.min.is_some_and(|m| contrast(t.get(s), t.get(c.against)) < m)),
    };
    ColorSlot::all().into_iter().map(slot).collect()
}

/// A color as somebody writes it: `#ff8800`, `rgb(…)`, a name.
#[uniffi::export]
pub fn parse_color(text: &str) -> Option<u32> {
    let text = text.trim();
    let hex = matches!(text.len(), 3 | 6) && text.chars().all(|c| c.is_ascii_hexdigit());
    let c = if hex { Color::parse(&format!("#{text}")) } else { Color::parse(text) };
    c.map(|c| 0xff00_0000 | c.0)
}

/// What a backup file has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BackupContents {
    pub app: bool,
    pub host: bool,
    /// What in it isn't understood.
    pub problems: Vec<String>,
}

/// goatty's settings on a computer that could be used here too.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DesktopSettings {
    pub theme: String,
    /// Shortcuts that aren't goatty's defaults.
    pub shortcuts: u32,
    pub commands: u32,
}

impl Store {
    /// Returns the theme's id.
    pub fn save_theme(&mut self, d: &ThemeDraft) -> Result<String, String> {
        let name = d.name.trim();
        if name.is_empty() {
            return Err("It needs a name.".into());
        }
        let id = if d.id.is_empty() { self.themes.unique_id(name) } else { d.id.clone() };
        let file = ThemeFile { name: name.into(), colors: colors_of(&d.colors), based_on: d.based_on.clone() };
        self.themes.save_file(&id, &file).map_err(|e| format!("Couldn't save the theme: {e}"))?;
        // Older settings changed single colors of a theme; the file has all.
        self.client.theme.clear_overrides(&id);
        self.reload_themes();
        Ok(id)
    }

    pub fn theme_draft(&self, id: &str) -> Option<ThemeDraft> {
        let t = self.themes.get(id)?;
        let colors = match self.client.theme.overrides_for(id) {
            Some(o) => o.apply(t.colors),
            None => t.colors,
        };
        let colors = slots_of(&colors);
        Some(if t.user {
            ThemeDraft { id: t.id, name: t.name, based_on: t.based_on, colors }
        } else {
            ThemeDraft { id: String::new(), name: self.themes.copy_name(&t.name, "mine"), based_on: Some(t.id), colors }
        })
    }

    pub fn delete_theme(&mut self, id: &str) -> Result<(), String> {
        let based_on = self.themes.get(id).and_then(|t| t.based_on);
        self.themes.delete(id).map_err(|e| e.to_string())?;
        self.reload_themes();
        // Whoever used it gets the one it was made from.
        let usual = ThemeSettings::default();
        let next = |usual: &str| based_on.clone().filter(|b| self.themes.get(b).is_some()).unwrap_or_else(|| usual.into());
        let t = &mut self.client.theme;
        for (at, usual) in [(&mut t.name, &usual.name), (&mut t.light, &usual.light), (&mut t.dark, &usual.dark)] {
            if at == id && self.themes.get(id).is_none() {
                *at = next(usual);
            }
        }
        Ok(())
    }

    /// Add the themes in a file of goatty's or of another terminal. Returns
    /// their ids.
    pub fn import_themes(&mut self, text: &str, name: &str) -> Result<Vec<String>, String> {
        let found = theme_import::import(text, name).map_err(|e| sentence(&e))?;
        let mut ids = Vec::new();
        for t in found {
            let id = self.themes.unique_id(&t.name);
            self.themes.save(&id, &t.name, &t.colors).map_err(|e| format!("Couldn't save the theme: {e}"))?;
            self.reload_themes();
            ids.push(id);
        }
        Ok(ids)
    }

    pub fn export_theme(&self, id: &str) -> Option<String> {
        self.themes.get(id).map(|t| t.file().to_text())
    }

    fn reload_themes(&mut self) {
        self.themes = ThemeLibrary::load(&self.dir.join("themes"));
    }

    pub fn theme_colors(&self) -> ThemeColors {
        self.colors()
    }

    pub fn edit_client<T>(&mut self, f: impl FnOnce(&mut ClientSettings) -> T) -> T {
        f(&mut self.client)
    }

    /// One file with the app's settings and those of a host. goatty on a
    /// computer reads it too.
    pub fn export(&self, host: Option<&HostSettings>) -> String {
        let text = profile::export(&self.client, host.unwrap_or(&HostSettings::default()));
        let Ok(Value::Object(mut all)) = serde_json::from_str(&text) else { return text };
        if host.is_none() {
            all.remove("host");
        }
        all.insert("mobile".into(), serde_json::to_value(&self.mobile).unwrap_or_default());
        serde_json::to_string_pretty(&all).unwrap_or(text)
    }

    /// The app's part of a backup.
    pub fn import(&mut self, text: &str) -> Result<(), String> {
        let (client, _) = read(text)?;
        if let Some(c) = client {
            (self.client, self.unknown) = (c.value, c.unknown);
        }
        let mobile = serde_json::from_str::<Value>(text).ok().and_then(|v| serde_json::from_value::<Mobile>(v.get("mobile")?.clone()).ok());
        if let Some(m) = mobile.filter(|m| m.keys.check().is_ok()) {
            // Whether the app is locked is this phone's.
            self.mobile = Mobile { app_lock: self.mobile.app_lock, pinned: self.mobile.pinned.clone(), ..m };
        }
        Ok(())
    }

    pub fn take_desktop(&mut self, d: ClientSettings, themes: Vec<(String, ThemeFile)>, theme: bool, shortcuts: bool, commands: bool) {
        if theme {
            for (id, t) in themes {
                if let Err(e) = self.themes.save_file(&id, &t) {
                    log::info!("keeping the theme {id}: {e}");
                }
            }
            self.reload_themes();
            self.client.theme = d.theme;
        }
        if shortcuts {
            self.client.keybindings = d.keybindings;
        }
        if commands {
            self.client.commands.custom.extend(d.commands.custom);
            self.client.commands.open_in.extend(d.commands.open_in);
        }
    }
}

fn read(text: &str) -> Result<profile::Imported, String> {
    profile::import(text).map_err(|e| {
        if e.contains("newer") { "This backup is from a newer goatty.".into() } else { "This isn't a backup of goatty's settings.".into() }
    })
}

pub(crate) fn contents(text: &str) -> Result<BackupContents, String> {
    let (client, host) = read(text)?;
    let problems = client.iter().flat_map(|c| c.issues.iter()).chain(host.iter().flat_map(|h| h.issues.iter()));
    Ok(BackupContents { problems: problems.map(|i| i.to_string()).collect(), app: client.is_some(), host: host.is_some() })
}

/// The host's part of a backup, with what's about the machine as `now` has it.
pub(crate) fn host_part(text: &str, now: &HostSettings) -> Result<Option<HostSettings>, String> {
    let Some(host) = read(text)?.1 else { return Ok(None) };
    let from = serde_json::to_value(now).map_err(|e| e.to_string())?;
    let mut to = serde_json::to_value(&host.value).map_err(|e| e.to_string())?;
    for path in HostSettings::MACHINE {
        let at = format!("/{}", path.replace('.', "/"));
        if let (Some(old), Some(new)) = (from.pointer(&at), to.pointer_mut(&at)) {
            *new = old.clone();
        }
    }
    serde_json::from_value(to).map(Some).map_err(|e| e.to_string())
}

/// goatty's settings on the computer behind `conn`, and the themes of the
/// user's own that they use. Blocks.
pub(crate) fn desktop(conn: &Connection) -> Result<(ClientSettings, Vec<(String, ThemeFile)>), CoreError> {
    let mac = conn.host().os == "macos";
    let windows = conn.host().os == "windows";
    let dirs: &[&str] = if windows {
        &["~/AppData/Roaming/goatty"]
    } else if mac {
        &["~/.config/goatty", "~/Library/Application Support/goatty"]
    } else {
        &["~/.config/goatty"]
    };
    let file =
        |dir: &str, name: &str| conn.read_file(&format!("{dir}/{name}"), 1 << 20).map(|(_, d)| String::from_utf8_lossy(&d).into_owned());
    let mut last = None;
    for dir in dirs {
        let text = match file(dir, "settings.json") {
            Ok(t) => t,
            Err(e) => {
                last = Some(e);
                continue;
            }
        };
        let c = goatty_config::store::parse::<ClientSettings>(&text).value;
        let used = [&c.theme.name, &c.theme.light, &c.theme.dark];
        let own = used.into_iter().filter(|id| goatty_config::find_theme(id).is_none() && goatty_config::themes::slugify(id) == **id);
        let theme = |id: &String| Some((id.clone(), serde_json::from_str(&file(dir, &format!("themes/{id}.json")).ok()?).ok()?));
        let mut themes: Vec<(String, ThemeFile)> = Vec::new();
        for t in own.filter_map(theme) {
            if themes.iter().all(|(id, _)| *id != t.0) {
                themes.push(t);
            }
        }
        return Ok((c, themes));
    }
    Err(match last {
        Some(e) if e.to_string().contains("cannot access") => "goatty on this computer has no settings of its own.".to_string().into(),
        Some(e) => first_line(e),
        None => CoreError::NotConnected,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("goatty-custom-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (Store::load(&dir), dir)
    }

    #[test]
    fn a_theme_of_ones_own() {
        let (mut s, dir) = store("theme");
        let first = s.themes()[0].id.clone();
        let mut d = s.theme_draft(&first).unwrap();
        assert!(d.id.is_empty() && d.based_on.as_ref() == Some(&first));
        assert_eq!(theme_slots(d.colors.clone()).len(), 22);
        // Text on its own color can't be read.
        d.colors[1] = d.colors[0];
        assert!(theme_slots(d.colors.clone())[1].hard_to_read);
        let id = s.save_theme(&d).unwrap();
        assert!(s.themes().iter().any(|t| t.id == id && t.own && t.foreground == d.colors[0]));
        s.edit_client(|c| c.theme.name = id.clone());
        s.delete_theme(&id).unwrap();
        assert_eq!(s.client().theme.name, first);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn colors_as_people_write_them() {
        assert_eq!(parse_color(" ff8800 "), Some(0xffff_8800));
        assert_eq!(parse_color("#f80"), Some(0xffff_8800));
        assert_eq!(parse_color("nope"), None);
    }

    #[test]
    fn a_backup_comes_back() {
        let (mut s, dir) = store("backup");
        let mut h = HostSettings::default();
        h.history.size = 5000;
        s.mobile.font_size = 17.0;
        s.edit_client(|c| c.terminal.cursor_blink = !c.terminal.cursor_blink);
        let blink = s.client().terminal.cursor_blink;
        let text = s.export(Some(&h));
        assert_eq!(contents(&text).unwrap(), BackupContents { app: true, host: true, problems: vec![] });
        assert!(!contents(&s.export(None)).unwrap().host);

        let (mut other, dir2) = store("backup2");
        other.import(&text).unwrap();
        assert_eq!((other.mobile.font_size, other.client().terminal.cursor_blink), (17.0, blink));
        // What's about the machine stays the machine's.
        let mut now = HostSettings::default();
        now.shell.path = vec!["~/bin".into()];
        let back = host_part(&text, &now).unwrap().unwrap();
        assert_eq!((back.history.size, back.shell.path), (5000, vec!["~/bin".to_string()]));
        assert!(contents("{}").is_err());
        let _ = (std::fs::remove_dir_all(dir), std::fs::remove_dir_all(dir2));
    }
}
