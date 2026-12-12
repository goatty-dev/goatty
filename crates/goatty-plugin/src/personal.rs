//! Personal plugins (#564): small plugins people (or their coding agents)
//! write for themselves, usually a few `[[script]]`s with settings around
//! them, instead of a registry package.
//!
//! * [`scaffold`] writes a minimal valid plugin (`goattyd plugin create`).
//! * [`Bundle`] is a personal plugin as text, small enough to travel inside
//!   one signed entry of the shared shell config (`personal/<id>` in
//!   `shared.json`), so it reaches every host that follows it without a
//!   registry. Only text files: no compiled programs, no downloads.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::manifest::{self, Manifest};

/// The most bytes of file text a bundle carries. With JSON escaping it
/// stays under one shared entry's limit (64 KiB of JSON).
pub const MAX_BYTES: usize = 48 << 10;

/// A personal plugin's files, as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    pub id: String,
    pub version: String,
    /// Relative path (with `/`) → contents.
    pub files: BTreeMap<String, String>,
}

impl Bundle {
    /// Every file of the plugin in `dir`, checked: a valid manifest, text
    /// only, nothing that downloads, at most [`MAX_BYTES`] together.
    pub fn from_dir(dir: &Path) -> Result<Bundle> {
        let listed = crate::bundle::list_files(dir)?;
        let mut files = BTreeMap::new();
        for rel in listed.keys() {
            let bytes = std::fs::read(dir.join(rel)).with_context(|| format!("read {rel}"))?;
            let text = String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{rel} isn't text: personal plugins carry text files only"))?;
            files.insert(rel.clone(), text);
        }
        let b = Bundle { id: String::new(), version: String::new(), files };
        let m = b.manifest()?;
        Ok(Bundle { id: m.id, version: m.version, ..b })
    }

    /// The manifest, validated against the bundle's files, and the bundle's
    /// own rules: text only, no packages (nothing to download), small.
    pub fn manifest(&self) -> Result<Manifest> {
        for (rel, text) in &self.files {
            if !manifest::is_bundle_path(rel) {
                bail!("{rel:?} isn't a file name a plugin may have");
            }
            if text.contains('\0') {
                bail!("{rel} isn't text: personal plugins carry text files only");
            }
        }
        let size = self.size();
        if size > MAX_BYTES {
            bail!("the plugin's files are {} KiB together; a shared personal plugin may have {} KiB", size.div_ceil(1024), MAX_BYTES >> 10);
        }
        let text = self.files.get(manifest::FILE).with_context(|| format!("no {}", manifest::FILE))?;
        let names = self.files.keys().cloned().collect();
        let m = manifest::parse(text, Some(&names)).map_err(|e| anyhow::anyhow!("{e}"))?;
        if !m.packages.is_empty() {
            bail!("{} downloads programs ([[package]]): share it through a registry instead", m.id);
        }
        if (!self.id.is_empty() && m.id != self.id) || (!self.version.is_empty() && m.version != self.version) {
            bail!("the bundle says {} {}, its manifest {} {}", self.id, self.version, m.id, m.version);
        }
        Ok(m)
    }

    /// Bytes of file text.
    pub fn size(&self) -> usize {
        self.files.values().map(String::len).sum()
    }

    /// Every file's sha256 (what an install's lock records).
    pub fn checksums(&self) -> BTreeMap<String, String> {
        self.files.iter().map(|(k, v)| (k.clone(), crate::bundle::sha256_hex(v.as_bytes()))).collect()
    }

    /// The sha256 over every file's path and checksum: the same files give
    /// the same digest, whatever version they claim.
    pub fn digest(&self) -> String {
        digest_of(&self.checksums())
    }

    /// Write the files into `dir` (which must not hold other files).
    pub fn write_to(&self, dir: &Path) -> Result<()> {
        for (rel, text) in &self.files {
            if !manifest::is_bundle_path(rel) {
                bail!("refusing file {rel:?}");
            }
            let to = dir.join(rel);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&to, text).with_context(|| format!("write {}", to.display()))?;
        }
        Ok(())
    }
}

/// [`Bundle::digest`] from the checksums (`installed/lock.json` has them).
pub fn digest_of(checksums: &BTreeMap<String, String>) -> String {
    let mut text = String::new();
    for (k, v) in checksums {
        text.push_str(k);
        text.push('\0');
        text.push_str(v);
        text.push('\n');
    }
    crate::bundle::sha256_hex(text.as_bytes())
}

