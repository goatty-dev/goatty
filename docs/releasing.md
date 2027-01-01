# Releasing

The version lives in one place: `version` under `[workspace.package]` in the root `Cargo.toml`. All crates inherit it. Binaries report it (`goatty --version`) and the remote install checks it. A release is that version tagged `v<version>`, for example `v0.2.0`. Versions follow semver. A version with a suffix such as `0.3.0-rc.1` is published as a GitHub pre-release.

## Cut a release

```sh
just bump 0.2.0        # = scripts/bump-version.sh 0.2.0
```

It needs `git`, `cargo` and an authenticated `gh`. On Windows, `just` runs the script with Git for Windows' bash. The script branches `release/v0.2.0` off `origin/main`, sets the version in `Cargo.toml` and `Cargo.lock`, pushes the branch and opens a pull request. For a stable release it also starts the [changelog](#changelog), which you write in that pull request. When you merge the pull request, `.github/workflows/release.yml` sees the version change on `main` and does the rest:

1. **plan** reads the version and compares it with the previous `main` commit. If the version is unchanged, or its tag already exists, nothing else runs.
2. **remote-goattyd** builds static (musl) goattyds for x86_64 and aarch64 with cargo-zigbuild, and **remote-goattyd-macos** builds goattyds for Apple silicon and Intel Macs on macos-latest (macOS 11 or newer, signed ad hoc: a file copied over SSH has no quarantine flag, so Gatekeeper never checks it). goatty uploads these to remote hosts; the Linux and Windows packages carry both kinds.
3. **linux** builds `goatty` and `goattyd` with the `dist` profile on ubuntu-22.04 (x86_64) and ubuntu-22.04-arm (aarch64). The binaries then need glibc 2.35 or newer. The job runs `scripts/package.sh`, which makes the release archive and, with [nfpm](https://nfpm.goreleaser.com) (`packaging/nfpm.yaml`), the `.deb`, `.rpm` and Arch packages.
4. **test-packages** installs each package in a clean Ubuntu 22.04, Ubuntu 24.04, Debian 12, Fedora and Arch container and runs the binaries, on x86_64 and, except Arch (it has no aarch64 image), on aarch64. The aarch64 Arch package is published untested and the AUR packages are x86_64 only. A wrong dependency name or a missing library fails the release here. Then the GUI must draw its first window under Xvfb with mesa's software Vulkan driver ([GUI smoke test](#gui-smoke-test)).
   **test-aur** builds both AUR packages, goatty-bin and goatty-prerelease-bin (`packaging/aur/PKGBUILD`), with makepkg from this run's archive, then installs and runs each on a clean Arch, the GUI smoke test included. It tests pre-releases too, although goatty-bin only publishes stable releases.
5. **windows** builds `goatty.exe` and `goattyd.exe` with the `dist` profile on windows-latest, with the C runtime linked statically (a fresh Windows has no `vcruntime140.dll`; the job checks with `dumpbin`). `scripts/package-windows.ps1` makes the per-user MSI (WiX 5, `packaging/windows/goatty.wxs`), the portable `.zip` and `goattyd-x86_64-windows.exe` for remote Windows hosts. It also builds the same MSI as version 0.0.1 for the next step.
   **test-windows** runs `scripts/test-windows-install.ps1` on a clean runner: the `.zip` runs and its GUI draws its first window, the MSI upgrades the 0.0.1 install while its goattyd is running (no reboot, one installed product afterwards), puts goatty on `PATH`, in the Start Menu and on the desktop, the installed GUI draws its first window too, and uninstalling removes all of it; then `DESKTOPSHORTCUT=0` leaves out the desktop shortcut and an upgrade keeps it left out.
6. **macos** builds `goatty` and `goattyd` with the `dist` profile on macos-latest for aarch64 and x86_64 (macOS 11 or newer) and runs `scripts/package-macos.sh --universal`: one universal `goatty.app` (both programs in `Contents/MacOS`, the static Linux goattyds and `goattyd-<arch>-macos` in `Contents/Resources/remote`), as `goatty-<version>-universal-macos.dmg` and `.zip`, plus `goattyd-<arch>-macos` on their own (the release assets; signed like the app, unlike remote-goattyd-macos's). With the [signing secrets](#macos-signing) it signs with the Developer ID and notarizes; without them it signs ad hoc and warns.
   **test-macos** copies the app out of the `.dmg` and the `.zip` on an Apple silicon and an Intel runner, checks the signature (and Gatekeeper's verdict when notarized), runs both programs and checks that the GUI draws its first window.
7. **publish** creates the tag on the merge commit and the GitHub release. The release notes start with the [changelog](#changelog) (stable releases), then the install commands and the pull requests merged since the previous release. The assets are the Linux, Windows and macOS packages, the goattyds for remote hosts and `SHA256SUMS`.
8. **aur** updates [goatty-bin](https://aur.archlinux.org/packages/goatty-bin) on the AUR for stable releases, and [goatty-prerelease-bin](https://aur.archlinux.org/packages/goatty-prerelease-bin) for every release, pre-releases included. It needs the `AUR_SSH_PRIVATE_KEY` secret; without it, the job only prints a warning.
   **homebrew** does the same for the Homebrew cask in [goatty-dev/homebrew-tap](https://github.com/goatty-dev/homebrew-tap) (`brew install --cask goatty-dev/tap/goatty`). It needs the `HOMEBREW_TAP_TOKEN` secret.

9. **mobile-android** and **mobile-ios** build the mobile apps with the checksums of this release's goattyds (**mobile-pins**), which is what the apps install on hosts, and **mobile-publish** adds them to the release afterwards. Neither holds the release up. If an app is missing (macOS runners are often short), re-run the failed jobs. The apps have goatty's version. The Android app is only published with the [signing key](#android-signing); the iOS app is unsigned, for sideloading.

10. **website** deploys [the website](#website) from the released commit. Stable releases only.

The checksums in the repository (`crates/goatty-mobile-core/src/install.rs`) are for apps built from a checkout. `mobile/scripts/pin-goattyd.py` updates them to the last release. An app built without the checksums of its own version offers no installation.

Pushing a `v*` tag by hand also publishes, but only if the tag matches the version in `Cargo.toml`. Tags created by the workflow's token don't start other workflows, so the merge never triggers a second run.

### GUI smoke test

`goatty --version` and the CLI subcommands return before the GUI starts, so a release could pass every other check with an app that panics at startup (v0.4.2 did, on a key binding gpui rejected). Every test job therefore starts the packaged GUI with the hidden `goatty --smoke-test` (`crates/goatty-app/src/smoke.rs`). It takes the normal startup path (settings, key bindings, a goattyd, the first window with the welcome screen) and exits 0 once that window has drawn and presented a frame. It exits non-zero when anything panics on the way, when the app ends without a frame (no window, no GPU adapter), or after 90 seconds without one. On Linux it refuses to run without `DISPLAY` or `WAYLAND_DISPLAY`, since gpui would quietly go headless.

`scripts/gui-smoke.sh [GOATTY]` (Linux, macOS) and `scripts/gui-smoke.ps1 -Goatty PATH` (Windows) run it with their own `HOME`, XDG dirs (on Windows `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`) and `GOATTY_SOCKET`, so they never touch a running goattyd, and stop the goattyd it started. On Linux without a display the shell script starts Xvfb, which needs `Xvfb` and a Vulkan driver (lavapipe from `mesa-vulkan-drivers`, or `vulkan-swrast` on Arch). GitHub's Windows runners and its macOS runners (Apple silicon and Intel, with Metal) draw the window without further setup. It only runs here, not in the everyday CI. To try a local build: `cargo build -p goatty-app -p goatty-daemon && scripts/gui-smoke.sh target/debug/goatty`.

**Dry run:** go to Actions → Release → Run workflow and pick any branch. It builds and tests every package and uploads them as workflow artifacts, but publishes nothing. Do one after changing packaging, dependencies or the workflow itself.

## What gets installed

| | Packages (`/usr`) | Archive `install.sh` (`~/.local`) |
|---|---|---|
| `goatty`, `goattyd` | `/usr/bin` | `~/.local/bin` |
| remote goattyds (Linux, macOS) | `/usr/lib/goatty/remote` | `~/.local/lib/goatty/remote` |
| launcher, icon | `/usr/share/applications`, `/usr/share/icons/hicolor` | `$XDG_DATA_HOME` |
| bash/zsh/fish completions | yes | no (the managed zsh has them) |

On macOS, `goatty.app` goes into `/Applications` (drag it from the `.dmg`; `get-goatty.sh` falls back to `~/Applications` when `/Applications` isn't writable). Its `Contents/MacOS` holds `goatty` and `goattyd`, and `Contents/Resources/remote` the static Linux goattyds and one goattyd per Mac CPU. `get-goatty.sh` and the Homebrew cask also link `goatty` and `goattyd` onto `PATH` (`~/.local/bin`, Homebrew's `bin`); goatty canonicalizes its own path, so either link finds the bundle.

On Windows, the MSI installs into `%LOCALAPPDATA%\Programs\goatty` without an Administrator prompt: `goatty.exe`, `goattyd.exe`, the Linux and macOS goattyds in `remote\`, the licenses and the README. It adds that folder to the user's `PATH`, a Start Menu shortcut and a desktop shortcut (`msiexec /i goatty.msi DESKTOPSHORTCUT=0` leaves the desktop one out; upgrades, the in-app updater's too, keep the first install's choice, saved under `HKCU\Software\goatty`). Its last page has a checked "Start goatty" box, which starts goatty through `explorer.exe` so goatty and the goattyd it starts get the new `PATH` (msiexec's environment predates the install); `/passive` and `/qn` installs, the updater's included, never show that page. At the end of the install it runs `goatty shortcut-id`, which gives the shortcuts goatty's App User Model ID (`dev.goatty.goatty`, `crates/goatty-app/src/start_menu.rs`) so a pinned goatty and its windows share a taskbar button. The MSI doesn't set the ID with a `ShortcutProperty`: the Start menu often still has the new shortcut open, Windows Installer's write fails with a sharing violation, and the install stops on "Warning 1946". Toast notifications don't need the shortcut: gpui registers the ID under `HKCU\Software\Classes\AppUserModelId`. The `.zip` has the same files.

## Changelog

Every stable release has `website/src/content/changelog/<version>.md`: what changed for users, in their words. The website shows it at `/changelog`, and **publish** puts the same text at the top of the GitHub release. Pre-releases have none.

`just bump` starts the file with the pull requests merged since the last stable release in a comment (`scripts/changelog.sh draft`). Write the entry on the release branch and delete the comment; the `website` check in CI fails until then. If you merge without it, the release still goes out, only with a warning and without the summary, and the website leaves the draft out.

Pull request titles are only a start: a later one may have undone an earlier one, and a fix for something that was never in a stable release doesn't belong here. Sections are `### New`, `### Better` and `### Fixed`. Links to the website's own pages start with `/`.

To correct an entry later, edit the file, which goes live with the next deploy, and the GitHub release by hand.

## Website

`website/` is the site with the user guides and the plugin gallery, served by the Cloudflare Worker `goatty`. `.github/workflows/website.yml` deploys it:

- **A stable release** deploys the released commit, so the guides describe what people can install. Merging to `main` or a pre-release deploys nothing.
- **A new plugin registry** (checked once a day) rebuilds the gallery. It rebuilds the commit that is live, which the site names in `/plugins.json`, so no unreleased guides get out with it.
- **By hand**, for a fix that can't wait: Actions → Website → Run workflow deploys the branch you pick. `main` may already describe unreleased features; if it does, branch off the last stable tag, cherry-pick the fix and deploy that branch.

It needs the secrets `CLOUDFLARE_API_TOKEN` (a token that may edit Workers) and `CLOUDFLARE_ACCOUNT_ID`. If a deploy fails, the release stays as it is: fix the cause and re-run the failed jobs.

## One-line installers

`scripts/get-goatty.sh` (Linux and macOS) and `scripts/get-goatty.ps1` (Windows) install a published release for the current user: they read the release's `SHA256SUMS`, download the archive (`goatty-<version>-<arch>-<os>.tar.gz`) or the MSI it lists for this platform, check its checksum and run the archive's `install.sh` or the MSI. On a Mac, the shell script installs `goatty.app` from `goatty-<version>-<universal|arch>-macos.zip` instead (see above). They take the release from `releases/latest/download/`, so they need no GitHub API. The website's `/install.sh` and `/install.ps1` redirect to these files on `main` (`website/public/_redirects`), so a change to them is live once merged and must keep working with every published release. CI (`installer-linux`, `installer-macos`, `installer-windows`) runs both against the published releases. A new platform needs no change to the shell script as long as its archive follows that name and contains an `install.sh`.

goatty finds the remote goattyds in `remote/`, `../lib/goatty/remote/` or (in `goatty.app`) `../Resources/remote/` next to its binary (`goatty_client::remote::find_bundled`).

The `dist` profile is the release profile without debug info. The binary keeps its symbol names, so backtraces still name functions. On 2026-11-15 it shrank `goatty` from 327 MB to 66 MB (x86_64).

Package dependencies are listed by hand in `packaging/nfpm.yaml`. `ldd target/dist/goatty` shows the libraries the binary links directly. GPUI also loads libwayland-client, libwayland-egl and libvulkan at runtime. If one of these changes, update all three package formats and do a dry run.

## Updates

goatty updates itself (#438, `crates/goatty-app/src/update/`). A few minutes after it starts and then twice a day, the app reads `releases/latest/download/SHA256SUMS` like the one-line installers do (no GitHub API, so no rate limit, and "latest" is never a pre-release) and takes the version from the asset names. What it does with a newer release depends on how this goatty was installed:

| Installed by | Detected by | What goatty does |
|---|---|---|
| the archive's `install.sh` (Linux) | the binary is `~/.local/bin/goatty` | downloads `goatty-<version>-<arch>-linux.tar.gz`, checks it and runs its `install.sh` |
| `goatty.app` from the `.dmg`/`.zip` or `get-goatty.sh` | the binary is in `*.app/Contents/MacOS` and there's no Homebrew Caskroom entry | downloads the macOS `.zip`, unpacks it next to the bundle with `ditto` and swaps the bundle (the old one comes back if that fails) |
| the MSI (Windows) | `goatty.exe` is in `%LOCALAPPDATA%\Programs\goatty` | asks first, then downloads the MSI and starts a hidden PowerShell helper that waits for goatty to quit, runs `msiexec /i … /passive /norestart`, writes the exit code for the next goatty to report and starts goatty again |
| the AUR, the Arch/deb/rpm packages, the Homebrew cask | pacman's, dpkg's or rpm's database; the Caskroom | tells about the release and how to update with that package manager, in a notification that stays until dismissed, with **Copy command** when the command runs as it is (not for a downloaded file). The AUR has a package per channel, so on the pre-release channel goatty-bin is told to switch to goatty-prerelease-bin, and on the stable channel the other way round |
| anything else (the portable `.zip`, a copied binary) | | tells about the release and links its page |
| `cargo build` | a debug build, or `target/` next to a `Cargo.toml` | never looks |

Every download is checked against `SHA256SUMS`. On Linux and macOS the running goatty and goattyd keep working while their files change. `updates.mode` (client setting, **New releases** on the About page) is `install` (the default: install in the background, then offer **Restart**), `notify` (only tell, with **Install**) or `off`. `updates.channel` (**Release channel**, #489) is `stable` (the default: full releases only; a goatty on a pre-release moves to the next full release once it's out) or `pre_release`: goatty then also reads the repository's `releases.atom` feed (no rate limit either) and takes the newest pre-release that is newer than the latest release and already has its `SHA256SUMS` (`releases/download/v<version>/SHA256SUMS`). Switching back to `stable` on a pre-release asks whether to go back to the latest release now or keep this version until the next release; the MSI can't install an older version over a newer one, so on Windows going back means uninstalling first. `goatty update` uses the channel from `settings.json`. Each release is told once per run of the app. When something else replaced goatty while it runs (the package manager, `goatty update`), goatty notices the changed program file and offers **Restart** instead of telling about the release; after telling about one it looks every 10 seconds, so that notification changes by itself. "goatty: Check for updates" in the palette, **Check for updates** on the About page and `goatty update [--check] [--yes]` look right away, whatever the mode. "goatty: Restart" quits and starts goatty again; the windows come back through `workspace.on_launch`, and the new goatty restarts an outdated local goattyd, keeping the sessions on Unix (`goatty_client::local::outdated`). Remote goattyds are updated when goatty connects to them, as before.

On Windows the MSI stops goattyd, so installing ends the sessions, and it can't replace a running `goatty.exe`: the app installs only after asking, and `goatty update` refuses while a goatty window runs.

The update depends on the asset names (`goatty-<version>-<target>.<ext>`) and on `SHA256SUMS` listing them, like the installers. Keep both when changing `release.yml`: a published goatty must be able to read every later release.

## AUR: goatty-bin and goatty-prerelease-bin

Both packages install the release archive into `/usr`: goatty-bin follows stable releases, goatty-prerelease-bin every release, pre-releases included (for `updates.channel = pre_release`). Both provide and conflict with `goatty`, so installing one replaces the other. Their source of truth is `packaging/aur/PKGBUILD`. The aur job fills in `pkgname`, `pkgver` and `sha256sums` (`scripts/aur-pkgbuild.sh`, with `--prerelease` for goatty-prerelease-bin), writes `.SRCINFO`, and pushes both to `ssh://aur@aur.archlinux.org/<pkgname>.git`; the first push of a package creates it on the AUR. pacman doesn't allow `-` in `pkgver` and must sort a release candidate before its release, so `0.4.4-rc.1` becomes `0.4.4rc.1` (`vercmp 0.4.4rc.1 0.4.4` is -1; `0.4.4_rc.1` would sort after `0.4.4`). Don't edit the AUR copies by hand: the next release overwrites them. To change dependencies or the install layout, change the file here and do a dry run, since test-aur builds it.

One-time setup, done by whoever maintains the package:

1. Create an account at https://aur.archlinux.org/register.
2. Make an SSH key just for publishing: `ssh-keygen -t ed25519 -N '' -C goatty-aur -f ~/.ssh/aur_goatty`.
3. Paste `~/.ssh/aur_goatty.pub` into *My Account → SSH Public Key* on the AUR.
4. Store the private key as a repository secret: `gh secret set AUR_SSH_PRIVATE_KEY -R goatty-dev/goatty < ~/.ssh/aur_goatty`.

The next release then creates goatty-prerelease-bin, and the next stable release goatty-bin, owned by that account. If a release has already happened without the secret, re-run its failed or skipped **aur** job from the Actions tab, or push the package by hand:

```sh
scripts/aur-pkgbuild.sh /tmp/goatty-bin goatty-<version>-x86_64-linux.tar.gz   # the release's archive
cd /tmp/goatty-bin && makepkg --printsrcinfo > .SRCINFO
git clone ssh://aur@aur.archlinux.org/goatty-bin.git aur && cp PKGBUILD .SRCINFO aur/   # goatty-prerelease-bin: --prerelease above
cd aur && git add PKGBUILD .SRCINFO && git commit -m "Update to <version>" && git push origin HEAD:master
```

## macOS signing

Without signing, Gatekeeper refuses a downloaded `goatty.app` ("can't be opened") until the user removes the quarantine flag. A release needs a Developer ID certificate (Apple Developer Program, paid) and an App Store Connect API key for notarization. Keep both out of the repository; they live only in repository secrets.

One-time setup, done by the account holder:

1. In the [Apple Developer portal](https://developer.apple.com/account/resources/certificates), create a **Developer ID Application** certificate. Import it into Keychain Access on any Mac, then export it with its private key as a `.p12` with a password.
2. Store it: `base64 -i goatty.p12 | gh secret set MACOS_CERTIFICATE -R goatty-dev/goatty` and `gh secret set MACOS_CERTIFICATE_PASSWORD -R goatty-dev/goatty`.
3. In [App Store Connect → Users and Access → Integrations](https://appstoreconnect.apple.com/access/integrations/api), create a Team API key with the Developer role. Download the `.p8` (only possible once) and note its key ID and the issuer ID.
4. Store them: `gh secret set MACOS_NOTARY_KEY -R goatty-dev/goatty < AuthKey_XXXX.p8` (the file's text, not base64), `gh secret set MACOS_NOTARY_KEY_ID` and `gh secret set MACOS_NOTARY_ISSUER`.
5. Do a dry run: the macos job then logs `Signing as Developer ID Application: …`, notarizes, and test-macos checks Gatekeeper's verdict (`spctl`).

The macos job imports the certificate into a temporary keychain that it deletes at the end. With the certificate but no API key it signs without notarizing; a rejected notarization fails the release (`notarytool log` is printed).

The app is signed with the hardened runtime and `packaging/macos/goatty.entitlements`, and `packaging/macos/Info.plist` carries the usage descriptions macOS shows when a program in goatty asks for the camera, the microphone, contacts or other protected data: programs started in a terminal ask for access in the terminal app's name. Add an entitlement and a description together when a new kind of access is needed.

For the Homebrew cask, create the repository `goatty-dev/homebrew-tap` (Homebrew finds it as `goatty-dev/tap`) and a fine-grained token with *Contents: read and write* on it, then `gh secret set HOMEBREW_TAP_TOKEN -R goatty-dev/goatty`. The homebrew job writes `Casks/goatty.rb` from `packaging/homebrew/goatty.rb` (`scripts/homebrew-cask.sh`); change the template here, not in the tap.

The icon, `packaging/macos/goatty.icns`, is made from `packaging/macos/icon.svg` with `just icns` (`scripts/make-icns.py`, needs `rsvg-convert`). Building the app locally is in [macos.md](macos.md).

## Android signing

Android updates an app only with one signed by the same key, so all releases need the same one, for good. **If it's lost, nobody can update: they have to uninstall the app, and lose the hosts and keys in it.** Until the secrets are set, the release workflow builds the app as a test and publishes none.

One-time setup, done by the account holder:

1. Make the key. It asks for a password; the name doesn't matter.
   ```sh
   keytool -genkeypair -keystore goatty-release.jks -alias goatty -keyalg RSA -keysize 4096 -validity 20000
   ```
2. Keep `goatty-release.jks` and its password somewhere safe and backed up, such as a password manager. Never in a repository.
3. Store both: `base64 -w0 goatty-release.jks | gh secret set ANDROID_KEYSTORE -R goatty-dev/goatty` and `gh secret set ANDROID_KEYSTORE_PASSWORD -R goatty-dev/goatty`.

For a signed build of your own, set `ANDROID_KEYSTORE` to the file's path and `ANDROID_KEYSTORE_PASSWORD`, then `./gradlew :app:assembleRelease` in `mobile/android`.

## Windows installer

`packaging/windows/goatty.wxs` is a per-user MSI. Its `UpgradeCode` must never change: it is what makes a new MSI replace the installed version instead of installing a second copy. MSI versions are numeric, so a pre-release installs as its release's version (`0.3.0-rc.1` as `0.3.0`), and the same version may upgrade itself.

Windows can't replace a running `goattyd.exe`, and ConPTY sessions can't outlive their daemon. Before an upgrade or uninstall touches the files, the MSI runs the installed `goattyd.exe stop --force`, which ends its sessions. Uninstalling also runs `goattyd.exe service uninstall` to remove the Scheduled Task. goatty's settings and logs stay.

The .zip and the MSI ship Microsoft's ConPTY (the MIT-licensed `Microsoft.Windows.Console.ConPTY` NuGet package from microsoft/terminal) beside `goatty.exe` and `goattyd.exe`: `conpty.dll`, `x64\OpenConsole.exe`, `arm64\OpenConsole.exe` and `LICENSE-ConPTY.txt` (#356). The ConPTY built into Windows 10/11 strips image protocols, breaks TUI screen restore and repaints over goatty's reflow on resize. `scripts/fetch-conpty.ps1` downloads the pinned version, checks its SHA-256 and Microsoft's Authenticode signatures, and stages the files; never re-sign them. To update it, change the version and hash at the top of that script (1.25.260930003 or later). goatty-term loads `conpty.dll` only from the executable's own folder and falls back to the in-box ConPTY without it (`crates/goatty-term/src/pty/conpty.rs`), so the standalone `goattyd-x86_64-windows.exe` that goatty installs on remote Windows hosts uses the in-box one unless the files are put beside it. For a dev build with the bundled ConPTY, run `pwsh scripts/fetch-conpty.ps1 -OutDir target\debug`.

The icon, `packaging/windows/goatty.ico`, is made from `crates/goatty-app/assets/brand/goatty.svg` (16 to 48 px as bitmaps, 64 and 256 px as PNG). The `build.rs` of goatty-app and goatty-daemon embed it with the version info (`winresource`). GPUI uses that icon (resource ID 1) for the window. The installer's dialog art (`dialog.bmp`, `banner.bmp`, used by `goatty.wxs` instead of WiX's default) is made from the `.ico` with `python scripts/make-installer-art.py` (needs Pillow). Regenerate the `.ico` and the art when the logo changes.

The Windows builds aren't code-signed yet, so SmartScreen warns about them, and they aren't in winget or Scoop yet.

To build the installer on a Windows machine: install the .NET SDK, then WiX and its extensions at the version `release.yml` uses (`dotnet tool install --global wix --version 5.0.2`, `wix extension add --global WixToolset.Util.wixext/5.0.2` and `WixToolset.UI.wixext/5.0.2`), put the Linux and macOS goattyds from a release (`goattyd-<arch>-linux`, `goattyd-<arch>-macos`) into `remote\`, then:

```powershell
cargo build --profile dist --locked -p goatty-app -p goatty-daemon
pwsh scripts/fetch-conpty.ps1 -OutDir target\dist
pwsh scripts/package-windows.ps1
```

Don't run `scripts/test-windows-install.ps1` on your own computer: it installs, upgrades and uninstalls goatty for your user.

