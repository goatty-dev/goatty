//! Where a plugin's package is on this host: a system copy, goatty's own
//! managed copy (`tools/<id>/<version>/`, activated by the `bin/<exe>` or
//! `plugins/<id>` link), or nowhere.
//!
//! A system copy wins when the package prefers it (the default): goatty
//! only installs what's missing. A copy older than the package's
//! `min_system_version` counts as missing ([`too_old`]).

use std::path::{Path, PathBuf};

use goatty_plugin::manifest::{Package, bin_name};

use crate::dirs::Dirs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    System(PathBuf),
    Managed { path: PathBuf, version: String },
    Missing,
}

/// goatty's active copy of `p`: (version, path of the first executable or
/// of the sourced script). `None` when it isn't installed or a link is
/// broken.
pub fn managed(dirs: &Dirs, p: &Package) -> Option<(String, PathBuf)> {
    let tool_dir = dirs.tools_dir().join(&p.id);
    let version_of_link = |link: &Path| -> Option<String> {
        #[cfg(unix)]
        let target = std::fs::read_link(link).ok()?;
        #[cfg(windows)]
        let target = crate::winlink::read_junction(link).ok()?;
        #[cfg(windows)]
        let tool_base = crate::winlink::strip_verbatim(&tool_dir);
        #[cfg(unix)]
        let tool_base = tool_dir.clone();
        let rel = target.strip_prefix(&tool_base).ok()?;
        rel.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned())
    };
    let mut found: Option<(String, PathBuf)> = None;
    for b in &p.bin {
        let file_name = crate::install::bin_file_name(b);
        let link = dirs.bin_dir().join(&file_name);
        #[cfg(unix)]
        let v = version_of_link(&link).filter(|_| link.is_file())?;
        #[cfg(windows)]
        let v = {
            if !link.is_file() {
                return None;
            }
            let (owner, version) = crate::install::read_bin_owner(dirs, &file_name)?;
            if owner != p.id || !tool_dir.join(&version).is_dir() {
                return None;
            }
            version
        };
        found.get_or_insert((v, link));
    }
    if let Some(src) = &p.source {
        let link = dirs.plugins_dir().join(&p.id);
        let v = version_of_link(&link).filter(|_| link.join(src).is_file())?;
        found = Some(found.unwrap_or((v, link.join(src))));
    }
    found
}

/// Where `p` comes from on this host, as seen with `path_var` (a `PATH`
/// value). The managed shell may see a longer `PATH` (the user's
/// `.zprofile` runs first); `goattyd shell status` asks a real shell.
pub fn locate(dirs: &Dirs, p: &Package, path_var: Option<&str>) -> Location {
    if let Some(path) = system_copy(dirs, p, path_var)
        && check_version(p, &path).is_none()
    {
        return Location::System(path);
    }
    match managed(dirs, p) {
        Some((version, path)) => Location::Managed { path, version },
        None => Location::Missing,
    }
}

/// The system's copy of `p` that [`locate`] would consider, whatever its
/// version.
fn system_copy(dirs: &Dirs, p: &Package, path_var: Option<&str>) -> Option<PathBuf> {
    if !p.prefer_system {
        return None;
    }
    match &p.source {
        Some(_) => p.system_paths.iter().map(PathBuf::from).find(|f| f.is_file()),
        None => {
            let found: Vec<PathBuf> = p.bin.iter().filter_map(|b| which(bin_name(b), path_var, &dirs.bin_dir())).collect();
            (!found.is_empty() && found.len() == p.bin.len()).then(|| found[0].clone())
        }
    }
}

/// A system copy goatty doesn't use: older than `min_system_version`, or
/// it didn't say which version it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooOld {
    pub path: PathBuf,
    /// What `--version` said (`None`: no version in it, or it didn't run).
    pub version: Option<String>,
    pub min: String,
}

impl std::fmt::Display for TooOld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = crate::setup::tilde(&self.path);
        match &self.version {
            Some(v) => write!(f, "{path} is version {v}, older than the {} goatty needs", self.min),
            None => write!(f, "{path} didn't tell its version (goatty needs {} or newer)", self.min),
        }
    }
}

/// The system copy of `p` on `path_var` that goatty passes over because
/// it's too old for the plugin (`min_system_version`).
pub fn too_old(dirs: &Dirs, p: &Package, path_var: Option<&str>) -> Option<TooOld> {
    check_version(p, &system_copy(dirs, p, path_var)?)
}