/// Whether `file` runs on Windows only (`.ps1`, `.cmd`, `.bat`).
fn windows_file(file: &str) -> bool {
    std::path::Path::new(file)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| manifest::WINDOWS_SCRIPT_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The `compat.os` line for `scripts`: the OSes their files run on, so a
/// host none of them is for skips the plugin instead of installing an
/// empty one. None without scripts.
fn compat_os(scripts: &[NewScript]) -> String {
    let windows = scripts.iter().any(|s| windows_file(&s.file));
    let unix = scripts.iter().any(|s| !windows_file(&s.file));
    let os: Vec<&str> =
        [(unix, "\"linux\""), (unix, "\"macos\""), (windows, "\"windows\"")].into_iter().filter(|(on, _)| *on).map(|(_, o)| o).collect();
    if os.is_empty() {
        return String::new();
    }
    format!("# The OSes its scripts run on: add one here along with a script for it.\nos = [{}]\n", os.join(", "))
}

/// A script for [`scaffold`]: the command name, its file name in the
/// plugin, and its text.
pub struct NewScript {
    pub name: String,
    pub file: String,
    pub text: String,
}

/// The files of a new personal plugin: a `plugin.toml` with the scripts
/// on `PATH`, limited to the OSes their file type runs on, and the scripts
/// under `scripts/`. The manifest is valid as written.
pub fn scaffold(id: &str, summary: &str, publisher: &str, scripts: &[NewScript]) -> Result<BTreeMap<String, String>> {
    if !manifest::is_id(id) {
        bail!("{id:?}: use 2–40 lowercase letters, digits and '-', starting with a letter");
    }
    let q = |s: &str| toml::Value::String(s.to_owned()).to_string();
    let summary = if summary.trim().is_empty() { format!("My {id} helpers") } else { summary.trim().replace('\n', " ") };
    let mut toml = format!(
        "# A personal goatty plugin. Edit it, then `goattyd plugin reload {id}`.\n\
         # Every field is explained in the plugin template:\n\
         # https://github.com/goatty-dev/goatty-plugin-template/blob/main/plugin.toml\n\
         schema = 1\nid = {}\nname = {}\nversion = \"0.1.0\"\nsummary = {}\npublisher = {}\n\n\
         [compat]\nshells = [\"zsh\", \"powershell\"]\n{}",
        q(id),
        q(id),
        q(&summary),
        q(if publisher.trim().is_empty() { "me" } else { publisher.trim() }),
        compat_os(scripts),
    );
    let mut files = BTreeMap::new();
    for s in scripts {
        let file = format!("scripts/{}", s.file);
        let windows = windows_file(&s.file);
        let os = if windows { "[\"windows\"]" } else { "[\"linux\", \"macos\"]" };
        toml.push_str(&format!("\n[[script]]\nname = {}\nfile = {}\nos = {os}\n", q(&s.name), q(&file)));
        files.insert(file, s.text.clone());
    }
    if !scripts.is_empty() {
        toml.push_str(&format!(
            "\n[permissions]\nbinaries = {}\n",
            q("My own scripts, put on PATH in goatty shells so I can run them by name.")
        ));
    }
    files.insert(manifest::FILE.to_owned(), toml);
    // What it writes must load.
    let b = Bundle { id: id.to_owned(), version: "0.1.0".into(), files };
    b.manifest()?;
    Ok(b.files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(name: &str, file: &str) -> NewScript {
        NewScript { name: name.into(), file: file.into(), text: "#!/bin/sh\necho hi \"$@\"\n".into() }
    }

    #[test]
    fn scaffolds_a_valid_plugin_with_scripts_per_os() {
        let files = scaffold("my-tools", "", "Leo", &[script("upload", "upload.sh"), script("upload", "upload.ps1")]).unwrap();
        let b = Bundle { id: "my-tools".into(), version: "0.1.0".into(), files };
        let m = b.manifest().unwrap();
        assert_eq!(m.scripts.len(), 2);
        assert_eq!(m.scripts[0].os, ["linux", "macos"]);
        assert_eq!(m.scripts[1].os, ["windows"]);
        assert_eq!(m.scripts[1].bin_file("windows"), "upload.ps1");
        assert_eq!(m.scripts[0].bin_file("linux"), "upload");
        assert!(crate::permissions::derived(&m).contains(&crate::Permission::Binaries));
        assert_eq!(m.compat.os, ["linux", "macos", "windows"]);
        let unix = scaffold("my-tools", "", "", &[script("upload", "upload")]).unwrap();
        let m = Bundle { id: String::new(), version: String::new(), files: unix }.manifest().unwrap();
        assert_eq!(m.compat.os, ["linux", "macos"], "a host without a script for it skips the plugin");

        let empty = scaffold("my-tools", "x", "", &[]).unwrap();
        assert!(Bundle { id: String::new(), version: String::new(), files: empty }.manifest().is_ok());
        assert!(scaffold("No", "", "", &[]).is_err());
    }

    #[test]
    fn bundles_are_text_small_and_download_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let files = scaffold("my-tools", "", "", &[script("hello", "hello")]).unwrap();
        let b = Bundle { id: "my-tools".into(), version: "0.1.0".into(), files };
        b.write_to(tmp.path()).unwrap();
        let read = Bundle::from_dir(tmp.path()).unwrap();
        assert_eq!(read, b);
        assert_eq!(read.digest(), digest_of(&crate::bundle::list_files(tmp.path()).unwrap()));

        let mut big = b.clone();
        big.files.insert("scripts/big".into(), "x".repeat(MAX_BYTES));
        assert!(big.manifest().unwrap_err().to_string().contains("KiB"));

        let mut binary = b.clone();
        binary.files.insert("scripts/bin".into(), "a\0b".into());
        assert!(binary.manifest().unwrap_err().to_string().contains("text"));

        let mut other = b.clone();
        other.id = "else".into();
        assert!(other.manifest().is_err());

        std::fs::write(tmp.path().join("blob"), [0xff, 0xfe, 0]).unwrap();
        assert!(Bundle::from_dir(tmp.path()).unwrap_err().to_string().contains("text"));
    }

    #[test]
    fn scripts_must_run_where_they_are_offered() {
        let base = "schema = 1\nid = \"x-tools\"\nname = \"x\"\nversion = \"0.1.0\"\nsummary = \"s\"\npublisher = \"p\"\n";
        let perm = "\n[permissions]\nbinaries = \"my own scripts on PATH\"\n";
        let files = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<std::collections::BTreeSet<String>>();
        let ok = format!("{base}[[script]]\nname = \"up\"\nfile = \"up.sh\"\nos = [\"linux\", \"macos\"]\n{perm}");
        manifest::parse(&ok, Some(&files(&["plugin.toml", "up.sh"]))).unwrap();
        // A .sh file offered on Windows too.
        let p = manifest::parse(&format!("{base}[[script]]\nname = \"up\"\nfile = \"up.sh\"\n{perm}"), None).unwrap_err().0;
        assert!(p.iter().any(|p| p.path == "script[0].file" && p.message.contains("Windows")), "{p:?}");
        // A .ps1 offered on Linux.
        let p = manifest::parse(&format!("{base}[[script]]\nname = \"up\"\nfile = \"up.ps1\"\n{perm}"), None).unwrap_err().0;
        assert!(p.iter().any(|p| p.path == "script[0].file" && p.message.contains("Windows script")), "{p:?}");
        // Only Windows in compat: .cmd is fine without os.
        let win =
            format!("{base}[compat]\nos = [\"windows\"]\nshells = [\"powershell\"]\n[[script]]\nname = \"up\"\nfile = \"up.cmd\"\n{perm}");
        manifest::parse(&win, None).unwrap();
        // Missing file, bad name, no reason.
        let p = manifest::parse(&ok.replace("name = \"up\"", "name = \"up.sh\""), Some(&files(&["plugin.toml"]))).unwrap_err().0;
        assert!(p.iter().any(|p| p.message.contains("doesn't exist")), "{p:?}");
        assert!(p.iter().any(|p| p.path == "script[0].name"), "{p:?}");
        let p = manifest::parse(&ok.replace(perm, ""), None).unwrap_err().0;
        assert!(p.iter().any(|p| p.path == "permissions.binaries"), "{p:?}");
        // A palette command may run a script.
        let cmd = format!(
            "{ok}\n[[command]]\nid = \"up\"\ntitle = \"Upload\"\nrun = [\"up\", \"{{file}}\"]\n[[command.input]]\nid = \"file\"\nlabel = \"File\"\ntype = \"path\"\n"
        );
        let m = manifest::parse(&cmd, None).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(m.for_platform(&manifest::Platform { os: "windows".into(), shell: "powershell" }).scripts.len(), 0);
        assert_eq!(m.for_platform(&manifest::Platform { os: "linux".into(), shell: "zsh" }).scripts.len(), 1);
    }
}
