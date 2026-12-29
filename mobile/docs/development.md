# Development

Commands run in `mobile/` unless they say otherwise.

```
../crates/  Rust, shared by both apps: goatty-mobile-core, goatty-mobile-ffi,
            goatty-ssh, goatty-plain, and gm-cli and uniffi-bindgen for development
android/    :core (bindings and the Rust library), :terminal (the view), :app
ios/        App (SwiftUI), Terminal (the view), Tests, project.yml
testhost/   A container with sshd and goattyd, to test against
scripts/    Checks and generators
docs/       The plan, the features, this file
```

## What you need

- Rust (stable), with `rustup target add aarch64-linux-android`
- For an emulator also `rustup target add x86_64-linux-android`
- `cargo install cargo-ndk`
- JDK 21, and the Android SDK with `platforms;android-37.2`, `build-tools;36.0.0` and `ndk;28.2.13676358`
- Docker for the test host

Set `JAVA_HOME`, `ANDROID_HOME` and `ANDROID_NDK_HOME` (`$ANDROID_HOME/ndk/28.2.13676358`).

## Core

```sh
cargo test -p goatty-ssh -p goatty-plain -p goatty-mobile-core -p gm-cli
cargo clippy -p goatty-mobile-ffi -p gm-cli --all-targets
```

The apps are built with the `goatty-*` crates of the same checkout, so a change to the protocol or a setting and its mobile side go into one pull request. `goatty-mobile-ffi` is what the apps load. A release builds it with the `mobile` profile of the root `Cargo.toml`, a debug build with `phone`.

The app installs the released goattyd of its own version, whose checksums are in `crates/goatty-mobile-core/src/install.rs`. The release workflow puts in those of the release it makes. For an app you build yourself, `scripts/pin-goattyd.py` does; without them, it offers no installation.

## The test host

```sh
testhost/run.sh up
cargo build -p goatty-daemon
testhost/run.sh goattyd ../target/debug/goattyd

cargo test -p goatty-ssh -p goatty-plain -p gm-cli -- --ignored --test-threads=1
```

`run.sh up` makes a new container, so install goattyd again after it.

The container has Debian 13's glibc (2.41). If yours is newer, goattyd built like that doesn't start there: use a static one (`cargo zigbuild -p goatty-daemon --target x86_64-unknown-linux-musl`), or the released one with `scripts/fetch-goattyd.sh /tmp/goattyd`.

- `gm-cli/tests/testhost.rs`: connecting, terminals, bad networks, sizes.
- `gm-cli/tests/workspaces.rs`: several clients that edit one workspace at the same time, workspaces over two hosts (users `dev` and `second`), resting in the background, agents.
- `gm-cli/tests/ways.rs`: Tailscale, hosts without goattyd, several addresses, imports. The tests over Tailscale need `TESTHOST_TAILNET` (see `run.sh`) and pass without a word otherwise. Those in the same network and with codes are skipped with a goattyd that is too old for them.
- `gm-cli/tests/computers.rs`: one computer with several connections: the next one takes over when one fails or is lost.
- `gm-cli/tests/demo.rs`: the demo host. Needs no container.

These tests log in, lose the network for 30 seconds, change host keys, install goattyd and more. They only use the container, never a goattyd of yours. `testhost/run.sh` without arguments lists what it can do, a slow cellular link for example.

`gm-cli` is the core without a phone:

```sh
cargo run -p gm-cli -- dev@127.0.0.1:2200 ls   # also: new, attach ID, install
```

## Android

```sh
cd android
./gradlew :app:installDebug                    # arm64 phones
./gradlew :app:installDebug -Pabis=x86_64      # an emulator
./gradlew :terminal:testDebugUnitTest :app:testDebugUnitTest
./gradlew --no-parallel --max-workers=1 …      # with 8 GB of memory, and never lint and a build in one go
```

Gradle builds the Rust library and the bindings itself.

