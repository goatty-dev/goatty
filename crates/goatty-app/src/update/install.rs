//! How this goatty was installed, and installing a release over it.
//!
//! goatty updates itself only where it installed itself: the release
//! archive's `install.sh` in `~/.local` (Linux), `goatty.app` copied out of
//! the `.dmg`/`.zip` (macOS), and the per-user MSI (Windows). Where a package
//! manager owns it (the AUR, pacman, dpkg, rpm, Homebrew), the package
//! manager updates it and goatty only says how. Builds from source never look.
//!
//! Each install checks the download against the release's `SHA256SUMS`, like
//! `scripts/get-goatty.sh` and `get-goatty.ps1`. A running goatty and goattyd
//! keep working while the files change on Linux and macOS; the new goatty
//! starts with the next launch, and it restarts the old goattyd keeping the
//! sessions (`goatty_client::local::outdated`). Windows can't replace a
//! running `goatty.exe`, so there a helper waits for goatty to quit, runs the
//! MSI (which stops goattyd: its sessions end) and starts goatty again.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use goatty_config::UpdateChannel;
use goatty_plugin::fetch::{self, Fetch};
use semver::Version;

use super::release::{Asset, Release, arch};

/// A package manager that owns goatty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    /// `goatty-bin` from the AUR: full releases only.
    Aur,
    /// `goatty-prerelease-bin` from the AUR: every release, pre-releases included.
    AurPrerelease,
    /// The release's Arch package (`goatty`).
    Pacman,
    Deb,
    Rpm,
    Homebrew,
}

impl Manager {
    /// The command that updates goatty on `channel`. The AUR has a package
    /// per channel, so on the other one it installs the package that fits,
    /// which replaces this one. pacman, dpkg and rpm install a downloaded file
    /// (`<file>`).
    pub fn command(self, channel: UpdateChannel) -> &'static str {
        match (self, channel) {
            (Self::Aur, UpdateChannel::Stable) => "paru -Syu goatty-bin",
            (Self::Aur, UpdateChannel::PreRelease) => "paru -S goatty-prerelease-bin",
            (Self::AurPrerelease, UpdateChannel::PreRelease) => "paru -Syu goatty-prerelease-bin",
            (Self::AurPrerelease, UpdateChannel::Stable) => "paru -S goatty-bin",
            (Self::Pacman, _) => "sudo pacman -U <file>",
            (Self::Deb, _) => "sudo apt install ./<file>",
            (Self::Rpm, _) => "sudo dnf install ./<file>",
            (Self::Homebrew, _) => "brew upgrade --cask goatty",
        }
    }

    /// [`Self::command`] when it runs as it is (no `<file>` to fill in), for a Copy button.
    pub fn copyable_command(self, channel: UpdateChannel) -> Option<&'static str> {
        Some(self.command(channel)).filter(|c| !c.contains("<file>"))
    }

    /// How to update goatty with it on `channel`, ending in [`Self::command`].
    pub fn how(self, channel: UpdateChannel) -> String {
        let lead = match (self, channel) {
            (Self::Aur, UpdateChannel::Stable) | (Self::AurPrerelease, UpdateChannel::PreRelease) => {
                "Update it with your AUR helper, for example"
            }
            (Self::Aur, UpdateChannel::PreRelease) => {
                "goatty-bin only gets full releases: for pre-releases, replace it with goatty-prerelease-bin, for example"
            }
            (Self::AurPrerelease, UpdateChannel::Stable) => {
                "goatty-prerelease-bin also installs pre-releases: for full releases only, replace it with goatty-bin, for example"
            }
            (Self::Pacman, _) => "Install the new release's Arch package with",
            (Self::Deb, _) => "Install the new release's .deb with",
            (Self::Rpm, _) => "Install the new release's .rpm with",
            (Self::Homebrew, _) => "Update it with",
        };
        format!("{lead}: {}", self.command(channel))
    }
}

