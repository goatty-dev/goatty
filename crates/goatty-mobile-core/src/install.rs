//! Putting a matching goattyd on a computer, after the user agreed.
//!
//! The computer downloads it itself when it can (its connection is usually
//! better than the phone's); otherwise the phone downloads it and uploads it
//! over SSH. Either way it must match the checksum built into this app.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use goatty_client::{RemoteShell, SshTarget, remote};
use sha2::{Digest, Sha256};

use crate::platform::{Platform, Progress};

/// The goattyd that goes with this app: the one of the same goatty.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The release [`BUILDS`] is from. Written by `mobile/scripts/pin-goattyd.py`.
///
/// Until a new version is released there's nothing to pin, and an app built
/// then offers no installation: under this version's file name, another
/// goattyd would be mistaken for it (see `remote::binary_name`).
const PINNED: &str = "0.4.7";

/// Whether this app can install goattyd: not before its version is released.
pub fn can_install() -> bool {
    VERSION == PINNED
}

/// A goattyd build of [`PINNED`]: its target, size and SHA-256.
struct Build {
    target: &'static str,
    size: u64,
    sha256: &'static str,
}

const BUILDS: &[Build] = &[
    Build { target: "aarch64-linux", size: 17_899_584, sha256: "73fcb1d8023b1469a21f784a16b2837263110c05f7db081527d52204aec78a2f" },
    Build { target: "aarch64-macos", size: 24_622_768, sha256: "26f4049ab1abc6d2dc565f3f30bfa58b67dd6ecbc1b2a73f04d01b03a22cac7d" },
    Build { target: "x86_64-linux", size: 21_145_024, sha256: "568cafd17ed4f9e09dae2b3d9434922cb5520587ea82d470c3a3e05da5d41f9f" },
    Build { target: "x86_64-macos", size: 27_038_720, sha256: "d8cef1774cf714d9dcafd286519a612777cebf714b1c2322835cc82f5e354e53" },
    Build { target: "x86_64-windows", size: 24_125_440, sha256: "479d6883e7ffddf5b43989ab61c90ba90d00797af1e0af2a4c2b3f2b8ff1c374" },
];

impl Build {
    fn asset(&self) -> String {
        format!("goattyd-{}{}", self.target, if self.is_windows() { ".exe" } else { "" })
    }

    fn url(&self) -> String {
        format!("https://github.com/goatty-dev/goatty/releases/download/v{VERSION}/{}", self.asset())
    }

    fn is_windows(&self) -> bool {
        self.target.ends_with("-windows")
    }
}

fn build(target: &str) -> Option<&'static Build> {
    build_for(target, VERSION)
}

fn build_for(target: &str, version: &str) -> Option<&'static Build> {
    BUILDS.iter().filter(|_| version == PINNED).find(|b| b.target == target)
}

/// Bytes to download for `target`; `None` if there's no goattyd for it.
pub fn size_for(target: &str) -> Option<u64> {
    build(target).map(|b| b.size)
}

/// What the installation is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum InstallStep {
    /// The computer downloads goattyd.
    HostDownload,
    /// The phone downloads it.
    PhoneDownload,
    Upload,
    Start,
}

/// The computer has no program to download with, or no way out.
const CANT_DOWNLOAD: i32 = 90;

/// Runs on the computer: download, check, and install as an upload would.
fn host_script(b: &Build) -> String {
    let install = remote::unix_install_script(b.size, &remote::binary_name(), VERSION);
    format!(
        r#"f=$(mktemp) || exit {CANT_DOWNLOAD}
trap 'rm -f "$f"' EXIT
if command -v curl >/dev/null 2>&1; then curl -fsSL --connect-timeout 15 --proto =https -o "$f" '{url}' || exit {CANT_DOWNLOAD}
elif command -v wget >/dev/null 2>&1; then wget -q --timeout=15 -O "$f" '{url}' || exit {CANT_DOWNLOAD}
else exit {CANT_DOWNLOAD}; fi
if command -v sha256sum >/dev/null 2>&1; then s=$(sha256sum "$f")
elif command -v shasum >/dev/null 2>&1; then s=$(shasum -a 256 "$f")
else exit {CANT_DOWNLOAD}; fi
[ "${{s%% *}}" = "{sha}" ] || {{ echo "the downloaded goattyd isn't the expected one" >&2; exit 1; }}
exec < "$f"
{install}"#,
        url = b.url(),
        sha = b.sha256,
    )
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Run `command` and wait for it. Returns its exit code and what it said on
/// stderr.
pub fn run(shell: &dyn RemoteShell, command: &str, stdin: &[u8], timeout: Duration) -> Result<(Option<i32>, String)> {
    use std::io::Write;
    let mut p = shell.exec(command, true)?;
    let mut stdout = p.stdout;
    let drain = std::thread::spawn(move || std::io::copy(&mut stdout, &mut std::io::sink()));
    let mut stderr = p.stderr;
    let said = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stderr.by_ref().take(64 << 10).read_to_end(&mut text);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        String::from_utf8_lossy(&text).trim().to_string()
    });
    let _ = p.stdin.write_all(stdin).and_then(|()| p.stdin.flush());
    drop(p.stdin);
    let code = p.control.wait(timeout);
    p.control.kill();
    let _ = drain.join();
    Ok((code, said.join().unwrap_or_default()))
}

