//! Plugins' `secret` settings on this host (#625): a password or token the
//! user enters once, kept in a file of its own instead of `host.json`, so
//! it never travels in the shared config, `goattyd settings show` or a
//! backup.
//!
//! ```text
//! $XDG_STATE_HOME/goatty/secrets/            0700
//!   <plugin>/                                0700
//!     <setting>                              0600, the value as entered
//! ```
//!
//! A plugin gets the file's path (`{setting}` in its templates), never the
//! value, and its script reads the file. Uninstalling the plugin removes
//! its secrets.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use goatty_plugin::Manifest;
use goatty_plugin::api::SecretStatus;
use goatty_plugin::manifest::SettingKind;
use goatty_plugin::schema::{self, Values};

use crate::dirs::Dirs;

/// The folder holding every plugin's secrets.
pub fn root(dirs: &Dirs) -> PathBuf {
    dirs.state.join("secrets")
}

/// A plugin id or setting id as a file name: they're checked by the
/// manifest's validation already; this keeps a bad one from leaving the folder.
fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Where secret `key` of plugin `plugin` is kept (whether or not it's set).
pub fn path(dirs: &Dirs, plugin: &str, key: &str) -> PathBuf {
    root(dirs).join(plugin).join(key)
}

pub fn is_set(dirs: &Dirs, plugin: &str, key: &str) -> bool {
    std::fs::metadata(path(dirs, plugin, key)).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Give `m`'s secret settings their files' paths as values.
pub fn fill(dirs: &Dirs, m: &Manifest, values: &mut Values) {
    schema::fill_secrets(m, values, |key| path(dirs, &m.id, key).display().to_string());
}

/// `m`'s secret settings and whether each is set here.
pub fn status(dirs: &Dirs, m: &Manifest) -> Vec<SecretStatus> {
    m.settings
        .iter()
        .filter(|s| s.kind == SettingKind::Secret)
        .map(|s| SecretStatus { setting: s.clone(), set: is_set(dirs, &m.id, &s.id) })
        .collect()
}

/// Make `dir` (and its parents) and limit it to this user.
fn private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("limiting {} to you", dir.display()))?;
    }
    Ok(())
}

/// Keep `value` as secret `key` of `m`, replacing what was there.
pub fn store(dirs: &Dirs, m: &Manifest, key: &str, value: &str) -> Result<()> {
    check_key(m, key)?;
    schema::check_secret(value).map_err(|e| anyhow::anyhow!("{} {key}: {e}", m.id))?;
    let root = root(dirs);
    private_dir(&root)?;
    let dir = root.join(&m.id);
    private_dir(&dir)?;
    let target = dir.join(key);
    let tmp = dir.join(format!(".{key}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let written = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp)?;
        f.write_all(value.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &target)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("writing {}", target.display()));
    }
    Ok(())
}

/// Forget secret `key` of `m`. Fine when it isn't set.
pub fn clear(dirs: &Dirs, m: &Manifest, key: &str) -> Result<()> {
    check_key(m, key)?;
    let p = path(dirs, &m.id, key);
    match std::fs::remove_file(&p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).with_context(|| format!("removing {}", p.display())),
        _ => Ok(()),
    }
}

/// Forget every secret of plugin `id` (it was uninstalled).
pub fn remove_plugin(dirs: &Dirs, id: &str) -> Result<()> {
    if !name_ok(id) {
        return Ok(());
    }
    let dir = root(dirs).join(id);
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).with_context(|| format!("removing {}", dir.display())),
        _ => Ok(()),
    }
}

fn check_key(m: &Manifest, key: &str) -> Result<()> {
    match m.setting(key) {
        Some(s) if s.kind == SettingKind::Secret && name_ok(&m.id) && name_ok(key) => Ok(()),
        Some(_) => bail!("{}'s setting {key:?} isn't a secret", m.name),
        None => bail!("{} has no setting {key:?}", m.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        goatty_plugin::manifest::parse(
            r#"
schema = 1
id = "upload"
name = "Upload"
version = "1.0.0"
summary = "Uploads"
publisher = "me"
[compat]
goatty = ">=0.0.1"
[[setting]]
id = "token"
label = "Token"
type = "secret"
[[setting]]
id = "server"
label = "Server"
type = "string"
"#,
            None,
        )
        .unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn kept_in_a_private_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let m = manifest();
        assert!(!status(&dirs, &m)[0].set);
        store(&dirs, &m, "token", "hunter2").unwrap();
        store(&dirs, &m, "token", "s3cret").unwrap();
        let p = path(&dirs, "upload", "token");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "s3cret");
        assert!(status(&dirs, &m)[0].set);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&p), 0o600);
            assert_eq!(mode(p.parent().unwrap()), 0o700);
            assert_eq!(mode(&root(&dirs)), 0o700);
        }
        let mut values = Values::new();
        fill(&dirs, &m, &mut values);
        assert_eq!(values["token"], p.display().to_string());
        assert!(store(&dirs, &m, "server", "x").unwrap_err().to_string().contains("isn't a secret"));
        assert!(store(&dirs, &m, "../x", "x").is_err());
        assert!(store(&dirs, &m, "token", "").is_err());
        clear(&dirs, &m, "token").unwrap();
        clear(&dirs, &m, "token").unwrap();
        assert!(!is_set(&dirs, "upload", "token"));
        store(&dirs, &m, "token", "x").unwrap();
        remove_plugin(&dirs, "upload").unwrap();
        assert!(!p.parent().unwrap().exists());
    }
}