/// Where this goatty came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    /// Built from source (`cargo build`): never updated.
    Dev,
    /// The release archive's `install.sh` (Linux, `~/.local/bin`).
    Archive,
    /// `goatty.app`, copied out of the `.dmg`/`.zip` or by `get-goatty.sh`.
    MacApp { bundle: PathBuf },
    /// The per-user MSI (`%LOCALAPPDATA%\Programs\goatty`).
    Msi,
    /// A package manager owns goatty and updates it.
    Managed(Manager),
    /// Anywhere else: the portable `.zip`, a copied binary.
    Manual,
}

impl Install {
    /// goatty can install a release over this one.
    pub fn can_install(&self) -> bool {
        matches!(self, Self::Archive | Self::MacApp { .. } | Self::Msi)
    }

    /// Installing ends the sessions and restarts goatty (the MSI), so goatty asks first.
    pub fn ends_sessions(&self) -> bool {
        matches!(self, Self::Msi)
    }

    /// For `goatty update`.
    pub fn describe(&self) -> String {
        match self {
            Self::Dev => "a build from source".into(),
            Self::Archive => "the release archive in ~/.local".into(),
            Self::MacApp { bundle } => format!("{}", bundle.display()),
            Self::Msi => "the Windows installer".into(),
            Self::Managed(Manager::Aur) => "the AUR package goatty-bin".into(),
            Self::Managed(Manager::AurPrerelease) => "the AUR package goatty-prerelease-bin".into(),
            Self::Managed(Manager::Pacman) => "the Arch package".into(),
            Self::Managed(Manager::Deb) => "the .deb package".into(),
            Self::Managed(Manager::Rpm) => "the .rpm package".into(),
            Self::Managed(Manager::Homebrew) => "the Homebrew cask".into(),
            Self::Manual => "a copy goatty didn't install".into(),
        }
    }
}

/// This program's path, as installed: on Linux, `current_exe` of a binary
/// replaced since it started ends in ` (deleted)`.
pub fn own_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let s = exe.to_string_lossy();
    Some(match s.strip_suffix(" (deleted)") {
        Some(p) => PathBuf::from(p),
        None => exe,
    })
}

/// What tells one build of the program file from the next, without reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

impl Stamp {
    fn of(exe: &Path) -> Option<Self> {
        let m = std::fs::metadata(exe).ok()?;
        Some(Self { len: m.len(), modified: m.modified().ok() })
    }
}

static STARTED_AS: std::sync::OnceLock<Option<Stamp>> = std::sync::OnceLock::new();

/// Remember the program file this process was started from, for
/// [`replaced_by`]. Call it soon after start, off the UI thread.
pub fn remember_own_exe() {
    STARTED_AS.get_or_init(|| own_exe().and_then(|exe| Stamp::of(&exe)));
}

/// The goatty installed over this one since it started (by a package
/// manager, `goatty update` or another goatty): what the next start runs.
/// `None` while it's the same version. Cheap as long as the file is the
/// same; blocks for a moment when it isn't.
pub fn replaced_by() -> Option<Version> {
    static LAST: Mutex<LastLook> = Mutex::new(None);
    replacement(&own_exe()?, STARTED_AS.get()?.as_ref()?, &LAST).filter(|v| *v != super::release::current())
}

/// The program file last looked at, and its version.
type LastLook = Option<(Stamp, Version)>;

/// The version of `exe` if it isn't the file it was (`started`) any more.
fn replacement(exe: &Path, started: &Stamp, last: &Mutex<LastLook>) -> Option<Version> {
    let now = Stamp::of(exe)?;
    if now == *started {
        return None;
    }
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((stamp, v)) = &*last
        && *stamp == now
    {
        return Some(v.clone());
    }
    // Half installed it doesn't run yet: the next look asks again.
    let v = version_of(exe)?;
    *last = Some((now, v.clone()));
    Some(v)
}

/// What `exe --version` says (`goatty 0.5.0`).
fn version_of(exe: &Path) -> Option<Version> {
    let out = std::process::Command::new(exe).arg("--version").stdin(std::process::Stdio::null()).output().ok()?;
    parse_version_line(&String::from_utf8_lossy(&out.stdout))
}

fn parse_version_line(line: &str) -> Option<Version> {
    Version::parse(line.trim().strip_prefix("goatty ")?).ok()
}

static DETECTED: std::sync::OnceLock<Install> = std::sync::OnceLock::new();