fn check_version(p: &Package, exe: &Path) -> Option<TooOld> {
    let min = p.min_system_version.as_ref().filter(|_| p.source.is_none())?;
    let version = version_of(exe);
    let ok = version.as_deref().is_some_and(|v| goatty_plugin::version::at_least(v, min) == Some(true));
    (!ok).then(|| TooOld { path: exe.to_owned(), version, min: min.clone() })
}

/// The version `exe --version` prints, remembered per binary (path, size,
/// modification time) so status and plans don't start it every time.
pub fn version_of(exe: &Path) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    type Key = (PathBuf, u64, Option<std::time::SystemTime>);
    static CACHE: Mutex<Option<HashMap<Key, Option<String>>>> = Mutex::new(None);
    let meta = std::fs::metadata(exe).ok()?;
    let key = (exe.to_owned(), meta.len(), meta.modified().ok());
    if let Some(v) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().get(&key) {
        return v.clone();
    }
    let v = run_version(exe);
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(key, v.clone());
    v
}

/// `exe --version`, given 5 seconds; the first dotted version it prints.
fn run_version(exe: &Path) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| log::debug!("{} --version: {e}", exe.display()))
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.by_ref().take(64 * 1024).read_to_end(&mut out);
        out
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(10)),
            _ => {
                log::warn!("{} --version didn't finish; not using it", exe.display());
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = reader.join().ok()?;
    goatty_plugin::version::first(&String::from_utf8_lossy(&out)).map(str::to_owned)
}