- `ScreensTest` draws every screen with the real core on the desktop. With `-Proborazzi.test.record=true` the pictures land in `android/app/build/screens`.
- `DemoTest` runs the whole app with the demo host at five window sizes. Its pictures land in `android/app/build/screens/size`.
- `SetupTest` walks through the settings of a host, the plugins and the snippets, also with the demo host. Its pictures land in `android/app/build/screens/setup`.
- `-PtestForks=2 --max-workers=2` runs the tests in two processes (3.3 GB). After a change in Rust only, add `--rerun`: Gradle doesn't see that the library is new and would skip them.
- `ShellTest` draws a real shell from the test host with the real view: `GOATTY_TESTHOST=1 ./gradlew :app:testDebugUnitTest -Proborazzi.test.record=true`.
- To connect a phone on USB to the test host: `adb reverse tcp:2200 tcp:2200`, then add `dev@127.0.0.1:2200` with the password `goatty-test`.
- **Settings, Troubleshooting, Show drawing times** puts frame times and typing latency over the terminal.

Only debug builds have the demo host: **Look around first** on the start screen. It needs no computer, so it's the quickest way to try the terminal.

The debug app has its own id (`dev.goatty.mobile.debug`), so it can be installed next to a release. If one from another machine is on the phone already, `-Pbeside=.check` gives yours a further id instead of replacing it.

The emulator reports a hardware keyboard, which hides the key bar: **Settings, Key bar, Hide the key bar** brings it back.

## iOS

Needs a Mac with Xcode 26 and `brew install xcodegen`.

```sh
scripts/ios-setup.sh                           # the core, the pictures, ios/Goatty.xcodeproj
xcodebuild build-for-testing -project ios/Goatty.xcodeproj -scheme Goatty \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath ios/build/derived CODE_SIGN_IDENTITY=-
scripts/ios-shots.sh "iPhone 17" shots/phone   # all tests, and a picture of every screen
scripts/ios-ipa.sh                             # an app without a signature
```

- The project isn't in git. Change `ios/project.yml` and run `xcodegen --spec ios/project.yml`.
- **Without a Mac**, the workflow `macos.yml` is the Mac: every night, for pull requests that change `ios/`, and with `gh workflow run macos.yml --ref BRANCH`, it builds the app, runs the tests in simulators of an iPhone and an iPad, and keeps the pictures (`ios-screens`) and an app for real phones (`goatty-ios`). [Swift for Linux](https://www.swift.org/install/linux/) at least finds mistakes in the syntax: `swiftc -frontend -parse FILE`.
- `DemoTests` walks through the whole app with the demo host.
- Icons, colours and fonts come from the Android app's files, see `scripts/ios-assets.py`. There's one source for both.
- On someone's iPhone or iPad: [ios-testing.md](ios-testing.md).

## Checks

| Command | What it does |
|---|---|
| `scripts/licenses.py` | Writes the licences of all Rust libraries for the About screen. Refuses GPL and AGPL. `--check` in CI. |
| `scripts/features.py` | Every action, setting and protocol message of goatty must be in `features.md`. In CI. |
| `scripts/ui-text.py` | Refuses dashes, arrows, dots and other signs used as decoration in the app's texts. In CI. |
| `scripts/icons.py ../crates/goatty-app/assets/icons` | Converts goatty's icons for Android. |
| `scripts/agent-icons.sh ../crates/goatty-app/assets/agents` | Turns goatty's logos of coding agents into pictures for Android. |
| `scripts/ios-framework.sh` | Builds `GoattyCore.xcframework`. Needs a Mac. |

## Rules

- No code from GPL or AGPL projects. Their ideas are fine.
- The display list (`render.rs`) is read by hand in Kotlin. Raise `LAYOUT_VERSION` with every change, and `Native.LAYOUT` with it.
- Screens are made of the parts in `ui/Parts.kt` and follow "How the app looks and speaks" in `architecture.md`, section 14. A new setting is one entry in `SettingsModel.kt`.
- Never take the width of text from `Paint.measureText`: it rounds up. `FontSet.widthOf` is exact.
- Tick a box in `features.md` only when it works on a phone.