/// [`detect`], once per process.
pub fn detected() -> &'static Install {
    DETECTED.get_or_init(detect)
}

/// [`detected`] if it's known yet (for drawing, which mustn't wait on it).
pub fn detected_now() -> Option<&'static Install> {
    DETECTED.get()
}

/// How this goatty was installed.
pub fn detect() -> Install {
    if cfg!(debug_assertions) {
        return Install::Dev;
    }
    let Some(exe) = own_exe() else { return Install::Manual };
    // Windows' canonical paths start with `\\?\`, which `starts_with` would trip over.
    let exe = if cfg!(windows) { exe } else { exe.canonicalize().unwrap_or(exe) };
    let env = Env {
        home: goatty_shell::Dirs::home_dir(),
        local_app_data: std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        exists: &|p| p.exists(),
        owner: &package_owner,
    };
    detect_in(&exe, &env)
}

/// What [`detect_in`] looks at (swapped out in tests).
struct Env<'a> {
    home: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    exists: &'a dyn Fn(&Path) -> bool,
    owner: &'a dyn Fn(&Path) -> Option<Manager>,
}

fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        let parts = |p: &Path| p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
        parts(a) == parts(b)
    } else {
        a == b
    }
}

fn detect_in(exe: &Path, env: &Env<'_>) -> Install {
    // cargo's target/<profile>/goatty, next to a Cargo.toml.
    if exe
        .ancestors()
        .any(|a| a.file_name().is_some_and(|n| n == "target") && a.parent().is_some_and(|p| (env.exists)(&p.join("Cargo.toml"))))
    {
        return Install::Dev;
    }
    // …/goatty.app/Contents/MacOS/goatty
    let bundle = exe.parent().filter(|p| p.ends_with("Contents/MacOS")).and_then(|p| p.parent()?.parent());
    if let Some(bundle) = bundle.filter(|b| b.extension().is_some_and(|e| e == "app")) {
        let cask = ["/opt/homebrew/Caskroom/goatty", "/usr/local/Caskroom/goatty"];
        if cask.iter().any(|c| (env.exists)(Path::new(c))) {
            return Install::Managed(Manager::Homebrew);
        }
        return Install::MacApp { bundle: bundle.to_path_buf() };
    }
    if let (Some(dir), Some(local)) = (exe.parent(), &env.local_app_data)
        && same_path(dir, &local.join("Programs").join("goatty"))
    {
        return Install::Msi;
    }
    if let Some(home) = &env.home
        && same_path(exe, &home.join(".local").join("bin").join("goatty"))
    {
        return Install::Archive;
    }
    if (exe.starts_with("/usr") || exe.starts_with("/opt"))
        && let Some(m) = (env.owner)(exe)
    {
        return Install::Managed(m);
    }
    Install::Manual
}

/// The package manager that installed `exe` (Linux).
fn package_owner(exe: &Path) -> Option<Manager> {
    if let Ok(entries) = std::fs::read_dir("/var/lib/pacman/local") {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("goatty-bin-") {
                return Some(Manager::Aur);
            }
            if name.starts_with("goatty-prerelease-bin-") {
                return Some(Manager::AurPrerelease);
            }
            if name.strip_prefix("goatty-").is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit())) {
                return Some(Manager::Pacman);
            }
        }
    }
    if Path::new("/var/lib/dpkg/info/goatty.list").exists() {
        return Some(Manager::Deb);
    }
    let rpm = std::process::Command::new("rpm")
        .arg("-qf")
        .arg(exe)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if rpm.is_ok_and(|s| s.success()) {
        return Some(Manager::Rpm);
    }
    None
}

/// What an install did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    /// The files are replaced: the next start of goatty runs the new version.
    Ready,
    /// A helper installs once this process exits (Windows), then starts goatty
    /// again when asked to. The caller must quit now.
    AfterExit,
}

/// Where downloads and the Windows installer's result go.
pub fn work_dir() -> Result<PathBuf> {
    let dirs = goatty_shell::Dirs::from_env().context("no home directory")?;
    Ok(dirs.cache.join("update"))
}