/// First executable `exe` in `path_var`, skipping goatty's own `bin/`.
pub fn which(exe: &str, path_var: Option<&str>, managed_bin: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::env::split_paths(path_var?)
            .filter(|d| d != managed_bin)
            .map(|d| d.join(exe))
            .find(|p| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
    }
    #[cfg(not(unix))]
    {
        let has_ext = Path::new(exe).extension().is_some();
        let exts: Vec<String> = if has_ext {
            Vec::new()
        } else {
            std::env::var("PATHEXT")
                .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
                .split(';')
                .filter(|e| !e.is_empty())
                .map(|e| e.to_ascii_lowercase())
                .collect()
        };
        std::env::split_paths(path_var?).filter(|d| d != managed_bin).find_map(|d| {
            let direct = d.join(exe);
            if direct.is_file() {
                return Some(direct);
            }
            for ext in &exts {
                let candidate = d.join(format!("{exe}{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            None
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::builtins;

    fn write_exe(p: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn locate_prefers_system() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let sys = tmp.path().join("sysbin");
        std::fs::create_dir_all(&sys).unwrap();
        std::fs::create_dir_all(dirs.bin_dir()).unwrap();
        let starship = &builtins::get("starship").unwrap().manifest().packages[0];
        let path = std::env::join_paths([&sys, &dirs.bin_dir()]).unwrap();
        let path = path.to_str().unwrap();
        assert_eq!(locate(&dirs, starship, Some(path)), Location::Missing);

        // A managed copy, laid out the way the old tool installer (and
        // install_package) did it: a dangling link counts as missing.
        let payload = dirs.tools_dir().join("starship/1.27.0/starship");
        std::os::unix::fs::symlink(&payload, dirs.bin_dir().join("starship")).unwrap();
        assert_eq!(locate(&dirs, starship, Some(path)), Location::Missing);
        write_exe(&payload);
        assert_eq!(
            locate(&dirs, starship, Some(path)),
            Location::Managed { path: dirs.bin_dir().join("starship"), version: "1.27.0".into() }
        );

        // A system copy wins (one new enough: it answers --version).
        write_script(&sys.join("starship"), "echo 'starship 1.27.0'");
        assert_eq!(locate(&dirs, starship, Some(path)), Location::System(sys.join("starship")));
    }

    fn write_script(p: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// #599: Ubuntu 24.04's fzf 0.44 has no `--zsh`; goatty uses its own.
    #[test]
    fn a_system_copy_older_than_the_plugin_needs_counts_as_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let sys = tmp.path().join("sysbin");
        std::fs::create_dir_all(dirs.bin_dir()).unwrap();
        let fzf = &builtins::get("fzf").unwrap().manifest().packages[0];
        assert_eq!(fzf.min_system_version.as_deref(), Some("0.48.0"));
        let path = std::env::join_paths([&sys, &dirs.bin_dir()]).unwrap();
        let path = path.to_str().unwrap();

        write_script(&sys.join("fzf"), "echo '0.44.1 (debian)'");
        assert_eq!(locate(&dirs, fzf, Some(path)), Location::Missing);
        let old = too_old(&dirs, fzf, Some(path)).unwrap();
        assert_eq!((old.version.as_deref(), old.min.as_str()), (Some("0.44.1"), "0.48.0"));
        assert!(old.to_string().contains("0.44.1, older than the 0.48.0"), "{old}");

        // goatty's own copy takes its place.
        let payload = dirs.tools_dir().join("fzf/0.74.5/fzf");
        write_exe(&payload);
        std::os::unix::fs::symlink(&payload, dirs.bin_dir().join("fzf")).unwrap();
        assert_eq!(locate(&dirs, fzf, Some(path)), Location::Managed { path: dirs.bin_dir().join("fzf"), version: "0.74.5".into() });

        // A copy that won't say its version isn't trusted either.
        std::fs::remove_file(sys.join("fzf")).unwrap();
        write_script(&sys.join("fzf"), "exit 1");
        assert!(too_old(&dirs, fzf, Some(path)).is_some_and(|o| o.version.is_none()));

        // A new enough one wins, as before.
        std::fs::remove_file(sys.join("fzf")).unwrap();
        write_script(&sys.join("fzf"), "echo '0.48.0 (brew)'");
        assert_eq!(too_old(&dirs, fzf, Some(path)), None);
        assert_eq!(locate(&dirs, fzf, Some(path)), Location::System(sys.join("fzf")));
    }

    #[test]
    fn finds_zsh_plugins_installed_before_plugins_existed() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let mut p = builtins::get("autosuggestions").unwrap().manifest().packages[0].clone();
        p.system_paths.clear(); // the host's distro copy mustn't count here
        assert_eq!(managed(&dirs, &p), None);
        // The old installer: tools/autosuggestions/0.7.1/<root>/, linked as plugins/autosuggestions.
        let root = dirs.tools_dir().join("autosuggestions/0.7.1/zsh-autosuggestions-0.7.1");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("zsh-autosuggestions.zsh"), "").unwrap();
        std::fs::create_dir_all(dirs.plugins_dir()).unwrap();
        std::os::unix::fs::symlink(&root, dirs.plugins_dir().join("autosuggestions")).unwrap();
        let link = dirs.plugins_dir().join("autosuggestions/zsh-autosuggestions.zsh");
        assert_eq!(managed(&dirs, &p), Some(("0.7.1".into(), link.clone())));
        assert_eq!(locate(&dirs, &p, None), Location::Managed { path: link, version: "0.7.1".into() });
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::builtins;

    #[test]
    fn locates_managed_and_system_windows_executables() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let sys = tmp.path().join("sysbin");
        std::fs::create_dir_all(&sys).unwrap();
        std::fs::create_dir_all(dirs.bin_dir()).unwrap();

        let starship = &builtins::get("starship").unwrap().manifest().packages[0];
        let path = std::env::join_paths([&sys, &dirs.bin_dir()]).unwrap();
        let path = path.to_str().unwrap();
        assert_eq!(locate(&dirs, starship, Some(path)), Location::Missing);

        // Install a managed starship.exe with sidecar metadata and tools version dir.
        std::fs::create_dir_all(dirs.tools_dir().join("starship/1.27.0")).unwrap();
        let bin_exe = dirs.bin_dir().join("starship.exe");
        std::fs::write(&bin_exe, b"MZmanaged").unwrap();
        std::fs::write(dirs.bin_dir().join(".starship.exe.goatty"), "starship\n1.27.0\n").unwrap();
        assert_eq!(locate(&dirs, starship, Some(path)), Location::Managed { path: bin_exe.clone(), version: "1.27.0".into() });

        // A system copy on PATH wins (one new enough: it answers --version).
        let sys_exe = sys.join("starship.cmd");
        std::fs::write(&sys_exe, "@echo starship 1.27.0\r\n").unwrap();
        assert_eq!(locate(&dirs, starship, Some(path)), Location::System(sys_exe));
    }
}
