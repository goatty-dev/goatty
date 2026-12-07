//! The latest goatty release, read the way the one-line installers read it:
//! `releases/latest/download/SHA256SUMS` lists every asset with its checksum,
//! and the asset names carry the version (`goatty-<version>-<target>.<ext>`).
//! No GitHub API, so no rate limit, and GitHub's "latest" never points at a
//! pre-release.
//!
//! On the pre-release channel (#489) goatty also reads the repository's
//! `releases.atom` feed (no rate limit either) for the newest tags, and takes
//! the newest pre-release that is newer than the latest release and already
//! has its `SHA256SUMS` (the last file a release gets).

use anyhow::{Context, Result, bail};
use goatty_config::UpdateChannel;
use goatty_plugin::fetch::Fetch;
use semver::Version;

pub const REPO: &str = env!("CARGO_PKG_REPOSITORY");

/// The version of this goatty.
pub fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the crate version is semver")
}

/// Where the latest release's files are.
pub fn latest_url() -> String {
    format!("{REPO}/releases/latest/download")
}

/// A published release: its version and its assets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// (sha256, file name) from `SHA256SUMS`.
    pub assets: Vec<(String, String)>,
}

/// An asset of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub sha256: String,
    pub url: String,
}

impl Release {
    /// Fetch the latest full release's `SHA256SUMS`.
    pub fn latest(fetch: &dyn Fetch) -> Result<Self> {
        Self::from_sums(fetch, &format!("{}/SHA256SUMS", latest_url()))
    }

    /// The newest release on `channel`.
    pub fn newest(fetch: &dyn Fetch, channel: UpdateChannel) -> Result<Self> {
        let stable = Self::latest(fetch)?;
        if channel == UpdateChannel::Stable {
            return Ok(stable);
        }
        let feed = match fetch.fetch(&format!("{REPO}/releases.atom")) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) => {
                log::info!("update check: couldn't read the releases feed: {e:#}");
                return Ok(stable);
            }
        };
        let mut pre: Vec<Version> = feed_versions(&feed).into_iter().filter(|v| !v.pre.is_empty() && *v > stable.version).collect();
        pre.sort();
        // A release still being published has no SHA256SUMS yet: the one before it.
        for v in pre.iter().rev() {
            match Self::from_sums(fetch, &format!("{REPO}/releases/download/v{v}/SHA256SUMS")) {
                Ok(r) if r.version == *v => return Ok(r),
                Ok(r) => log::info!("update check: v{v}'s SHA256SUMS lists goatty {}", r.version),
                Err(e) => log::info!("update check: {e:#}"),
            }
        }
        Ok(stable)
    }

    fn from_sums(fetch: &dyn Fetch, url: &str) -> Result<Self> {
        let bytes = fetch.fetch(url).with_context(|| format!("couldn't read {url}"))?;
        Self::parse(std::str::from_utf8(&bytes).context("SHA256SUMS isn't text")?)
    }

    /// Parse `SHA256SUMS` (`<sha256>  <file>` lines).
    pub fn parse(text: &str) -> Result<Self> {
        let mut assets = Vec::new();
        let mut version: Option<Version> = None;
        for line in text.lines() {
            let Some((sha, name)) = line.trim_end().split_once("  ") else { continue };
            let name = name.trim_start_matches('*');
            if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) || name.contains(['/', '\\']) || name.is_empty() {
                continue;
            }
            if let Some(v) = asset_version(name) {
                match &version {
                    None => version = Some(v),
                    Some(have) if *have != v => bail!("SHA256SUMS lists goatty {have} and {v}"),
                    Some(_) => {}
                }
            }
            assets.push((sha.to_ascii_lowercase(), name.to_string()));
        }
        let Some(version) = version else { bail!("SHA256SUMS lists no goatty package") };
        Ok(Self { version, assets })
    }

    /// Newer than this goatty.
    pub fn is_newer(&self) -> bool {
        self.version > current()
    }

    /// The asset `goatty-<version>-<target>.<ext>`, trying `targets` in order.
    pub fn asset(&self, targets: &[&str], ext: &str) -> Option<Asset> {
        targets.iter().find_map(|target| {
            let want = format!("goatty-{}-{target}.{ext}", self.version);
            self.assets.iter().find(|(_, name)| *name == want).map(|(sha, name)| Asset {
                name: name.clone(),
                sha256: sha.clone(),
                url: format!("{REPO}/releases/download/v{}/{name}", self.version),
            })
        })
    }

    /// The release's page (its notes).
    pub fn notes_url(&self) -> String {
        format!("{REPO}/releases/tag/v{}", self.version)
    }
}