/// Install goattyd on `target`, a `platform` as goatty names them. `step`
/// hears what's happening, with a counter for downloads.
pub fn install(
    target: &SshTarget,
    shell: &dyn RemoteShell,
    platform: &str,
    dir: &Path,
    os: &dyn Platform,
    step: impl Fn(InstallStep, Option<Arc<Progress>>),
) -> Result<()> {
    let build = build(platform).with_context(|| format!("there's no goattyd for {platform}"))?;
    if !build.is_windows() {
        step(InstallStep::HostDownload, None);
        let command = format!("sh -c {}", quote(&host_script(build)));
        match run(shell, &command, b"", Duration::from_secs(600))? {
            (Some(0), _) => return Ok(()),
            (Some(CANT_DOWNLOAD), _) => log::info!("the host can't download goattyd; uploading it"),
            (_, said) if said.is_empty() => bail!("installing goattyd failed"),
            (_, said) => bail!("installing goattyd failed: {said}"),
        }
    }
    let file = fetch(build, dir, os, &step)?;
    step(InstallStep::Upload, None);
    remote::install(target, &file)
}

/// The goattyd for `platform` as a file on this phone.
pub fn file_for(platform: &str, dir: &Path, os: &dyn Platform, step: impl Fn(InstallStep, Option<Arc<Progress>>)) -> Result<PathBuf> {
    fetch(build(platform).with_context(|| format!("there's no goattyd for {platform}"))?, dir, os, &step)
}

/// The build's file on this phone, downloaded unless it's there.
fn fetch(build: &Build, dir: &Path, os: &dyn Platform, step: &impl Fn(InstallStep, Option<Arc<Progress>>)) -> Result<PathBuf> {
    let dir = dir.join("goattyd").join(VERSION);
    let path = dir.join(build.asset());
    if matches(&path, build) {
        return Ok(path);
    }
    std::fs::create_dir_all(&dir)?;
    let part = path.with_extension("part");
    let progress = Arc::new(Progress::default());
    progress.report(0, build.size);
    step(InstallStep::PhoneDownload, Some(progress.clone()));
    os.download(build.url(), part.to_string_lossy().into_owned(), progress).context("downloading goattyd failed")?;
    if !matches(&part, build) {
        let _ = std::fs::remove_file(&part);
        bail!("the downloaded goattyd isn't the expected one");
    }
    std::fs::rename(&part, &path)?;
    Ok(path)
}

fn matches(path: &Path, build: &Build) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let (mut hash, mut size, mut buf) = (Sha256::new(), 0, vec![0; 64 * 1024]);
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hash.update(&buf[..n]);
                size += n as u64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
    size == build.size && hex(&hash.finalize()) == build.sha256
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Adds a public key to the user's `authorized_keys`, once. The key comes on
/// stdin.
pub const AUTHORIZE: &str = r#"umask 077
read -r k || [ -n "$k" ] || exit 1
d="$HOME/.ssh"; f="$d/authorized_keys"
mkdir -p "$d" && touch "$f" || exit 1
grep -qxF -- "$k" "$f" && exit 0
[ -s "$f" ] && [ -n "$(tail -c 1 "$f")" ] && echo >> "$f"
printf '%s\n' "$k" >> "$f"
grep -qxF -- "$k" "$f""#;

/// Let `public_key` log in on the computer behind `shell`.
pub fn authorize(shell: &dyn RemoteShell, public_key: &str) -> Result<()> {
    let line = format!("{}\n", public_key.trim());
    match run(shell, &format!("sh -c {}", quote(AUTHORIZE)), line.as_bytes(), Duration::from_secs(30))? {
        (Some(0), _) => Ok(()),
        (_, said) if said.is_empty() => bail!("couldn't write ~/.ssh/authorized_keys"),
        (_, said) => bail!("couldn't write ~/.ssh/authorized_keys: {said}"),
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn the_builds_go_with_the_client() {
        assert!(remote::binary_name().starts_with(&format!("goattyd-{VERSION}-p")), "{}", remote::binary_name());
        for b in BUILDS {
            assert_eq!(b.sha256.len(), 64);
        }
        assert!(build_for("x86_64-linux", PINNED).is_some() && build_for("riscv64-linux", PINNED).is_none());
        assert!(build_for("x86_64-linux", "0.0.1").is_none(), "only the version it was made for");
    }

    #[test]
    fn the_host_script_is_valid_sh() {
        let script = host_script(build_for("x86_64-linux", PINNED).unwrap());
        assert!(Command::new("sh").args(["-n", "-c", &script]).status().unwrap().success());
        let quoted = Command::new("sh").args(["-c", &format!("printf %s {}", quote(&script))]).output().unwrap();
        assert_eq!(String::from_utf8(quoted.stdout).unwrap(), script);
    }

    #[test]
    fn a_key_is_added_once_on_its_own_line() {
        use std::io::Write;
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".ssh/authorized_keys");
        let add = |key: &str| {
            let mut child =
                Command::new("sh").args(["-c", AUTHORIZE]).env("HOME", home.path()).stdin(std::process::Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(key.as_bytes()).unwrap();
            assert!(child.wait().unwrap().success());
        };
        add("ssh-ed25519 AAAA one\n");
        add("ssh-ed25519 AAAA one\n");
        std::fs::write(&file, "ssh-rsa BBBB old").unwrap();
        add("ssh-ed25519 AAAA one\n");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "ssh-rsa BBBB old\nssh-ed25519 AAAA one\n");
    }
}
