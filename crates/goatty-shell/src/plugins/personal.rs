//! Personal plugins on this host (#564): the ones the user writes
//! (`goattyd plugin create`, `reload`) and the ones the shared shell config
//! brings from their other hosts.
//!
//! A personal plugin in the shared config (`personal/<id>`) is a
//! [`Bundle`]: its files as text. A host that follows the shared config
//! writes it out to `shared-plugins/<id>/` ([`stage`]) and installs it from
//! there like any plugin, with a plan to review. Once someone approved a
//! bundle's exact files on this host ([`approve`], by its content digest),
//! the same files install again without asking.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use goatty_plugin::api::SHARED_SOURCE;
use goatty_plugin::manifest;
use goatty_plugin::personal::Bundle;

use super::Candidate;
use crate::Dirs;

/// How many approved digests a host remembers (the newest ones).
const MAX_APPROVED: usize = 256;

/// The content digests approved on this host, oldest first.
fn load_approved(dirs: &Dirs) -> Vec<String> {
    std::fs::read(dirs.shared_plugins_approved()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Whether someone approved exactly these files on this host.
pub fn approved(dirs: &Dirs, digest: &str) -> bool {
    load_approved(dirs).iter().any(|d| d == digest)
}

/// Remember that `digest`'s files were approved here.
pub fn approve(dirs: &Dirs, digest: &str) -> Result<()> {
    let mut all = load_approved(dirs);
    all.retain(|d| d != digest);
    all.push(digest.to_owned());
    if all.len() > MAX_APPROVED {
        all.drain(..all.len() - MAX_APPROVED);
    }
    let path = dirs.shared_plugins_approved();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&all)?)?;
    std::fs::rename(&tmp, &path).with_context(|| format!("write {}", path.display()))
}

/// Where the shared config's copy of `id` is written out.
pub fn staged_dir(dirs: &Dirs, id: &str) -> PathBuf {
    dirs.shared_plugins_dir().join(id)
}

/// Write `bundle` out to [`staged_dir`] (replacing what was there), unless
/// the same files are there already.
pub fn stage(dirs: &Dirs, bundle: &Bundle) -> Result<PathBuf> {
    bundle.manifest()?;
    if !manifest::is_id(&bundle.id) {
        bail!("{:?} isn't a plugin id", bundle.id);
    }
    let dir = staged_dir(dirs, &bundle.id);
    if Bundle::from_dir(&dir).is_ok_and(|b| b.files == bundle.files) {
        return Ok(dir);
    }
    let root = dirs.shared_plugins_dir();
    std::fs::create_dir_all(&root)?;
    let tmp = root.join(format!(".{}.tmp", bundle.id));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    bundle.write_to(&tmp)?;
    if dir.exists() {
        std::fs::remove_dir_all(&dir).with_context(|| format!("remove {}", dir.display()))?;
    }
    std::fs::rename(&tmp, &dir).with_context(|| format!("write {}", dir.display()))?;
    Ok(dir)
}