/// The CPU name in goatty's asset names.
pub fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        _ => "x86_64",
    }
}

/// The versions of the release tags (`v0.5.0-rc.1`) a `releases.atom` feed links.
fn feed_versions(feed: &str) -> Vec<Version> {
    feed.split("/releases/tag/v")
        .skip(1)
        .filter_map(|rest| Version::parse(&rest[..rest.find(['"', '<', '\'', ' ']).unwrap_or(rest.len())]).ok())
        .collect()
}

/// The version in a package's name: `goatty-0.5.0-rc.1-x86_64-linux.tar.gz` → 0.5.0-rc.1.
fn asset_version(name: &str) -> Option<Version> {
    let rest = name.strip_prefix("goatty-")?;
    const TARGETS: [&str; 6] =
        ["-x86_64-linux.", "-aarch64-linux.", "-x86_64-macos.", "-aarch64-macos.", "-universal-macos.", "-x86_64-windows."];
    let (end, _) = TARGETS.iter().filter_map(|t| rest.rfind(t).map(|i| (i, t))).max_by_key(|(i, _)| *i)?;
    Version::parse(&rest[..end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMS: &str = "\
1111111111111111111111111111111111111111111111111111111111111111  goatty-0.5.0-x86_64-linux.tar.gz
2222222222222222222222222222222222222222222222222222222222222222  goatty-0.5.0-x86_64-windows.msi
3333333333333333333333333333333333333333333333333333333333333333  goatty-0.5.0-universal-macos.zip
4444444444444444444444444444444444444444444444444444444444444444  goatty_0.5.0_amd64.deb
5555555555555555555555555555555555555555555555555555555555555555  goattyd-x86_64-linux
not a line
";

    #[test]
    fn reads_the_version_and_finds_assets() {
        let r = Release::parse(SUMS).unwrap();
        assert_eq!(r.version, Version::new(0, 5, 0));
        assert_eq!(r.assets.len(), 5);
        let a = r.asset(&["x86_64-linux"], "tar.gz").unwrap();
        assert_eq!(a.sha256, "1".repeat(64));
        assert_eq!(a.url, format!("{REPO}/releases/download/v0.5.0/goatty-0.5.0-x86_64-linux.tar.gz"));
        // The first target the release has.
        assert_eq!(r.asset(&["aarch64-macos", "universal-macos"], "zip").unwrap().name, "goatty-0.5.0-universal-macos.zip");
        assert!(r.asset(&["aarch64-linux"], "tar.gz").is_none());
        assert_eq!(r.notes_url(), format!("{REPO}/releases/tag/v0.5.0"));
    }

    #[test]
    fn pre_release_versions_and_odd_lists() {
        assert_eq!(asset_version("goatty-0.5.0-rc.1-x86_64-linux.tar.gz"), Some(Version::parse("0.5.0-rc.1").unwrap()));
        assert_eq!(asset_version("goatty-1.2.3-universal-macos.dmg"), Some(Version::new(1, 2, 3)));
        assert_eq!(asset_version("goattyd-x86_64-linux"), None);
        assert!(Release::parse("").is_err());
        let mixed = format!("{}  goatty-0.5.0-x86_64-linux.tar.gz\n{}  goatty-0.6.0-x86_64-windows.msi\n", "a".repeat(64), "b".repeat(64));
        assert!(Release::parse(&mixed).is_err());
    }

    #[test]
    fn newer_compares_semver() {
        let r = |v: &str| Release { version: Version::parse(v).unwrap(), assets: vec![] };
        let now = current();
        assert!(!r(&now.to_string()).is_newer());
        assert!(r(&Version::new(now.major, now.minor, now.patch + 1).to_string()).is_newer());
        assert!(!r("0.0.1").is_newer());
    }

    fn sums(v: &str) -> Vec<u8> {
        format!("{}  goatty-{v}-x86_64-linux.tar.gz\n", "a".repeat(64)).into_bytes()
    }

    const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <entry><link rel="alternate" type="text/html" href="https://github.com/goatty-dev/goatty/releases/tag/v0.6.0-rc.2"/><title>v0.6.0-rc.2</title></entry>
  <entry><link rel="alternate" type="text/html" href="https://github.com/goatty-dev/goatty/releases/tag/v0.6.0-rc.1"/><title>v0.6.0-rc.1</title></entry>
  <entry><link rel="alternate" type="text/html" href="https://github.com/goatty-dev/goatty/releases/tag/v0.5.0"/><title>v0.5.0</title></entry>
  <entry><link rel="alternate" type="text/html" href="https://github.com/goatty-dev/goatty/releases/tag/v0.5.0-rc.1"/><title>v0.5.0-rc.1</title></entry>
</feed>"#;

    #[test]
    fn reads_tags_from_the_feed() {
        let v = |s: &str| Version::parse(s).unwrap();
        assert_eq!(feed_versions(FEED), vec![v("0.6.0-rc.2"), v("0.6.0-rc.1"), v("0.5.0"), v("0.5.0-rc.1")]);
        assert!(feed_versions("<feed></feed>").is_empty());
    }

    #[test]
    fn pre_release_channel_takes_the_newest_published_pre_release() {
        let mut f = goatty_plugin::fetch::Fixed::default();
        f.0.insert(format!("{}/SHA256SUMS", latest_url()), sums("0.5.0"));
        f.0.insert(format!("{REPO}/releases.atom"), FEED.as_bytes().to_vec());
        f.0.insert(format!("{REPO}/releases/download/v0.6.0-rc.1/SHA256SUMS"), sums("0.6.0-rc.1"));
        assert_eq!(Release::newest(&f, UpdateChannel::Stable).unwrap().version, Version::new(0, 5, 0));
        // rc.2 has no SHA256SUMS yet: still publishing.
        assert_eq!(Release::newest(&f, UpdateChannel::PreRelease).unwrap().version, Version::parse("0.6.0-rc.1").unwrap());
        f.0.insert(format!("{REPO}/releases/download/v0.6.0-rc.2/SHA256SUMS"), sums("0.6.0-rc.2"));
        assert_eq!(Release::newest(&f, UpdateChannel::PreRelease).unwrap().version, Version::parse("0.6.0-rc.2").unwrap());
        // A full release newer than every pre-release wins.
        f.0.insert(format!("{}/SHA256SUMS", latest_url()), sums("0.6.0"));
        assert_eq!(Release::newest(&f, UpdateChannel::PreRelease).unwrap().version, Version::new(0, 6, 0));
        // Without the feed: the latest release.
        f.0.remove(&format!("{REPO}/releases.atom"));
        assert_eq!(Release::newest(&f, UpdateChannel::PreRelease).unwrap().version, Version::new(0, 6, 0));
    }

    #[test]
    fn latest_fetches_sha256sums() {
        let mut f = goatty_plugin::fetch::Fixed::default();
        f.0.insert(format!("{}/SHA256SUMS", latest_url()), SUMS.as_bytes().to_vec());
        assert_eq!(Release::latest(&f).unwrap().version, Version::new(0, 5, 0));
    }
}
