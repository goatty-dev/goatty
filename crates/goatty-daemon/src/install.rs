//! Updating this goattyd with a build a client uploads over the protocol
//! (`Platform`, `InstallDaemon`, v19), for hosts reached without SSH: the
//! tailnet. The upload goes through the same install script an SSH install
//! runs (`goatty_client::remote::unix_install_script`), so it lands in the
//! same place with the same checks (size, `--version`), and the client then
//! sends `Restart` with the path it reports.
//!
//! A client that can reach this daemon can already start any program here
//! (`Create`, `Run`), so this gives it nothing it didn't have.

use anyhow::{Result, bail};

/// Larger than any goattyd: a bad `total` doesn't fill the disk.
const MAX_TOTAL: u64 = 256 << 20;

/// The goattyd build this host takes, named as release archives name them
/// (`goatty_client::remote::find_bundled`).
pub(crate) fn platform() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

/// An upload under way on one connection: the install script runs from its
/// first part and reads the binary from its stdin.
pub(crate) struct Upload {
    name: String,
    version: String,
    total: u64,
    written: u64,
    child: Option<std::process::Child>,
}

impl Upload {
    pub(crate) fn start(name: String, version: String, total: u64) -> Result<Self> {
        if !goatty_client::remote::valid_install_build(&name, &version) {
            bail!("not a goattyd build: {name} {version}");
        }
        if total == 0 || total > MAX_TOTAL {
            bail!("a goattyd of {total} bytes is not one");
        }
        if cfg!(windows) {
            bail!("goattyd doesn't update itself on Windows");
        }
        use std::process::{Command, Stdio};
        let script = goatty_client::remote::unix_install_script(total, &name, &version);
        let child = Command::new("sh").arg("-c").arg(script).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        log::info!("installing {name} from a client ({total} bytes)");
        Ok(Self { name, version, total, written: 0, child: Some(child) })
    }

    /// Whether a part with these fields continues this upload.
    pub(crate) fn continues(&self, name: &str, version: &str, total: u64, offset: u64) -> bool {
        self.name == name && self.version == version && self.total == total && self.written == offset
    }

    pub(crate) fn is_complete(&self) -> bool {
        self.written == self.total
    }

    /// Append a part. An error ends the upload (the script failed, or the
    /// part runs past `total`).
    pub(crate) fn write(&mut self, data: &[u8]) -> Result<()> {
        use std::io::Write as _;
        if self.written + data.len() as u64 > self.total {
            bail!("the upload is longer than announced");
        }
        let Some(stdin) = self.child.as_mut().and_then(|c| c.stdin.as_mut()) else { bail!("the upload is closed") };
        if let Err(e) = stdin.write_all(data) {
            // The script stopped reading: its own words say why.
            let why = self.finish().err().map_or_else(|| e.to_string(), |e| format!("{e:#}"));
            bail!("{why}");
        }
        self.written += data.len() as u64;
        Ok(())
    }

    /// Close the upload and wait for the script: where the new build is.
    pub(crate) fn finish(&mut self) -> Result<String> {
        let Some(mut child) = self.child.take() else { bail!("the upload is closed") };
        drop(child.stdin.take());
        let out = child.wait_with_output()?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let why = stderr.lines().chain(stdout.lines()).map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("no output");
            bail!("installing {} failed: {why}", self.name);
        }
        match stdout.lines().find_map(|l| l.strip_prefix("installed ")) {
            Some(path) => {
                log::info!("installed {path}");
                Ok(path.trim().to_string())
            }
            None => bail!("the install script didn't say where it put {}", self.name),
        }
    }
}

impl Drop for Upload {
    /// Given up halfway (connection gone, a new upload): closing stdin makes
    /// the script find the upload short and remove it.
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            let _ = std::thread::Builder::new().name("install-reap".into()).spawn(move || child.wait());
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn refuses_bad_builds() {
        assert!(Upload::start("goattyd-1.0.0-p19\"; rm -rf ~".into(), "1.0.0".into(), 10).is_err());
        assert!(Upload::start("sh".into(), "1.0.0".into(), 10).is_err());
        assert!(Upload::start("goattyd-1.0.0-p19".into(), "1.0.0".into(), 0).is_err());
        assert!(Upload::start("goattyd-1.0.0-p19".into(), "1.0.0".into(), MAX_TOTAL + 1).is_err());
    }

    #[test]
    fn platform_names_a_release_target() {
        let p = platform();
        assert!(p.ends_with(std::env::consts::OS) && p.starts_with(std::env::consts::ARCH));
    }
}