/// Remove the written-out bundles the shared config no longer has.
pub fn prune(dirs: &Dirs, keep: &BTreeSet<String>) {
    let Ok(read) = std::fs::read_dir(dirs.shared_plugins_dir()) else { return };
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !keep.contains(&name) && e.path().is_dir() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// The shared config's copy of `id` (at `version`, if given), when it was
/// written out here.
pub fn staged(dirs: &Dirs, id: &str, version: Option<&str>) -> Result<Option<Candidate>> {
    let dir = staged_dir(dirs, id);
    if !dir.join(manifest::FILE).is_file() {
        return Ok(None);
    }
    let c = Candidate::shared(&dir)?;
    if c.manifest.id != id || version.is_some_and(|v| v != c.manifest.version) {
        return Ok(None);
    }
    Ok(Some(c))
}

impl Candidate {
    /// A personal plugin the shared config brought ([`staged`]): not
    /// verified (no registry signed it), source [`SHARED_SOURCE`].
    pub fn shared(dir: &Path) -> Result<Candidate> {
        let bundle = Bundle::from_dir(dir)?;
        let manifest = bundle.manifest()?;
        Ok(Candidate {
            manifest,
            files: bundle.checksums(),
            dir: dir.to_path_buf(),
            source: SHARED_SOURCE.into(),
            verified: false,
            builtin: None,
        })
    }
}

/// The content digest of an installed plugin's files (by the lock).
pub fn installed_digest(files: &BTreeMap<String, String>) -> String {
    goatty_plugin::personal::digest_of(files)
}

#[cfg(test)]
mod tests {
    use goatty_config::HostSettings;
    use goatty_plugin::fetch::Fixed;
    use goatty_plugin::permissions::Permission;
    use goatty_plugin::personal::{NewScript, scaffold};

    use super::super::{Plugins, active, lock, script_files};
    use super::*;

    /// A script that runs on this host's OS.
    fn script(name: &str, says: &str) -> NewScript {
        if cfg!(windows) {
            NewScript { name: name.into(), file: format!("{name}.ps1"), text: format!("Write-Output '{says}'\r\n") }
        } else {
            NewScript { name: name.into(), file: name.into(), text: format!("#!/bin/sh\necho '{says}'\n") }
        }
    }

    fn write(dir: &Path, files: &BTreeMap<String, String>) {
        for (rel, text) in files {
            let to = dir.join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, text).unwrap();
        }
    }

    fn installed_files(dirs: &Dirs, id: &str) -> BTreeMap<String, String> {
        lock::Lock::load(dirs).unwrap().plugins[id].files.clone()
    }

    #[test]
    fn a_personal_plugin_installs_its_scripts_reloads_and_bundles() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(&tmp.path().join("host"));
        let fetch = Fixed(Default::default());
        let p = Plugins { dirs: &dirs, fetch: &fetch, builtin: &[] };
        let settings = HostSettings::default();

        let dir = dirs.personal_plugins_dir().join("notes");
        write(&dir, &scaffold("notes", "My notes", "me", &[script("note", "one")]).unwrap());
        let c = Candidate::local(&dir).unwrap();
        let plan = p.plan(&c, &settings).unwrap();
        assert_eq!(plan.scripts.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["note"]);
        assert!(plan.scripts[0].code.contains("one"));
        assert!(plan.permissions.iter().any(|g| g.permission == Permission::Binaries), "a script on PATH is a program");
        p.install(&c, &plan.digest, &settings).unwrap();

        // It renders into the generation's bin/, executable, for this OS.
        let (list, issues) = active(&dirs, &settings);
        assert!(issues.is_empty(), "{issues:?}");
        let a = list.iter().find(|a| a.manifest.id == "notes").unwrap();
        let os = goatty_plugin::manifest::Platform::host().os;
        let files = script_files(a, &dirs, &os, &mut Default::default()).unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].executable);
        let want = if cfg!(windows) { "bin/note.ps1" } else { "bin/note" };
        assert_eq!(files[0].name, want);

        // Reloading reads the folder again and shows the script's diff.
        let mut changed = scaffold("notes", "My notes", "me", &[script("note", "two")]).unwrap();
        changed.retain(|k, _| k != manifest::FILE);
        write(&dir, &changed);
        let c = p.reload_candidate("notes").unwrap();
        let plan = p.plan(&c, &settings).unwrap();
        let changes = plan.changes().expect("an update of the installed plugin");
        assert_eq!(changes.scripts.len(), 1, "{changes:?}");
        assert!(changes.review_reasons().iter().any(|r| r.contains("note")), "{:?}", changes.review_reasons());
        p.install(&c, &plan.digest, &settings).unwrap();

        // Its installed files travel as one bundle, matching the lock.
        let b = p.bundle("notes").unwrap();
        assert!(b.files.values().any(|t| t.contains("two")));
        assert_eq!(b.digest(), installed_digest(&installed_files(&dirs, "notes")));
        assert!(p.reload_candidate("ghost").is_err());
    }

    #[test]
    fn a_shared_bundle_is_offered_installed_and_remembered() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(&tmp.path().join("host"));
        let fetch = Fixed(Default::default());
        let p = Plugins { dirs: &dirs, fetch: &fetch, builtin: &[] };
        let settings = HostSettings::default();
        let bundle = |says: &str| Bundle {
            id: "notes".into(),
            version: "0.1.0".into(),
            files: scaffold("notes", "My notes", "me", &[script("note", says)]).unwrap(),
        };

        let b1 = bundle("one");
        assert!(!approved(&dirs, &b1.digest()));
        stage(&dirs, &b1).unwrap();
        let cat = p.catalog(false, &settings);
        let offered = cat.available.iter().find(|a| a.id == "notes").expect("offered from the shared config");
        assert_eq!(offered.registry, SHARED_SOURCE);
        assert!(offered.installed.is_none());

        let c = p.find("notes", None).unwrap();
        assert_eq!(c.source, SHARED_SOURCE);
        assert!(!c.verified);
        let plan = p.plan(&c, &settings).unwrap();
        assert!(plan.warnings.iter().any(|w| w.contains("Shared from another host")), "{:?}", plan.warnings);
        p.install(&c, &plan.digest, &settings).unwrap();
        assert!(approved(&dirs, &b1.digest()), "installing it approves exactly these files");
        assert_eq!(installed_digest(&installed_files(&dirs, "notes")), b1.digest());
        let cat = p.catalog(false, &settings);
        assert!(cat.available.iter().all(|a| a.id != "notes"), "installed as shared: nothing more to offer");
        let inst = cat.installed.iter().find(|i| i.id == "notes").unwrap();
        assert!(inst.personal() && inst.update.is_none());

        // New files in the shared config: an update, not yet approved.
        let b2 = bundle("two");
        stage(&dirs, &b2).unwrap();
        assert!(!approved(&dirs, &b2.digest()));
        let cat = p.catalog(false, &settings);
        assert_eq!(cat.installed.iter().find(|i| i.id == "notes").unwrap().update.as_deref(), Some("0.1.0"));

        // Pruning drops copies the shared config no longer has.
        prune(&dirs, &BTreeSet::new());
        assert!(staged(&dirs, "notes", None).unwrap().is_none());
    }

    #[test]
    fn a_folder_install_isnt_replaced_by_a_shared_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(&tmp.path().join("host"));
        let fetch = Fixed(Default::default());
        let p = Plugins { dirs: &dirs, fetch: &fetch, builtin: &[] };
        let settings = HostSettings::default();
        let dir = tmp.path().join("notes");
        write(&dir, &scaffold("notes", "", "me", &[script("note", "mine")]).unwrap());
        let c = Candidate::local(&dir).unwrap();
        p.install(&c, &p.plan(&c, &settings).unwrap().digest, &settings).unwrap();
        stage(
            &dirs,
            &Bundle {
                id: "notes".into(),
                version: "0.1.0".into(),
                files: scaffold("notes", "", "me", &[script("note", "theirs")]).unwrap(),
            },
        )
        .unwrap();
        let c = p.find("notes", Some("0.1.0")).unwrap();
        assert_ne!(c.source, SHARED_SOURCE, "the folder install stays what `find` gives");
        assert!(p.catalog(false, &settings).available.iter().all(|a| a.id != "notes"));
    }
}
