//! How a host looks in every goatty: its icon and color. The host keeps it
//! (`look.json`), whoever changes it last wins, and clients keep a copy
//! ([`Looks`]) for lists that show hosts which are off.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::Paths;

/// The icons a host can have, by the name that's stored and sent, with what
/// they're called. Names are for good: other versions of goatty know them.
/// Add new ones at the end of their group; an unknown one shows as the
/// default.
pub const ICONS: &[(&str, &str)] = &[
    ("laptop", "Laptop"),
    ("monitor", "Desktop"),
    ("pc-case", "Tower"),
    ("server", "Server"),
    ("cloud", "Cloud"),
    ("house", "Home"),
    ("briefcase", "Work"),
    ("database", "Database"),
    ("hard-drive", "Storage"),
    ("cpu", "Board"),
    ("router", "Router"),
    ("container", "Container"),
    ("globe", "Web"),
    ("shield", "Secure"),
    ("flask-conical", "Lab"),
    ("code", "Development"),
    ("bot", "Agents"),
    ("gamepad-2", "Gaming"),
    ("tv", "Media"),
    ("printer", "Printer"),
    ("camera", "Camera"),
    ("music", "Music"),
    ("rocket", "Production"),
    ("star", "Favorite"),
    ("linux", "Linux"),
    ("command", "Mac"),
];

/// Whether this goatty has the icon `name`.
pub fn is_icon(name: &str) -> bool {
    ICONS.iter().any(|(n, _)| *n == name)
}

/// The icon of a host nobody chose one for, from its system.
pub fn default_icon(os: &str) -> &'static str {
    match os {
        "macos" => "command",
        "windows" => "monitor",
        _ => "server",
    }
}

/// A host's icon and color, as it keeps and sends them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostLook {
    /// One of [`ICONS`]; `None`: the default for its system.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// As `tabs.host_colors` spells it (`blue`, `#rrggbb`); `None`: each
    /// goatty's own choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// When it was chosen, in Unix milliseconds. The newest wins; 0: never.
    pub updated_ms: u64,
}

impl HostLook {
    /// Its icon, if this goatty has it.
    pub fn icon(&self) -> Option<&'static str> {
        let icon = self.icon.as_deref()?;
        ICONS.iter().find(|(n, _)| *n == icon).map(|(n, _)| *n)
    }

    /// This look, chosen now: newer than `self` even if a clock is behind.
    pub fn changed(&self, icon: Option<String>, color: Option<String>) -> Self {
        Self { icon, color, updated_ms: now_ms().max(self.updated_ms + 1) }
    }

    /// Short words only: other goattys show and store them.
    fn tidy(mut self) -> Self {
        let word = |s: &String| !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '#'));
        self.icon = self.icon.filter(word);
        self.color = self.color.filter(word);
        self
    }
}

/// `ServerMsg::HostLook` (v22) as JSON: whose look it is, and the look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookMsg {
    /// The host's public key.
    pub key: String,
    pub look: HostLook,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

static WRITING: Mutex<()> = Mutex::new(());

/// This host's look.
pub fn own(paths: &Paths) -> HostLook {
    crate::read_json::<HostLook>(&paths.look()).map(HostLook::tidy).unwrap_or_default()
}

/// Take `look` as this host's if it's newer. Returns the one it has now, and
/// whether that changed.
pub fn set_own(paths: &Paths, look: HostLook) -> Result<(HostLook, bool)> {
    let _writing = WRITING.lock();
    let (old, mut look) = (own(paths), look.tidy());
    // A time far in the future (a wrong clock) would keep others from
    // changing it.
    look.updated_ms = look.updated_ms.min((now_ms() + 60_000).max(old.updated_ms + 1));
    if look.updated_ms <= old.updated_ms {
        return Ok((old, false));
    }
    crate::write_atomic(&paths.look(), &serde_json::to_vec_pretty(&look)?, 0o600)?;
    Ok((look, true))
}

/// What a client knows of its hosts' looks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Looks {
    /// By the host's public key.
    pub hosts: BTreeMap<String, HostLook>,
    /// The key behind each name the client reaches a host by.
    pub names: BTreeMap<String, String>,
}

impl Looks {
    pub fn load(path: &Path) -> Self {
        crate::read_json(path).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::write_atomic(path, &serde_json::to_vec_pretty(self)?, 0o600)
    }

    /// The look of the host reached as `name`.
    pub fn named(&self, name: &str) -> Option<&HostLook> {
        self.hosts.get(self.names.get(name)?)
    }

