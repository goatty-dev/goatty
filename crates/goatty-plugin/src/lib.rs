//! goatty plugins (Stage 5): the format and the trust machinery, without
//! any knowledge of where goatty keeps things on a host (that's
//! `goatty-shell::plugins`).
//!
//! * [`manifest`]: `plugin.toml`: identity, packages (pinned downloads),
//!   settings, aliases, environment, config files, zsh code,
//! * [`schema`]: settings values: defaults, validation, lenient resolution,
//! * [`commands`]: palette commands that ask for input and type a command line,
//! * [`snippets`]: command lines with blanks, suggestion sources, expansions,
//! * [`alias`]: a plugin's aliases as rows for the GUI and CLI,
//! * [`template`]: how setting values reach aliases, variables and files,
//! * [`permissions`]: what a plugin may do, derived from its manifest,
//! * [`zsh`]: a plugin's shell integration, rendered and quoted,
//! * [`bundle`]: a plugin directory as checksummed files,
//! * [`index`] + [`sign`]: registries, their signed index, verification,
//! * [`fetch`]: HTTPS downloads through curl/wget,
//! * [`archive`]: unpacking package downloads (tar.gz/xz/zst, zip),
//! * [`api`]: plugin operations as JSON (protocol, GUI),
//! * [`changes`]: what an update changes, for a review that shows only that,
//! * [`showcase`]: how galleries show a plugin (`showcase.toml`),
//! * [`personal`]: personal plugins: the scaffold, and the bundle the
//!   shared shell config carries to the user's other hosts.
//!
//! The `goatty-plugin` binary wraps these for plugin authors (`new`,
//! `validate`, `render`, `hash`) and registry maintainers (`index build`,
//! `index sign`, `index verify`, `keygen`). See `docs/plugins.md`.

pub mod alias;
pub mod api;
pub mod archive;
pub mod bundle;
pub mod changes;
pub mod commands;
pub mod fetch;
pub mod index;
pub mod manifest;
pub mod permissions;
pub mod personal;
pub mod powershell;
pub mod schema;
pub mod showcase;
pub mod sign;
pub mod snippets;
pub mod template;
pub mod version;
pub mod zsh;

pub use manifest::Manifest;
pub use permissions::Permission;

/// The goatty version plugins are checked against (`compat.goatty`).
pub const GOATTY_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether goatty `version` meets a plugin's `compat.goatty` requirement
/// `req`. An unparseable requirement or version doesn't stop a plugin.
///
/// A pre-release counts as the release it leads up to: `0.5.0-rc.1`
/// meets `>=0.4.0` and `>=0.5.0`. Plain semver matching would refuse both,
/// because a requirement without a pre-release never matches one (#489).
pub fn goatty_meets(req: &str, version: &str) -> bool {
    let (Ok(req), Ok(v)) = (semver::VersionReq::parse(req), semver::Version::parse(version)) else { return true };
    req.matches(&v) || req.matches(&semver::Version::new(v.major, v.minor, v.patch))
}

/// `"<arch>-<os>"` of this build (`x86_64-linux`).
pub fn current_target() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

#[cfg(test)]
mod tests {
    use super::goatty_meets;

    #[test]
    fn pre_releases_count_as_their_release() {
        assert!(goatty_meets(">=0.4.0", "0.4.4"));
        assert!(goatty_meets(">=0.4.0", "0.4.4-rc.1"), "#489");
        assert!(goatty_meets(">=0.5.0", "0.5.0-rc.1"));
        assert!(goatty_meets("^0.4", "0.4.4-rc.1"));
        assert!(goatty_meets(">=0.5.0-rc.2", "0.5.0-rc.2"));
        assert!(!goatty_meets(">=0.5.0", "0.4.4-rc.1"));
        assert!(!goatty_meets("<0.4.4", "0.4.4-rc.1"), "rc.1 is 0.4.4 for plugins");
        assert!(goatty_meets("not a req", "0.4.4"));
        assert!(goatty_meets(">=0.4.0", "dev"));
    }
}