/// Download `asset`, checking its sha256.
fn download(asset: &Asset, cache: &Path, progress: &mut dyn FnMut(u64) -> bool) -> Result<Vec<u8>> {
    let bytes = fetch::Curl { cache: cache.to_path_buf() }
        .fetch_progress(&asset.url, progress)
        .with_context(|| format!("couldn't download {}", asset.name))?;
    let got = goatty_plugin::bundle::sha256_hex(&bytes);
    if got != asset.sha256 {
        bail!("{} doesn't match SHA256SUMS (got {got}, expected {}); try again", asset.name, asset.sha256);
    }
    Ok(bytes)
}

/// The asset `install` installs from `release`.
pub fn asset_for(install: &Install, release: &Release) -> Result<Asset> {
    let found = match install {
        Install::Archive => release.asset(&[&format!("{}-linux", arch())], "tar.gz"),
        Install::MacApp { .. } => release.asset(&["universal-macos", &format!("{}-macos", arch())], "zip"),
        Install::Msi => release.asset(&["x86_64-windows"], "msi"),
        _ => bail!("goatty doesn't update {} itself", install.describe()),
    };
    found.with_context(|| format!("goatty {} has no package for this computer yet", release.version))
}

/// Install `release` over `install`. `relaunch`: start goatty again after a
/// Windows install. `progress` gets the bytes downloaded so far.
pub fn install(install: &Install, release: &Release, relaunch: bool, progress: &mut dyn FnMut(u64) -> bool) -> Result<Installed> {
    let asset = asset_for(install, release)?;
    let work = work_dir()?;
    std::fs::create_dir_all(&work).with_context(|| format!("create {}", work.display()))?;
    let bytes = download(&asset, &work, progress)?;
    match install {
        Install::Archive => install_archive(&asset, &bytes, &work).map(|()| Installed::Ready),
        Install::MacApp { bundle } => install_app(&bytes, bundle).map(|()| Installed::Ready),
        Install::Msi => install_msi(&asset, &bytes, &work, relaunch).map(|()| Installed::AfterExit),
        _ => unreachable!("asset_for refused it"),
    }
}