    /// The host reached as `name` said how it looks. Returns whether
    /// something changed here, and the look to send it when the one chosen
    /// here meanwhile is newer.
    pub fn heard(&mut self, name: &str, msg: &LookMsg) -> (bool, Option<HostLook>) {
        let mut changed = self.names.insert(name.into(), msg.key.clone()).as_ref() != Some(&msg.key);
        // What was chosen under its name before its key was known.
        if let Some(early) = self.hosts.remove(&early_key(name)) {
            changed = true;
            let entry = self.hosts.entry(msg.key.clone()).or_default();
            if early.updated_ms > entry.updated_ms {
                *entry = early;
            }
        }
        let theirs = msg.look.clone().tidy();
        let ours = self.hosts.get(&msg.key);
        match ours {
            // The same look with another time is the host's correction of it.
            Some(o) if o.updated_ms > theirs.updated_ms && (&o.icon, &o.color) != (&theirs.icon, &theirs.color) => {
                return (changed, Some(o.clone()));
            }
            Some(o) if *o == theirs => return (changed, None),
            None if theirs == HostLook::default() => return (changed, None),
            _ => {}
        }
        self.hosts.insert(msg.key.clone(), theirs);
        (true, None)
    }

    /// Choose the look of the host reached as `name`. Returns it, to be sent.
    pub fn choose(&mut self, name: &str, icon: Option<String>, color: Option<String>) -> HostLook {
        let key = self.names.entry(name.into()).or_insert_with(|| early_key(name)).clone();
        let look = self.hosts.get(&key).cloned().unwrap_or_default().changed(icon, color);
        self.hosts.insert(key, look.clone());
        look
    }
}

/// Stands in for the key of a host that never said it (an older goattyd).
fn early_key(name: &str) -> String {
    format!("name:{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(icon: &str, updated_ms: u64) -> HostLook {
        HostLook { icon: Some(icon.into()), color: None, updated_ms }
    }

    #[test]
    fn the_newest_look_stays_and_a_wrong_clock_doesnt_lock_it() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().join("tailnet"));
        assert_eq!(own(&paths), HostLook::default());
        assert!(set_own(&paths, look("server", 10)).unwrap().1);
        let (now, changed) = set_own(&paths, look("cloud", 9)).unwrap();
        assert_eq!((now.icon(), changed), (Some("server"), false));
        assert!(set_own(&paths, look("cloud", u64::MAX)).unwrap().1);
        assert!(own(&paths).updated_ms <= now_ms() + 60_000);
        let next = own(&paths).changed(Some("house".into()), Some("blue".into()));
        assert!(set_own(&paths, next).unwrap().1);
        assert_eq!(own(&paths).icon(), Some("house"));
        // Nothing but short words gets in.
        let odd = HostLook { icon: Some("../../x".into()), color: Some("a".repeat(99)), updated_ms: now_ms() + 50_000 };
        let odd = own(&paths).changed(odd.icon, odd.color);
        let (now, _) = set_own(&paths, odd).unwrap();
        assert_eq!((now.icon, now.color), (None, None));
        // One from a newer goatty is kept, but not shown.
        assert_eq!(look("hologram", 1).icon(), None);
    }

    #[test]
    fn clients_keep_looks_and_send_what_was_chosen_while_away() {
        let mut l = Looks::default();
        let msg = |look| LookMsg { key: "k".into(), look };
        // Nobody chose anything: only the name is learned.
        assert_eq!(l.heard("pi", &msg(HostLook::default())), (true, None));
        assert_eq!(l.named("pi"), None);
        assert_eq!(l.heard("pi", &msg(look("server", 5))), (true, None));
        assert_eq!(l.heard("pi", &msg(look("server", 5))), (false, None));
        // The same host by another name.
        assert_eq!(l.heard("pi.ts.net", &msg(look("server", 5))), (true, None));
        assert_eq!(l.named("pi.ts.net").unwrap().icon(), Some("server"));
        // Chosen while it was away: sent when it's back, unless it has a newer one.
        let mine = l.choose("pi", Some("cloud".into()), None);
        assert_eq!(l.heard("pi", &msg(look("server", 5))), (false, Some(mine.clone())));
        let newer = look("house", mine.updated_ms + 1);
        assert_eq!(l.heard("pi", &msg(newer.clone())), (true, None));
        assert_eq!(l.named("pi"), Some(&newer));
        // Chosen before the host ever said its key.
        let early = l.choose("old", Some("tv".into()), None);
        assert_eq!(l.heard("old", &LookMsg { key: "k2".into(), look: HostLook::default() }), (true, Some(early)));
        assert_eq!(l.named("old").unwrap().icon(), Some("tv"));
        assert_eq!(l.hosts.len(), 2);
    }
}