/// Unpack the Linux archive and run its `install.sh`, as `get-goatty.sh` does.
fn install_archive(asset: &Asset, bytes: &[u8], work: &Path) -> Result<()> {
    let dir = tempfile::Builder::new().prefix("archive-").tempdir_in(work).context("make a folder to unpack into")?;
    goatty_plugin::archive::unpack(goatty_plugin::manifest::AssetFormat::TarGz, bytes, dir.path())?;
    let name = asset.name.trim_end_matches(".tar.gz");
    let script = dir.path().join(name).join("install.sh");
    if !script.is_file() {
        bail!("{} has no install.sh", asset.name);
    }
    let out = std::process::Command::new("sh")
        .arg(&script)
        .stdin(std::process::Stdio::null())
        .output()
        .context("run the archive's install.sh")?;
    if !out.status.success() {
        bail!("install.sh failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Swap `bundle` for the `goatty.app` in the release's `.zip`, as
/// `get-goatty.sh` does: unpacked next to it (same volume) and renamed into
/// place, the old one back if that fails. A running goatty keeps its open files.
fn install_app(bytes: &[u8], bundle: &Path) -> Result<()> {
    let parent = bundle.parent().context("goatty.app has no folder")?;
    let stage = tempfile::Builder::new()
        .prefix(".goatty-update-")
        .tempdir_in(parent)
        .with_context(|| format!("can't write to {}; install the new version from the release page", parent.display()))?;
    let zip = stage.path().join("goatty.zip");
    std::fs::write(&zip, bytes).context("save the download")?;
    let x = stage.path().join("x");
    let ditto = std::process::Command::new("ditto").arg("-x").arg("-k").arg(&zip).arg(&x).status();
    match ditto {
        Ok(s) if s.success() => {}
        Ok(s) => bail!("ditto couldn't unpack the download ({s})"),
        Err(_) => {
            std::fs::create_dir_all(&x)?;
            goatty_plugin::archive::unpack(goatty_plugin::manifest::AssetFormat::Zip, bytes, &x)?;
        }
    }
    let new = x.join("goatty.app");
    if !new.join("Contents/MacOS/goatty").is_file() {
        bail!("the download has no goatty.app");
    }
    let old = stage.path().join("old.app");
    std::fs::rename(bundle, &old).with_context(|| format!("move {} aside", bundle.display()))?;
    if let Err(e) = std::fs::rename(&new, bundle) {
        let _ = std::fs::rename(&old, bundle);
        return Err(e).with_context(|| format!("move the new goatty.app to {}", bundle.display()));
    }
    Ok(())
}

/// The file the Windows helper writes msiexec's exit code to.
pub fn msi_result_file(work: &Path) -> PathBuf {
    work.join("msi-result.txt")
}

/// Save the MSI and start a helper that waits for this process to exit, runs
/// it with a progress window and no other prompts (like `get-goatty.ps1`),
/// writes its exit code for the next goatty to report, and starts goatty again.
fn install_msi(asset: &Asset, bytes: &[u8], work: &Path, relaunch: bool) -> Result<()> {
    let msi = work.join(&asset.name);
    std::fs::write(&msi, bytes).with_context(|| format!("save {}", msi.display()))?;
    let log = work.join("msi.log");
    let result = msi_result_file(work);
    let _ = std::fs::remove_file(&result);
    let exe = own_exe().context("where is goatty.exe?")?;
    let script = msi_script(std::process::id(), &msi, &log, &result, relaunch.then_some(exe.as_path()));
    spawn_detached_powershell(&script)
}

/// PowerShell single-quoted string.
fn ps_quote(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "''"))
}

fn msi_script(pid: u32, msi: &Path, log: &Path, result: &Path, relaunch: Option<&Path>) -> String {
    let (msi_q, log_q, result_q) = (ps_quote(msi), ps_quote(log), ps_quote(result));
    let mut s = format!(
        "$ErrorActionPreference = 'SilentlyContinue'\n\
         Wait-Process -Id {pid} -Timeout 120\n\
         $p = Start-Process -FilePath msiexec.exe -Wait -PassThru -ArgumentList @('/i', ('\"' + {msi_q} + '\"'), '/passive', '/norestart', '/l*v', ('\"' + {log_q} + '\"'))\n\
         Set-Content -LiteralPath {result_q} -Value $p.ExitCode\n\
         Remove-Item -LiteralPath {msi_q} -Force\n"
    );
    if let Some(exe) = relaunch {
        s.push_str(&format!("Start-Process -FilePath {}\n", ps_quote(exe)));
    }
    s
}

/// Start the helper so that it outlives goatty: in a hidden console of its
/// own, in a process group and (where the job allows it) outside goatty's job.
///
/// Not `DETACHED_PROCESS`: `powershell.exe` started without any console
/// exits without running its script, so the MSI never ran and goatty never
/// came back after "Install and restart". `CREATE_NO_WINDOW` gives it a
/// console nobody sees (Win32 ignores it next to `DETACHED_PROCESS`).
#[cfg(windows)]
fn spawn_detached_powershell(script: &str) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // -EncodedCommand takes UTF-16LE base64, so no quoting goes wrong.
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64_encode(&utf16);
    let spawn = |flags: u32| {
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-EncodedCommand"])
            .arg(&encoded)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    let base = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
    // Outlive a job object goatty may run in; not every job allows that.
    spawn(base | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| spawn(base)).context("start the installer helper")?;
    Ok(())
}

#[cfg(not(windows))]
fn spawn_detached_powershell(_script: &str) -> Result<()> {
    bail!("the Windows installer only runs on Windows")
}

#[cfg(any(windows, test))]
fn base64_encode(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ABC[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

/// Another goatty.exe runs (a window): the MSI couldn't replace it (Windows).
pub fn other_goatty_running() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("tasklist.exe")
            .args(["/FI", "IMAGENAME eq goatty.exe", "/FO", "CSV", "/NH"])
            .stdin(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let Ok(out) = out else { return false };
        let me = std::process::id().to_string();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split(',').nth(1).map(|pid| pid.trim_matches('"').to_string()))
            .any(|pid| pid != me)
    }
    #[cfg(not(windows))]
    false
}

/// Start goatty again once this process has exited (after an update, or
/// "Restart goatty"). Waiting matters: a goatty started while this one runs
/// would hand its window over to this one.
pub fn relaunch_after_exit() -> Result<()> {
    let exe = own_exe().context("where is goatty?")?;
    #[cfg(windows)]
    {
        let script = format!("Wait-Process -Id {} -Timeout 60\nStart-Process -FilePath {}\n", std::process::id(), ps_quote(&exe));
        spawn_detached_powershell(&script)
    }
    #[cfg(not(windows))]
    {
        // A Mac app starts through Launch Services, so it gets its Dock icon.
        let bundle = exe.parent().filter(|p| p.ends_with("Contents/MacOS")).and_then(|p| p.parent()?.parent()).map(Path::to_path_buf);
        let start = match &bundle {
            Some(_) if cfg!(target_os = "macos") => r#"exec open -n "$2""#,
            _ => r#"exec "$2" </dev/null >/dev/null 2>&1"#,
        };
        let target = bundle.filter(|_| cfg!(target_os = "macos")).unwrap_or(exe);
        let script = format!(r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; {start}"#);
        std::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .arg("sh")
            .arg(std::process::id().to_string())
            .arg(&target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("start goatty again")?;
        Ok(())
    }
}

/// The Windows installer's result from the last update, once: `Some(code)`
/// when it failed (0 and 3010, "restart Windows to finish", are fine).
pub fn take_msi_failure() -> Option<(i32, PathBuf)> {
    let work = work_dir().ok()?;
    let file = msi_result_file(&work);
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    let code: i32 = text.trim().parse().ok()?;
    (code != 0 && code != 3010 && code != 1602).then(|| (code, work.join("msi.log")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(exists: &'a dyn Fn(&Path) -> bool, owner: &'a dyn Fn(&Path) -> Option<Manager>) -> Env<'a> {
        Env { home: Some("/home/u".into()), local_app_data: Some(r"C:\Users\u\AppData\Local".into()), exists, owner }
    }

    #[test]
    fn version_lines() {
        assert_eq!(parse_version_line("goatty 0.4.8-rc.2\n"), Some(Version::parse("0.4.8-rc.2").unwrap()));
        assert_eq!(parse_version_line("goatty: error while loading shared libraries"), None);
        assert_eq!(parse_version_line(""), None);
    }

    #[cfg(unix)]
    #[test]
    fn notices_a_goatty_installed_over_the_running_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("goatty");
        // Like a package manager: a new file moved into place.
        let put = |script: &str| {
            let new = dir.path().join("new");
            std::fs::write(&new, script).unwrap();
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::rename(&new, &exe).unwrap();
        };
        put("#!/bin/sh\necho goatty 1.0.0\n");
        let started = Stamp::of(&exe).unwrap();
        let last = Mutex::new(None);
        assert_eq!(replacement(&exe, &started, &last), None, "still the same file");
        put("#!/bin/sh\nexit 127 # not complete yet\n");
        assert_eq!(replacement(&exe, &started, &last), None, "can't say yet");
        put("#!/bin/sh\necho goatty 1.10.0\n");
        // A test forking meanwhile may hold the script open for writing (ETXTBSY).
        let found = (0..50).find_map(|_| {
            replacement(&exe, &started, &last).or_else(|| {
                std::thread::sleep(std::time::Duration::from_millis(20));
                None
            })
        });
        assert_eq!(found, Some(Version::new(1, 10, 0)));
        std::fs::remove_file(&exe).unwrap();
        assert_eq!(replacement(&exe, &started, &last), None, "gone for a moment while it's replaced");
    }

    #[test]
    fn detects_how_goatty_was_installed() {
        let none = |_: &Path| false;
        let no_owner = |_: &Path| None;
        let e = env(&none, &no_owner);
        assert_eq!(detect_in(Path::new("/home/u/.local/bin/goatty"), &e), Install::Archive);
        assert_eq!(detect_in(Path::new("/opt/somewhere/goatty"), &e), Install::Manual);
        assert_eq!(
            detect_in(Path::new("/Applications/goatty.app/Contents/MacOS/goatty"), &e),
            Install::MacApp { bundle: "/Applications/goatty.app".into() }
        );
        let aur = |_: &Path| Some(Manager::Aur);
        assert_eq!(detect_in(Path::new("/usr/bin/goatty"), &env(&none, &aur)), Install::Managed(Manager::Aur));
        // Only paths a package manager could own are asked about.
        assert_eq!(detect_in(Path::new("/home/u/bin/goatty"), &env(&none, &aur)), Install::Manual);

        let cargo = |p: &Path| p == Path::new("/src/goatty/Cargo.toml");
        assert_eq!(detect_in(Path::new("/src/goatty/target/release/goatty"), &env(&cargo, &no_owner)), Install::Dev);
        let cask = |p: &Path| p == Path::new("/opt/homebrew/Caskroom/goatty");
        assert_eq!(
            detect_in(Path::new("/Applications/goatty.app/Contents/MacOS/goatty"), &env(&cask, &no_owner)),
            Install::Managed(Manager::Homebrew)
        );
    }

    #[cfg(windows)]
    #[test]
    fn detects_the_msi_install() {
        let none = |_: &Path| false;
        let no_owner = |_: &Path| None;
        let e = env(&none, &no_owner);
        assert_eq!(detect_in(Path::new(r"C:\Users\u\AppData\Local\Programs\goatty\goatty.exe"), &e), Install::Msi);
        assert_eq!(detect_in(Path::new(r"c:\users\u\appdata\local\programs\GOATTY\goatty.exe"), &e), Install::Msi);
        assert_eq!(detect_in(Path::new(r"C:\Tools\goatty\goatty.exe"), &e), Install::Manual);
    }

    #[test]
    fn picks_the_asset_for_the_install() {
        let v = "0.9.0";
        let sums = [
            format!("goatty-{v}-x86_64-linux.tar.gz"),
            format!("goatty-{v}-universal-macos.zip"),
            format!("goatty-{v}-x86_64-windows.msi"),
        ]
        .iter()
        .map(|n| format!("{}  {n}\n", "a".repeat(64)))
        .collect::<String>();
        let r = Release::parse(&sums).unwrap();
        assert!(
            asset_for(&Install::MacApp { bundle: "/Applications/goatty.app".into() }, &r).unwrap().name.ends_with("universal-macos.zip")
        );
        assert!(asset_for(&Install::Msi, &r).unwrap().name.ends_with(".msi"));
        assert!(asset_for(&Install::Managed(Manager::Aur), &r).is_err());
        assert!(asset_for(&Install::Manual, &r).is_err());
        if arch() == "x86_64" {
            assert!(asset_for(&Install::Archive, &r).unwrap().name.ends_with("x86_64-linux.tar.gz"));
        } else {
            assert!(asset_for(&Install::Archive, &r).is_err());
        }
    }

    #[test]
    fn msi_script_quotes_paths_and_relaunches_when_asked() {
        let s = msi_script(42, Path::new(r"C:\Users\o'neil\c\goatty.msi"), Path::new(r"C:\l.log"), Path::new(r"C:\r.txt"), None);
        assert!(s.contains("Wait-Process -Id 42"), "{s}");
        assert!(s.contains(r"'C:\Users\o''neil\c\goatty.msi'"), "{s}");
        assert!(s.contains("'/passive'"), "{s}");
        assert!(!s.contains("Start-Process -FilePath 'C"), "{s}");
        let s = msi_script(42, Path::new("m"), Path::new("l"), Path::new("r"), Some(Path::new(r"C:\goatty.exe")));
        assert!(s.ends_with("Start-Process -FilePath 'C:\\goatty.exe'\n"), "{s}");
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    fn targz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        for (path, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, path, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn archive_install_runs_install_sh() {
        if cfg!(windows) {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("ran");
        let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
        let name = "goatty-0.9.0-x86_64-linux";
        let bytes = targz(&[(&format!("{name}/install.sh"), script.as_bytes())]);
        let asset = Asset { name: format!("{name}.tar.gz"), sha256: String::new(), url: String::new() };
        install_archive(&asset, &bytes, tmp.path()).unwrap();
        assert!(marker.exists());
        let bad = targz(&[("other/x", b"")]);
        assert!(install_archive(&asset, &bad, tmp.path()).is_err());
    }
}
