# goatty mobile: architecture and plan

Status: **architecture settled and approved, M0 to M3 built and tried on a phone. M6 is built and was tried on a phone; what is open stands at the milestones in section 17** (2026-12-23). Uses goatty `016c7fb` (main after 0.4.6-rc.2, with pull requests 673 and 674, protocol v20).

This file holds the architecture, the reasons for it, and the implementation plan. [`features.md`](features.md) tracks every goatty feature and setting and what happens to it on a phone.

How to use the checkboxes: tick a box when the item is done **and** its check passes. Until the iOS app starts, a tick covers the shared core and Android. Items are numbered (`U3`, `M2.4`) so commits and issues can name them.

## Contents

1. [The decision in short](#1-the-decision-in-short)
2. [Goals and limits](#2-goals-and-limits)
3. [What exists, and what we take from it](#3-what-exists-and-what-we-take-from-it)
4. [Three architectures](#4-three-architectures)
5. [Decision](#5-decision)
6. [System design](#6-system-design)
7. [The terminal view](#7-the-terminal-view)
8. [Touch, keyboard and key bar](#8-touch-keyboard-and-key-bar)
9. [Opening the app, workspaces, tabs, panes](#9-opening-the-app-workspaces-tabs-panes)
10. [Connections](#10-connections)
11. [Keys, passwords and app security](#11-keys-passwords-and-app-security)
12. [Cellular, background and battery](#12-cellular-background-and-battery)
13. [Notifications and push](#13-notifications-and-push)
14. [Settings and sync](#14-settings-and-sync)
15. [Changes needed in goatty](#15-changes-needed-in-goatty)
16. [Quality: budgets, tests, CI, release](#16-quality-budgets-tests-ci-release)
17. [Implementation plan](#17-implementation-plan)
18. [Risks](#18-risks)
19. [Decisions that are yours](#19-decisions-that-are-yours)
20. [What was checked, and what wasn't](#20-what-was-checked-and-what-wasnt)

---

## 1. The decision in short

**The shared core is goatty's own Rust code. The UI is written twice, natively: Kotlin with Jetpack Compose on Android, Swift with SwiftUI on iOS.**

```
 Android app (Kotlin, Compose)          iOS app (Swift, SwiftUI)
   terminal view: Canvas, row cache       terminal view: Metal
   Keystore, service, IME                 Keychain, Secure Enclave, IME
                    \                    /
              UniFFI (calls and state) + a flat frame buffer (cells)
                                |
                      goatty-mobile-core (Rust, new)
      start screen, tabs and panes, key bar, hosts, lifecycle, SSH (russh)
                                |
   goatty-client   goatty-term   goatty-proto   goatty-config   goatty-net
                (Rust, unchanged crates from the goatty repo)
```

You asked for the core logic to be written once in Kotlin. This plan keeps the "once" and the native UIs, but the "once" is Rust, because **that core already exists**. goatty's client, terminal, prediction, workspace merge, pairing and settings are Rust libraries, and most of them already compile for phones without changes (section 20). A Kotlin core would have to be written from nothing and then follow a protocol that went through 20 versions in 38 days (2026-11-07 to 2026-12-15).

You would still write a lot of Kotlin: the whole Android app is Kotlin.

## 2. Goals and limits

### Goals

- [ ] **G1** Connect to goattyd directly, as a full client like the Windows, macOS and Linux apps: same sessions, same workspaces, live on both sides.
- [ ] **G2** Plain SSH for hosts without goattyd.
- [ ] **G3** Fast: typing and scrolling feel like a native app at the display's full refresh rate.
- [ ] **G4** The best touch handling of any terminal on Android: selection, scrolling, arrows, special keys and IME all work without fighting the user.
- [ ] **G5** Nerd Font glyphs, box drawing, emoji, CJK, ligatures and images render correctly out of the box.
- [ ] **G6** Survives cellular: network changes, dead zones, a locked phone, data limits.
- [ ] **G7** SSH keys are easy to set up, and passwords are stored safely.
- [ ] **G8** Familiar to goatty users: same names, themes, icons, settings and actions.
- [ ] **G9** Opens where you left off. With no recent session, it asks where you want to jump in.

### Not goals

- No local shell on the phone. Termux does that.
- No VNC, RDP, SMB, or general file manager. Haven shows how a broad scope costs polish.
- No shell plugins on the phone. They run on hosts, and the app manages them there.
- No third connection mode. goatty's rule D8 stays: a host is goattyd or plain SSH.

### Rules inherited from goatty

- Reads of the clipboard by programs (OSC 52) are denied.
- `goatty://` links only navigate. They never run, connect or change anything.
- goattyd is installed only after consent, and nothing ends a session without telling the user.
- goattyd opens no network socket.
- Keys typed while disconnected are dropped, never replayed into a shell later.

## 3. What exists, and what we take from it

21 projects were cloned and read, not run. Stars are from 2026-12-21.

| Project | Licence | What it is | Take | Avoid |
|---|---|---|---|---|
| [retty-mobile](https://github.com/qiudaomao/retty-mobile) ★9 | README says Apache-2.0, **no licence file** | Closest match: shared Rust core, SwiftUI and Compose, for a similar daemon | Two-layer bridge (UniFFI for state, flat buffers for cells), one-pane pager with layout wireframes, takeover on focus | Copying code while the licence is unclear |
| [Termix Mobile](https://github.com/Termix-SSH/Mobile) ★346 | Apache-2.0 | React Native shell with native terminal and a Rust SSH core (`russh` + UniFFI) | Key bar model (rows, groups, long-press variants, layouts per host), IME edit diffing (`ImeShadow`), dirty-row drawing, layout editor | A third UI layer between the platform and the terminal |
| [Haven](https://github.com/GlassHaven/Haven) ★1610 | **AGPL-3.0: ideas only** | Kotlin, very wide scope | Session restore, compose/raw keyboard modes, guided key rotation, app lock | Its code, and its scope |
| [ConnectBot](https://github.com/connectbot/connectbot) ★3691, [termlib](https://github.com/connectbot/termlib) ★30 | Apache-2.0 | The long-standing Android SSH client | Hardware-backed keys with a StrongBox-to-TEE fallback, one queue for keys, IME and paste, no locks while drawing, selection magnifier | |
| [chuchu](https://github.com/jossephus/chuchu) ★319 | MIT | Compose + libghostty-vt | Theme picker size and speed | |
| [bellterm](https://github.com/EmmetZ/bellterm) | Apache-2.0 | Android client for the Herdr daemon | Status dots on tabs, drawer of workspaces and agents, trust per jump host, pausing hidden panes | |
| [remux](https://github.com/h3nock/remux) ★562 | MIT | iOS tmux client | Pane map, one pane at a time, arrow joystick (drag further, repeat faster), composer with dictation, attachments | |
| [Heeler](https://github.com/ZingerLittleBee/Heeler) ★1042 | Apache-2.0 | iOS client for agents | QR pairing, several routes per host, end-to-end encrypted push, Live Activities, demo mode | A private key inside a QR code |
| [Spectty](https://github.com/ocnc/spectty) ★44 | MIT | iOS, Metal | CoreText glyph atlas, drawing only on demand | |
| [Blink](https://github.com/blinksh/blink) ★7042, [VVTerm](https://github.com/vivy-company/vvterm) ★402 | **GPL-3.0: ideas only** | iOS | Hardware keyboard depth (Blink) | Their code |
| [Conduit](https://github.com/gwitko/Conduit) ★462 | Apache-2.0 | Flutter | FIDO keys, one-tap public key upload | `dataSync` service type (Android limits it to 6 hours a day) |
| [Termux](https://github.com/termux/termux-app) ★67600 | App GPLv3, terminal libraries Apache-2.0 | Local terminal | Extra-keys behaviour people already know, battle-tested IME workarounds | GPL parts |
| [SwiftTerm](https://github.com/migueldeicaza/SwiftTerm) ★1802 | MIT | Swift terminal | Reference for `UITextInput` | |

**The gap we fill.** Retty and bellterm come closest on Android: both are clients for a session daemon. In what we read, neither edits a workspace live together with a desktop window. goatty already has that part, so our effort can go into touch, typing and rendering.

**Libraries**

| Need | Choice | Why |
|---|---|---|
| SSH | [russh](https://github.com/warp-tech/russh) 0.67, Apache-2.0 | Pure Rust, used by Termix and Retty on both platforms. Its `Signer` trait lets a key stay in Keystore or Secure Enclave, and `connect_stream` makes jump hosts simple |
| Bridge | [UniFFI](https://github.com/mozilla/uniffi-rs) 0.33, MPL-2.0 | Generates both Kotlin and Swift |
| Terminal | `goatty-term` (rio-vt) | Same engine as the desktop and the daemon |

## 4. Three architectures

All three have native UIs. They differ in where the shared logic lives.

### A. Kotlin Multiplatform core

Protocol, client, workspace merge, pairing and state in Kotlin `commonMain`. Compose on Android, SwiftUI on iOS using the Kotlin framework.

- **For:** one language for core and Android. Good tooling for shared view models. Matches the first idea.
- **Against:**
  - Rewrites what exists. goatty's `proto`, `client`, `term`, `config` and `net` crates are about 44,000 lines with tests.
  - The wire format is `postcard`, which has no official Kotlin version. Every enum order would be kept in step by hand.
  - No terminal engine for KMP covers iOS. [libghostty-cmp](https://github.com/xchacha20-poly1305/libghostty-cmp) has Android, JVM and web. We would bind a C or Rust engine anyway.
  - goatty's local echo prediction, history insertion, prompt marks and agent status live in `goatty-term`. They would be ported or lost.
  - SSH needs two implementations (sshj or JSch on Android, Citadel or libssh2 on iOS), or Rust again.

### B. goatty's Rust core, native UIs

The goatty crates plus one new crate for mobile logic. UniFFI exposes state and actions. Terminal cells cross in a flat buffer.

- **For:**
  - Same code as the desktop, so a protocol change is a dependency update, not a port.
  - Bug-for-bug the same terminal, prediction and workspace merge on phone and desktop.
  - One SSH stack and one security review for both platforms.
  - Termix already combines Rust, `russh` and UniFFI in a published app, and Retty follows the same shape.
- **Against:**
  - Kotlin developers meet Rust as soon as they change core logic.
  - Builds need the NDK and an iOS toolchain. Debugging crosses a language border.
  - goatty needs some changes first (section 15).

### C. Hybrid: Rust engine under a KMP presentation layer

Rust for protocol, terminal and SSH. Shared view models in Kotlin. Native views on top.

- **For:** keeps most of B's reuse, and shared UI state is in Kotlin.
- **Against:**
  - iOS calls Swift → Kotlin → Rust. That is two borders, two memory models and two sets of error types.
  - The bridge is the weak part. [Gobley](https://github.com/gobley/gobley) is the UniFFI route for KMP and is reported to trail UniFFI releases.
  - The layer it adds is thin: most state (tabs, layout, connection) already lives in Rust.

A single cross-platform UI (Flutter, React Native, Compose on iOS) was ruled out because you want native UIs.

### Comparison

5 is best. The scores are judgement, not measurement.

| Criterion | Weight | A: KMP | B: Rust core | C: Hybrid |
|---|---:|---:|---:|---:|
| Stays in step with goattyd | 5 | 1 | 5 | 5 |
| Feature parity with little extra work | 5 | 1 | 5 | 4 |
| Speed of terminal and input | 4 | 3 | 5 | 4 |
| Native feel | 4 | 5 | 5 | 5 |
| iOS at full quality | 4 | 2 | 5 | 3 |
| Ease for Kotlin developers | 3 | 5 | 3 | 3 |
| Build and debugging simplicity | 3 | 4 | 3 | 1 |
| Low risk from young dependencies | 3 | 3 | 4 | 2 |
| **Weighted total (max 155)** | | **86** | **140** | **111** |

## 5. Decision

- [x] **AD-1 Architecture B.** Only B gives phone and desktop the same behaviour without maintaining it twice.

What would change it:

- goatty freezes its protocol **and** publishes a spec with test vectors. Then A becomes reasonable, though still more work.
- The M0 gate fails: Rust to Kotlin to screen cannot meet the budgets in section 16.
- Shared UI state grows so large that writing it in Rust slows us down. Then C can be added **above** B without undoing anything.

Further decisions:

- [x] **AD-2** Android first. iOS compiles in CI from M1, and its UI starts once Android has proved the core (after M4).
- [x] **AD-3** The core pushes ready-to-draw state, and the UIs contain no goatty logic. If both apps need the same `if`, it belongs in Rust.
- [x] **AD-4** Native renderers per platform behind one frame format (section 7). No shared GPU renderer.
- [x] **AD-5** Android service type is `specialUse` (section 12).
- [x] **AD-6** Minimum versions: Android 10 (API 29) for `RenderNode` and custom font fallback chains, iOS 17 for Observation. The project builds for `arm64-v8a`, `x86_64` (emulator, Chromebook) and 16 KB pages.
- [x] **AD-7** The apps live in goatty's repository and Cargo workspace (since 2026-12-28; before, in goatty-mobile, which pinned a commit of goatty). A change to the protocol or a setting and its mobile side go into one pull request, and logic useful to both goes into a shared crate.
- [x] **AD-8** Licence: MIT OR Apache-2.0, like goatty. AGPL and GPL projects are read for ideas only.

## 6. System design

### Repository layout

```
crates/                     goatty's Rust workspace, with
  goatty-mobile-core/          hosts, connections, panes, key bar, settings, render lists
  goatty-ssh/                  russh: connect, auth, host keys, jump hosts, channels
  goatty-plain/                stands in for goattyd on hosts without it
  goatty-mobile-ffi/           UniFFI surface + JNI frame access (no logic)
  gm-cli/                      command line client on the core, for tests without a phone
  uniffi-bindgen/              writes the Kotlin and Swift bindings
mobile/
  android/
    core/                     the Rust library and its bindings
    app/                      Compose app, navigation, vault, screens
    terminal/                 terminal view, IME, gestures (no app knowledge)
  ios/
    App/                      SwiftUI app: core and vault, screens, background
    Terminal/                 Metal view, text input, gestures (no app knowledge)
    project.yml               what XcodeGen makes the Xcode project from
  testhost/                   container with sshd + goattyd, network shaping
  scripts/                    build and check scripts
  docs/
```

- goatty's own `[patch.crates-io]` entries only concern GPUI on Linux and Windows, so the core does not need them.
- `goatty-shell` and `goatty-daemon` are not linked into the app. Host work happens on hosts.

### Which part does what

| Concern | Owner |
|---|---|
| Wire protocol, flow control, reconnect, history | `goatty-client`, `goatty-proto` |
| Terminal state, marks, links, images, paste checks, prediction, key encoding | `goatty-term` |
| Client and host settings, themes, actions | `goatty-config` |
| Pairing and device identity | `goatty-net` |
| Workspace layout, merge, fuzzy search, agent status, box drawing | new GPUI-free crates taken out of `goatty-app` (U4) |
| SSH | `goatty-ssh` |
| Terminals of a host without goattyd | `goatty-plain` |
| Start screen, navigation state, key bar state, size policy, network policy | `goatty-mobile-core` |
| Drawing, gestures, IME, vault, biometrics, service, notifications, files | platform code |

### The bridge

**Layer 1, state and actions (UniFFI).** Low frequency: opening tabs, settings, prompts, connection state.

```rust
// Sketch, not final names.
#[uniffi::export(with_foreign)]
trait Platform: Send + Sync {
    fn state_changed(&self, part: StatePart);          // "pull again", no payload
    fn pane_dirty(&self, pane: PaneId);                // at most once until the next pull
    fn ask(&self, prompt: Prompt);                     // password, host key, confirmation
    fn vault_get(&self, id: SecretId, reason: String) -> Result<Vec<u8>, VaultError>;
    fn sign(&self, key: KeyId, data: Vec<u8>) -> Result<Vec<u8>, VaultError>;
    fn notify(&self, n: Notice);
}
```

The core publishes immutable snapshots with a version number (`StartScreen`, `WorkspaceView`, `ConnectionState`, `KeyBarState`). Kotlin wraps them in `StateFlow`, Swift in `@Observable`.

**Layer 2, rows (JNI and C).** Up to 120 times a second. The core turns the cells of `goatty_term::Frame` into a list that is ready to draw, so grouping, colors, reverse video and box drawing are decided once for both platforms. The platform passes a reusable buffer and gets back:

```
header       magic, version, seq, cols, rows, cursor, caret, mode, colors,
             display offset, history
row table    one entry per row, changed rows carry data, the rest say "same as before"
per row      background rects (first column, columns, color)
             text runs (first column, columns, color, style, UTF-16 text)
             shape cells (box drawing, blocks, Braille, Powerline)
             marks (links, search hits, selection handles)
images       id, placement, layer (pixels fetched once by id)
```

- ASCII text of one style forms a run. Every other character is its own run, placed at its cell, so a wide fallback glyph can't shift the rest of the line.
- The geometry of a shape character is fetched once per size and cached by the platform.
- Row hashes decide what changed. An idle terminal costs nothing.

- [x] Layout is versioned and checked at startup. A mismatch is a clear error, never a misread.
- [ ] Every entry point catches panics. A Rust panic becomes an error screen with "Copy details", not a process abort.

### Threads

```
socket/SSH ─► reader thread per connection ─► Terminal.feed ─► "dirty" flag
                                                                  │ (coalesced)
display refresh ─► pull frame (short lock, copy dirty rows) ─► draw (no lock)
keys, IME, paste, mouse ─► one ordered queue per pane ─► writer thread
```

- goatty's client uses blocking threads and stays that way. `russh` needs tokio, so `goatty-ssh` owns one small runtime and hands blocking reader and writer ends to `goatty-client`.
- The UI thread never waits for the network or for a lock held during parsing.
- One queue per pane for all input. ConnectBot documents that separate paths for keys and paste reorder text.

## 7. The terminal view

### Android

A custom `View` hosted in Compose. Compose itself is not in the drawing path.

- One `RenderNode` per terminal row. Only dirty rows are recorded again. Scrolling moves nodes.
- Text is drawn in runs with `Canvas.drawTextRun`. Android's text stack supplies shaping, hinting, emoji and its own GPU glyph cache.
- Runs come split from the core (section 6), so a wide fallback glyph cannot shift the line.
- Draws only when something changed. An idle terminal draws nothing (the cursor stops blinking after a few seconds without input).

Termix and Retty also draw on Canvas. If M0 shows it misses the budget on a mid-range phone, the fallback is a `SurfaceView` with a glyph atlas in OpenGL ES, behind the same frame format.

### iOS

`CAMetalLayer` with a glyph atlas filled by CoreText, driven by `CADisplayLink`, paused when nothing changes. Spectty shows this approach at small scale. ProMotion needs `CADisableMinimumFrameDurationOnPhone`.

- The same render lists as on Android, read through a small C header (`goatty_frames.h`), without a copy on the Swift side.
- One vertex kind for everything: backgrounds, glyphs, box lines, curls and images are rectangles, drawn in one or two calls per frame. Rows that didn't change keep their rectangles.
- One atlas is shared by all panes with the same font and size. When it's full it starts over, and the rows are built again.
- What composed text (Japanese, dead keys) shows is always held back and drawn at the cursor by the view itself. The setting "Typing" only decides about autocorrect.

### Fonts

- [x] Bundle goatty's **JetBrainsMono Nerd Font** (four styles) and **Inter** for the UI, both OFL.
- [x] Fallback order: chosen font → user fallbacks → bundled JetBrainsMono Nerd Font → system emoji → system CJK. The desktop falls back the same way, so icons work with any font.
- [x] Import `.ttf` and `.otf` files, with a preview that includes icons, box lines and similar letters (`0O 1lI`).
- [x] Box drawing, blocks, Braille, Powerline and sextants come from goatty's `box_drawing.rs` geometry, not the font, so there are no seams.
- [x] Icons never shift the grid. A glyph wider than its cells is scaled down to fit.
- [x] Ligatures follow `terminal.renderer`: `glyphs` (off) or `shaped` (on).
- [x] A letter is exactly one cell wide. `Paint.measureText` rounds up to whole pixels, so widths are only ever taken from `getRunAdvance` (`FontSet.widthOf`), and a run is drawn as a whole only if its letters keep to the grid. Otherwise every letter would be a fraction off, and the cursor and selection ten columns away at the end of a line.

### Images

Kitty, sixel and iTerm2 images are decoded by `goatty-term`. The platform uploads each image once per id and keeps a bounded cache. On metered connections, large images wait for a tap (section 12).

### Accessibility

- [ ] TalkBack and VoiceOver read lines, and new output is announced in batches.
- [ ] All controls have labels and at least 48 dp / 44 pt targets, except key bar keys, whose size the user sets.
- [ ] Reduced motion, bold text and system font scale apply to the app UI. Terminal text keeps its own size.

## 8. Touch, keyboard and key bar

### Gestures

Every gesture has a visible alternative.

| Gesture | Result |
|---|---|
| Tap | Focus, show the keyboard. A click if the program uses the mouse |
| Tap on a link | Small sheet with the target: Open, Copy. Never opens at once |
| Drag up or down | Scroll with inertia. In a full-screen program: wheel events or arrow keys, as on the desktop. At the ends of the history the text gives way softly and springs back |
| Long press | Select a word, with magnifier, handles and Copy / Paste / Search / Share |
| Double tap, triple tap | Select word, select line |
| Drag past the edge while selecting | Scrolls and keeps selecting |
| Pinch | Text size, with the new column count shown |
| Swipe left or right on the tab bar | Previous or next tab |
| Swipe left or right in the terminal | Next pane of a split, else next tab, sticking to the finger like a page. Off for programs that use the mouse, can be turned off |
| Two-finger tap | Terminal menu (the desktop's right click) |
| Two-finger drag | Always scrolls goatty's history, even inside a mouse program |

- [ ] When a program uses the mouse, long press still selects text and a chip offers "Touch controls the app / the text".
- [x] A new line of output never moves text under the finger while scrolled up. The scroll pill shows "New output" with an arrow icon.
- [x] Previous and next command use goatty's prompt marks and appear beside the scroll pill.

### Text input

Terminals fail on Android mostly here, so it gets its own spike (M0.5).

| Mode | For | Behaviour |
|---|---|---|
| **Direct** (default) | Shells, vim, TUIs | Each key goes out at once. No suggestions, no autocorrect |
| **Composing** | CJK, dead keys, glide typing | The IME composes in an overlay at the cursor, and only committed text is sent |
| **Composer** | Prompts for agents, long commands | A normal text field with autocorrect, dictation, undo and several lines. Send with or without Enter |

- [x] Direct mode compares what the IME changed with what was sent, and sends the difference (Termix calls this `ImeShadow`). Backspace, autocorrect and Samsung keyboard replacements then stay correct.
- [x] Composer text survives a lost connection and an app restart.
- [x] The composer opens by itself for agents only if the user turns that on.
- [x] Passwords: Direct mode always tells the keyboard not to suggest or correct, by the type of its field. **Incognito keyboard** also asks it to learn nothing, in every mode. That's off at first, because Gboard then neither keeps nor offers what was copied. Text with line breaks from the keyboard's clipboard is a paste, with the same questions. goatty's prediction already stays hidden until the host echoes, so a password is never shown. A client cannot see that echo is off, so the composer has its own "Hide text" switch.

### Key bar

Default, one row, scrolls sideways:

```
┌──────────────────────────────────────────────────────────────┐
│ Esc  Tab  Ctrl  Alt  ◉arrows  /  -  |  ~   ^C   ⌘palette  ⌨  │
└──────────────────────────────────────────────────────────────┘
```

- **Modifiers:** tap for the next key only, double tap to lock, tap again to release. The state is always visible.
- **Arrows:** tap a side for one step. Hold and drag for a joystick that repeats faster with distance, with haptic ticks.
- **Long press on a key** shows variants: Esc → `` ` ``, Tab → Shift+Tab, `/` → `\`, `-` → `_`, ^C → ^D ^Z ^R ^L.
- **Pages:** swipe up for F1–F12, Home, End, PgUp, PgDn, Ins, Del.
- **Program rows:** an extra row by foreground program (vim, less, an agent asking for permission). goattyd already reports the program, and custom commands already have `when_program`.
- **Actions:** a key can be a key, chord, text, snippet, goatty action or custom command.

- **A touch is nothing yet.** The row scrolls, so a key waits 90 ms before it lights up, and vibrates only when it fires or opens its variants. A finger that scrolls away has done nothing.

- [ ] Layout editor: drag keys, change size and row count, live preview, reset, import and export.
- [ ] Layout per host, with a default for all.
- [ ] Key repeat, haptics and key size are settings.
- [ ] Modifiers combine with the soft keyboard **and** with taps (Ctrl+tap).

### Hardware keyboards

- [ ] goatty's default shortcuts work: the Linux table on Android, the macOS table on iPad. Both come from `goatty-config`.
- [x] The kitty keyboard protocol is encoded by `goatty-term`.
- [x] The key bar hides itself when a hardware keyboard is attached.
- [ ] Ctrl+Space, Esc and Alt+Tab limits on each OS are documented in the app.
- [x] Mouse and trackpad: hover, right click, wheel, drag selection.

## 9. Opening the app, workspaces, tabs, panes

### Places

Three places in a navigation bar at the bottom. Everything else is a page on top of them, with a way back.

| Place | What for |
|---|---|
| **Home** | Going on: the start screen below |
| **Hosts** | Setting up: every host with its state, add, edit, SSH keys |
| **Settings** | The pages of section 14 |

- The bar is hidden in a terminal and on pages below a place. A terminal needs the height.
- Back goes from Hosts and Settings to Home, and from Home out of the app.
- Adding a host is a plus in the title of Hosts. A large button for it appears only while there is no host: it is needed once, not every day.
- Workspaces live in Home, not in a fourth place. On wide and on low windows the bar becomes a rail at the side.

### Opening logic

The rule: **if there is somewhere obvious to go, go there. Otherwise ask.**

```
open app
 ├─ from a notification, link or widget ───────────► that tab
 ├─ app lock on ─► unlock, then continue
 ├─ no hosts yet ──────────────────────────────────► first run
 ├─ a recent session exists
 │     show its last screen at once, marked "Connecting…"
 │     ├─ connected, session alive ────────────────► continue there
 │     ├─ session ended ──► start screen, "That session ended"
 │     └─ no answer in 4 s ─► stay, offer Retry · Other places
 └─ otherwise ─────────────────────────────────────► start screen
```

A session is **recent** if all of these hold:

- the user was in it when the app was last left, and did not detach or close it
- that was less than 12 hours ago (setting: always, 1 h, 12 h, 1 day, never)
- its host is still configured

If the user touches anything while connecting, the app stops changing the screen by itself.

### Start screen: "Where do you want to jump in?"

```
┌────────────────────────────────┐
│ Where do you want to jump in?  │
│                                │
│ NEEDS YOU                      │
│ ● Claude Code asks permission  │
│   api · devbox · 2 min    [Go] │
│                                │
│ WORKSPACES                     │
│ ┌──┐ goatty                    │
│ │G │ 4 tabs  ● devbox  ⚑     … │
│ └──┘ 5 min ago                 │
│ ┌──┐ home lab                  │
│ │HL│ 2 tabs  ○ nas           … │
│ └──┘ Yesterday                 │
│                                │
│ STILL RUNNING                  │
│ nvim · ~/api · devbox          │
│ cargo build · devbox · 3 min   │
│                                │
│ NEW SHELL                      │
│ ● devbox   goattyd          ＋ │
│ ○ nas      SSH              ＋ │
└────────────────────────────────┘
```

1. **Needs you:** agents that are blocked. Hidden when empty.
2. **Workspaces:** a row each, like everything else here, but larger and with a mark of its own: one or two letters of the name on a color that comes from the workspace and never changes (`ui/Monogram.kt`). Next to it the name, its hosts in their colors, how many tabs, last used, and a bookmark on the one that opens at the start. A tap leads to all its tabs (below), not into the terminal. A button in the row has its last tab, open at the start, rename and close.
3. **Still running:** detached tabs and sessions that no workspace shows, so nothing is lost.
4. **New shell:** every host with its connection state, one tap away. Adding and editing hosts is in Hosts.

The drawing shows what goes where. The look follows the rules in section 14: icons and badges, no signs from the keyboard.

Behaviour:

- [x] Cached content appears immediately with its age, then updates in place. Rows never jump under a finger.
- [x] On Wi-Fi it contacts hosts used in the last 7 days, at most 4 at once. On cellular it contacts only the last-used host, and others on tap.
- [x] Slow or offline hosts show their state in their own row and never block the screen.
- [x] Search across hosts, workspaces, tabs and directories.
- [x] A small "Open here next time" option on long press pins a place as the start.

### A workspace: all its tabs

Most people have one workspace with many tabs, and a bar on a phone shows two of them. So every workspace has a page (`ui/terminal/WorkspaceScreen.kt`), and it's the way from the start screen into a terminal.

- [x] The tabs as rows, by host: program, name, what an agent does or needs, folder, number of panes. The one in front is marked. Then what is detached, what runs in no tab, and hosts for a first tab.
- [x] Opening it shows what was there last time at once, and connects its hosts meanwhile. A host that needs the user says so next to its name.
- [x] From seven rows on there's a field that finds a tab by name, program, folder, host or state.
- [x] The workspace's mark in the tab bar leads here, and from here back to the start screen. "All tabs" in the terminal's menu leads here too, and back to the terminal. Holding the mark switches workspaces.
- [x] A tab's options start with the last lines of its terminal.

### Host colors

A host's color comes from its name, as in goatty on a computer, or is picked on its page. It's on the host's sign wherever there's one, and on the active tab. The connection's state is a dot of its own.

- [x] One computer has one color. When a saved host turns out to be a computer that's known over another way, the one without a picked color takes over the other's, SSH first. Picking one is for both. goatty on a computer does the same when it pairs over SSH.

### First run

Two ways in, best first:

1. **Scan a code** (M6). Choose **Pair a phone** in goatty's settings on the computer, or run one command there, and point the camera at it (section 10). The first button on the start screen.
2. **Connect with SSH.** Host, user, password once. The app then offers to set up its own key.

Debug builds also have **Look around first**, an offline demo for tests and for AI agents without a host. Releases leave it out: it only confuses, and without the managed zsh it shows little of goatty.

### Phone layout: one pane at a time

- The tab bar scrolls sideways and shows program icons, agent state and activity marks as on the desktop. It starts with the workspace's mark, without its name: there is no room for one. The name stands in the side tabs of wide windows and in the switcher.
- **Tabs are pages** (`ui/terminal/Pager.kt`). The neighbor comes in beside the current one, sticks to the finger, and the background of the active tab glides along in the bar. A tap on a tab makes the same move. Only the page in front is a live terminal: the one beside it is drawn from its pane's last frame, and takes no touch, focus or size, so no shell is resized by a swipe. A tab that has no frame yet shows its icon and name.
- A tab with splits shows **one pane**, plus a small map of the split. Tap the map to pick a pane.
- Floating panes appear in the map as an overlay and open as a sheet.

**Viewing never changes the shared layout.** Splits, sizes and order change only through an explicit action (Split, Close, Move). Active tab, focused pane, zoom and scroll stay on the phone, as goatty already defines.

### Every screen: landscape, tablets, foldables, Chromebooks

The app has to look made for whatever it is on, not stretched. The layout follows the **window**, never the device or its orientation: a tablet in split screen is a phone, an unfolded phone is a small tablet. The limits are Android's window size classes.

| Window | Typical | Places | Pages | Terminal |
|---|---|---|---|---|
| **Compact**, width under 600 dp | Phone, folded phone, half a tablet | Bar at the bottom | One page at a time | One pane with the split map |
| **Low**, height under 480 dp | Phone in landscape | Rail at the side | One page, titles scroll away, buttons beside the content instead of below it | Tabs and key bar take one slim row each. A split shows if every pane has 40 columns |
| **Medium**, 600 to 839 dp | Tablet upright, foldable open | Rail at the side | One page, centered | Splits with dividers, floating panes, tabs on top |
| **Expanded**, 840 dp and up | Tablet in landscape, Chromebook, desktop mode | Rail at the side | List and page next to each other: hosts and a host, settings and their page | The same, and tabs in a sidebar if wanted |

- "Low" wins over the width: height is what a phone in landscape lacks, above all with the keyboard open. Then only the terminal and one row of keys stay.
- **The fold** is a border, not a place for content. With a separating hinge, a divider or the gap between list and page goes there. Half open on a table: terminal above, keyboard and keys below.
- Rotating, folding and resizing keep the focused pane, the scroll position, open sheets, selections and typed text. The terminal gets its new size once, when the window has settled, so the shell isn't resized with every frame.
- On wide windows, sheets become menus or dialogs at the thing they belong to, and are never as wide as the window.
- Edges: cutouts, rounded corners and gesture areas never cover text or keys.
- Rows and texts keep a readable width. Extra space goes to the terminal or to a second page, not into longer rows.

New screens are built for this from the start: they take their layout from the window size class in one place and never measure the screen themselves. `ScreensTest` draws each of them at five sizes: 411 x 891 (phone), 891 x 411 (landscape), 673 x 841 (foldable), 800 x 1280 and 1280 x 800 (tablet).

`ui/Window.kt` is that one place. `DemoTest` draws the running app, with the demo host in it, at all five sizes.

### Terminal size: the phone must not wreck the desktop

A session has one size and one controlling client. A phone that takes control reflows the desktop's window to 50 columns.

| Situation | What the phone does |
|---|---|
| Nobody else has the session open | Takes the size. goattyd already does this on attach |
| Another window controls it | **Watches**: scaled to fit the width, pinch to zoom, pan follows the cursor |
| User taps **Fit to phone** or types | Takes the size, like the desktop's "Take over" |
| Desktop is used again | The desktop takes it back by itself (existing behaviour), and the phone returns to watching |
| App stays in the background for 30 s | Detaches and attaches again. goattyd then gives control to the other window, and the phone stays on as a watcher |

After a network change the phone takes its size back. goattyd still counts the old, dead connection as another device for up to a minute, and without this the phone would watch itself (`Pane::reclaim_size`).

This differs from the desktop, which takes the size as soon as a pane comes into view. A setting restores that. A second setting, **minimum columns** (off, 80, 100, 120), keeps programs wide and pans sideways.

## 10. Connections

| | goattyd over SSH | goattyd over Tailscale | goattyd in the same network | Plain SSH |
|---|---|---|---|---|
| Path | `russh` channel running `goattyd proxy` | TCP to the host's tailnet address, port 7422 | TCP to its address in the network, encrypted by goatty | `russh` shell with a PTY |
| Login | SSH key or password | Device key, paired once | The same device key | SSH key or password |
| Sessions survive a drop | Yes | Yes | Yes | **No** |
| Workspaces, history on demand, prediction | Yes | Yes | Yes | Terminal and tabs only |
| Needs | sshd | Tailscale app on the phone | goattyd newer than 0.4.6-rc.2, switched on there | sshd |

### goattyd over SSH

1. TCP, SSH handshake, host key check, login.
2. Run goatty's existing connect script. It prints the platform and the goattyd path.
3. Run `goattyd proxy` on a channel and speak the goatty protocol over it.
4. Missing or too old: explain, ask, then install or update.

One SSH connection per host carries all channels. This needs a way to give `goatty-client` a ready stream (U1).

### goattyd over Tailscale

- goatty's gateway checks device keys but does **not** encrypt, because WireGuard does. The phone must therefore make sure the traffic really uses the tunnel.
- `100.64.0.0/10` is not proof. Mobile carriers use the same range for their own networks, so with Tailscale off, such an address could lead into the carrier's network.

- [x] Connect only when a VPN is Tailscale's **and** the route to the host uses it. Other VPNs give out addresses from 100.64.0.0/10 too, so only a `fd7a:115c:a1e0::/48` address counts as proof. Where Tailscale has IPv6 off, the route itself has to lead to other computers of a tailnet, and nowhere else. Bind the socket to that network on Android, and look at its own address once more after connecting. Prefer the host's `fd7a:115c:a1e0::/48` address, which carriers don't use. (`tailnet.rs` and `Tailnet.kt`. Open: a try on cellular with Tailscale really off. So far the check was only told that it is.)
- [x] If Tailscale is off, say "Turn on Tailscale" with a button to its app. Never fall back silently. Once it's on, the app connects by itself.
- [x] No looking for computers in the tailnet: the desktop uses the Tailscale command line tool for that, which phones don't have. Pairing codes carry the address.
- [ ] Later: embedded Tailscale (`libtailscale`), so no second app is needed.

### goattyd in the same network

Off until someone turns it on at the computer (`goattyd net enable --lan`, goatty's settings, or the host's page in the app). It then says its name, key and port in the network (DNS-SD, `_goatty._tcp`).

- [x] **Encrypted, always.** There's no WireGuard here, so goatty encrypts itself (X25519, ChaCha20-Poly1305), and both sides sign for it with their device keys. The phone never talks to a private address without that, also when something there asks for it. A host that did encrypt once and doesn't anymore, after a downgrade for example, isn't connected to, and the app says why.
- [x] **Only the network the address belongs to.** The socket is bound to the Wi-Fi or cable whose address range fits, also while a VPN is on. The phone's own hotspot and a VPN home work too. Somewhere else, the app says that the host is in another network. The same address in a stranger's network leads to a computer with another key, which is refused before anything is sent to it.
- [x] **Found, not typed.** "Add a host" lists the computers around by themselves (`NsdManager`). Who announced something and doesn't answer with the same key isn't shown. That's no proof yet, anyone in the network can say so: a computer proves its key when the phone pairs or connects, and until then only its address is believed.
- [x] **Addresses change.** A connected host tells its address in the network, and the app keeps it. If a host isn't reached anymore, the app looks for its key while it's in front, for 15 s once a minute, and goes on at the new address.
- [x] **One computer, two ways.** Tailscale and the network share one host and one key. As in goatty, Tailscale is tried first, which finds the short way at home by itself. The network is used when Tailscale is off or doesn't get there. If neither leads to the host, the app says what was wrong with both.
- [x] **The phone's own question.** The first connection in a network makes iOS ask whether the app may use it, and iOS may turn that connection down before the answer. So a pairing that reached nobody tries again when one is back in the app.
- [ ] Android 17 asks people before an app may use the local network. That starts for this app once `targetSdk` is 37: ask for `ACCESS_LOCAL_NETWORK` when "Add a host" looks around, and say so if it's refused. iOS asks already, and needs `NSBonjourServices` and a reason in its `Info.plist` (M8).
- [ ] Try it with a computer in a home network. So far goattyd ran on the phone itself, and in a container next to `gm-cli`.

### Pairing with a code

A pairing code (**Pair a phone** in goatty's settings under Network, or `goattyd net pair --qr`) is single use and pairs with a goattyd in the tailnet. An SSH code (`goattyd ssh-code --qr`) carries **addresses, port, user and host key fingerprints**, never a private key: it fills in the form, and the app checks the host's key against it instead of asking. Both come from the camera, the clipboard or a link (`goatty-pair:`, `goatty-ssh:`), and nothing pairs or connects before the user said yes. Pointing the app's own camera at a pairing code is a yes: it pairs at once. A code from the clipboard or a link asks first, because someone else may have put it there, and so does a scanned one with a saved host's name but another key: it says that it replaces that host. The keys of an SSH code only count for the addresses it named. If Tailscale is off, pairing goes on by itself once it's on. Without a camera, both screens show the same six digits. In the same network, the computer can show a short code instead (`goattyd net pair --lan`), which is typed on the phone. Both sides prove that they know it without sending it, so nobody in between can take the computer's place. It works once.

The phone can also do the host's part: a connected host's page **Pairing and devices** turns its availability on and off, over Tailscale and in the same network, lists and unpairs devices, shows a code for another device and compares its digits. A host that is connected over SSH can be paired from there without any code.

### Several routes to one host

- [x] A host can have several addresses: home network, Tailscale, public name. They race with a short head start for the best one, and the last good route per network is remembered (`routes.json`).
- [x] All routes must show the same pinned host key. If one shows another, the warning names the address it came from.

### Several connections to one computer

A computer that was saved over SSH, paired, and saved once more for the way through a jump host is one computer. As in goatty, the app shows it once, and what was saved are its **connections** (`computers.rs`).

- [x] **goattyd's key decides.** It's asked for over SSH and known from pairing, and it's kept with the host. Without it, the same sessions tell (number, process and start time). Until a host was connected once, the same address, port and user count as the same computer, and so does the SSH host key: when a paired computer connects, its SSH server is asked for its key (nobody logs in), and a saved host with that key in the app's `known_hosts` and the same user is that computer. So imported hosts with a public address join the paired one. Hosts without goattyd stay on their own.
- [x] **Order:** the one that was picked for this host, then paired, SSH in the same network, other SSH, SSH over Tailscale. The next one gets a try after 3 s, or at once when one fails. It ends early only when goattyd itself is the problem, or when the user said no or got a password wrong.
- [x] **When the connection is lost,** the others are tried after 10 s, and terminals go on over the one that works. Only one stays connected. An attempt nobody asked for never asks for a password.
- [x] A host's page lists its connections, says which one is in use, and lets the user choose the one to try first. Name, color, place in the list and data use belong to the computer. Removing one connection leaves the others.
- [x] The setting **Show each computer once** turns it off: then every saved host is there on its own.
- [ ] goatty's setting for the kind of connection to prefer everywhere (`ssh.prefer_route`). Here it's chosen per host.

### Plain SSH

There is no daemon. `goatty-plain` stands in for one inside the app: it speaks goatty's protocol to the same client and runs the terminals in `goatty-term`, each on an SSH channel of its own. So tabs, scrolling and search are the same code as with goattyd. What it can't do is outlive the connection. Such a host has workspaces too, for as long as the app is connected to it.

- [x] The host's page says "Shells end with the connection" and offers goattyd, or tmux through a command that runs on connect. That command is read for each first terminal, so changing it doesn't sign out. Changes that do end shells are asked about before saving.
- [x] After the time limit in the background, a host stays connected while shells run on it without goattyd. When its connection is lost, the app says that they were cut off.
- [x] Jump hosts, each with its own host key check and login. A host over Tailscale can't be one: there's no SSH.
- [x] Agent forwarding ("Lend SSH keys") off by default, with a confirmation per use that says what is signed and with which key. The agent ends with the last shell that lends keys. Only without goattyd, whose terminals outlive the connection that would carry it.
- [ ] Port forwarding (local) later.

### Installing or updating goattyd

- goattyd is 17 to 26 MB per platform in the 0.4.6-rc.2 release. It cannot be in the app for five platforms, and on cellular the upload matters.
- [x] Default: **the host downloads it** from the GitHub release. The app sends the expected SHA-256, and the host checks it before use.
- [x] If the host has no internet: the phone downloads, verifies and uploads it, after showing the size.
- [x] Tailscale hosts have no SSH. They use protocol v19 `InstallDaemon` with 1 MiB parts.
- [x] Checksums come from inside the app for the matching goattyd version, not from the same place as the download.
- [x] Restarting a daemon that has sessions needs a clear confirmation.

## 11. Keys, passwords and app security

### Where secrets live

| Secret | Android | iOS |
|---|---|---|
| New SSH key (default) | ECDSA P-256 **inside** Keystore, StrongBox if present, otherwise TEE. Cannot be exported | P-256 in the Secure Enclave. Cannot be exported |
| Ed25519 or imported key | Encrypted with an AES-256-GCM key from Keystore | Keychain, this device only |
| Passwords, passphrases | Same as above | Same as above |
| goatty device key (ed25519) | Same. Needs U5, because goatty stores it in a plain 0600 file | Same |
| Known host keys, host list | App storage. Not secret, but protected from silent change | App storage |

- [ ] Secrets cross into Rust only at the moment of use and are wiped after. They never appear in logs, crash reports or exports.
- [ ] Biometric prompt per key: never, once per unlock, every use.
- [ ] Invalidated keys (new fingerprint enrolled, screen lock removed) lead to a clear repair path, not an unknown error.
- [x] Android cloud backup and device transfer exclude the vault. Keychain entries are `ThisDeviceOnly`.

### Making keys easy

- [x] **Set up a key for me:** log in once with a password, the app creates a key in secure hardware, adds the public key to `authorized_keys`, and tests it. It says what it does before it starts. A saved password can be removed under Edit, and the key's page shows the public key.
- [x] Share the public key by copy, QR code or share sheet.
- [ ] Import OpenSSH, PEM and PuTTY keys from a file or by pasting, with passphrase. The clipboard is cleared after a paste.
- [ ] Per host: which key, which user, password allowed or not.
- [x] Import hosts from an `~/.ssh/config` file, including `Port`, `User`, `ProxyJump` and `IdentityFile` names. What was left out (`Include`, `Match`) is said.
- [ ] RSA (SHA-2), ECDSA, Ed25519 and certificates. FIDO security keys later.

### Host keys

- [x] First contact shows the fingerprint and how to check it on the computer. Codes from section 10 carry it already.
- [x] A changed key blocks the connection. If it's a jump host's, the warning names that host, and only its key is forgotten. Replacing it takes a deliberate step and is never the default button.
- [ ] Stored in OpenSSH `known_hosts` format, listed with the hosts' names, and each can be forgotten. A key marked `@revoked` in an imported file is refused for every host its patterns cover. Import and export work. (Built and tested on a computer. On a phone the list was seen, not yet a file coming in or going out.)

### The app itself

- [ ] App lock: off, on open, after 1 / 5 / 15 minutes, with biometrics or the device code.
- [ ] Hide the terminal in the app switcher, and optionally block screenshots.
- [ ] The cached last screen is encrypted, excluded from backups and deleted when the user detaches. With app lock on, it appears only after unlocking.
- [ ] Notifications hide program text on the lock screen by default.
- [x] No analytics. Crash reports only if the user sends them.

### Threats considered

| Threat | Answer |
|---|---|
| Lost or stolen phone | Keys in hardware, app lock, revoke the device on the host (`goattyd net`), short guide in the app |
| Fake server | Pinned host keys, codes with fingerprints, no "accept all" |
| Hostile program in the terminal | Clipboard reads denied, writes announced, links need a tap, titles and notifications shown as plain text, goatty's parser limits |
| Hostile paste | goatty's paste checks (`paste.confirm`) |
| Tailnet traffic outside the tunnel | Route check, section 10 |
| Another app opening `goatty://` links | Links only navigate |
| Another app or a website opening `goatty-pair:` or `goatty-ssh:` links | They only open the question or the filled-in form, routes included. Nothing is sent before a yes |
| Malicious update of goattyd | Checksums built into the app |

## 12. Cellular, background and battery

### What goatty already gives us

Flow control with an adaptive window, skip-and-resync when a client falls behind, history on demand, compressed snapshots, reattaching many panes in one round trip, and local echo prediction. This is most of the hard work, and a main reason for architecture B.

### What a phone needs on top

- [x] **Network change:** Android's default network callback and iOS's path monitor trigger an immediate reconnect, without waiting for backoff. (Android: tried with the test host and between the emulator's Wi-Fi and cellular, under 3 seconds. Not yet between real networks.)
- [x] **Waking up:** on return to the foreground, send a ping and reconnect if nothing arrives in about 2 seconds. goatty's normal limit is 20 seconds, which feels broken on a phone (U2).
- [x] **Honest state:** the last screen stays visible but dimmed. A thin bar says "Reconnecting…" with the reason. Typing is refused with a short shake, and the composer keeps text.
- [x] **Slow links:** prediction shows typed characters early above 30 ms, as on the desktop.
- [x] **Hidden panes:** on metered networks, only visible panes stream. Others are detached and reattached when shown. Agent state for hidden panes needs U3.
- [x] **Smaller first load:** fewer history lines on metered networks (500 instead of 2000), the rest on scroll.
- [ ] **Live output is not compressed** in the protocol today. Try SSH compression (`zlib@openssh.com`), and consider U8. Not tried yet: it needs real numbers from M5.6 first.
- [x] **Data use** per host, shown in its details. A data saver switch: auto, on, off. Not for hosts over Tailscale or in the same network, where goatty's client talks to the socket directly and the app can't sit in between (needs U2): they show no data use, load the whole history, and ping every 5 s also in the background.
- [x] **No reconnect loops** without a network. Wait for the system to report one.

### Background

| | Android | iOS |
|---|---|---|
| Limit | Processes without a foreground service are stopped or lose the network | Apps are suspended shortly after leaving the foreground, and sockets can then be reclaimed |
| Choice | Foreground service while connected, with a permanent notification and "Disconnect" | A short background task, then a clean detach |
| On return | Usually still connected | Last screen at once, reconnect, reattach |

iOS cannot hold a terminal connection in the background, and no design changes that. goattyd is what makes this fine: sessions keep running on the host.

**Android service type:** `specialUse`, with an explanation for Play review. Several SSH apps declare `remoteMessaging`, but Android documents that for passing text messages between devices, and Play's example is linking a messaging web client. `dataSync` has a daily time limit. Whether Play accepts our explanation is unknown until we submit, so M5 submits early to a test track.

- [x] Stop the service after a set time in the background (15 min, 1 h, 4 h, until I disconnect). Default 1 h.
- [x] Heartbeat: 5 s in the foreground, about 45 s in the background. goattyd drops a silent client after 60 s. A ping every 5 s would keep the radio awake (U2).
- [x] Keep the processor awake only while an agent works, so that its question arrives, and at most as long as the connection is kept.
- [x] Draw nothing and stop prediction timers in the background.
- [x] Explain battery settings only on phones where the vendor kills services, and only after it happened.

### Later

QUIC would let a connection move between Wi-Fi and cellular without a new handshake. goatty decided against it for the desktop (`docs/tailnet.md`), and phones are a new argument for it. Reopen that only if M5 shows that fast reconnects are not good enough.

## 13. Notifications and push

goatty already knows when an agent waits, finishes, or a program sends a notification.

**Stage 1, connected (M5).** Local notifications while the app has a connection. Covers Android with its service.

- [x] The app asks for the phone's permission when it makes sense: once, when a real host's terminal is on screen for the first time, with a word on what for (`ui/Allowed.kt`). Turning on one of its switches asks as well, and leads to the phone's settings if the phone doesn't ask anymore.
- [x] Same switches as the desktop: agent waits, agent done, programs.
- [x] Tap opens the exact tab. No notification for the pane on screen.
- [x] Android channels per kind. Grouped by host.
- [x] Hidden texts on the lock screen are the app's own work: Android hides them only if the phone is set to. Titles are neutral while the phone is locked and complete once it is unlocked.
- [ ] A permission request may be answered from the notification only after unlocking and only with the full question shown. Off by default. **Left out of M5:** goatty's report says that an agent waits and for what, not which keys answer it, so the app would have to guess what it types into a program. The tap leads to the question instead.

**Stage 2, push (M9).** Needed for iOS and for a phone that is not connected.

```
goattyd ─► (encrypted for this phone) ─► relay ─► APNs / FCM / UnifiedPush ─► phone decrypts
```

- The phone's push key is exchanged during pairing, so the relay sees only a device token, a size and a time.
- goattyd opens no listening socket for this, but it does make outgoing HTTPS requests. That is new for goatty, so it is **off until the user turns it on per host**.
- The relay is small and open source. Someone must run it (section 19).

**Stage 3.** iOS Live Activity and Android ongoing notification with progress. Widgets with workspaces and agents.

## 14. Settings and sync

- The app uses goatty's own `ClientSettings` and file format. Values that make no sense on a phone are kept in the file, hidden in the UI, and marked in [`features.md`](features.md).
- Phone settings live in `mobile.json`: key bar, gestures, start, size policy, data saver, app lock, background time.
- Host settings are edited through the protocol, as on the desktop, with rollback to earlier generations. Unlike there, a change counts at once and can be undone.

### Pages

Settings start with a short list of pages in groups. A page holds one topic and its rows are sorted into titled groups. No page is a list of everything.

- All settings are data (`ui/settings/SettingsModel.kt`): `Toggle`, `Pick`, `Amount`, `Link` and `Act`, each with a title and search words. One renderer draws them, so spacing, separators and sliders cannot differ from page to page. A test checks that every setting is on a page and changes only itself.
- `Appearance` keeps a preview of the terminal in place above its rows, which follows a slider while it is held.
- More than a handful of rows on one topic get a page of their own.
- **The list has goatty's own groups**, in its order: Look, Behavior, Shell, Commands, Connections, goatty. Who knows the desktop finds everything where it was; what only a phone has (key bar, touch, data, app lock) stands where one would look for it.
- **Not everything of the desktop is here.** Left out is what changes nothing on a phone (roundness, window, interface font) and what only few change after setting it up once (colors of single prompt parts, replaced paths). It stays untouched in the host's files. `features.md` marks each one.

### Settings of a host

Shell, prompt, history, environment, plugins, aliases, expansions and snippets belong to a computer, not to the phone. Their pages are drawn by `ui/setup/HostPage.kt`; the core keeps a draft per host in `setup/`.

- **No Apply.** A change shows at once, is saved after 0.9 s of rest, and a bar says so with "Undo" and "Use in open shells". Several changes in a row become one version on the host. If saving fails, the bar stays with the reason and "Try again", and the draft isn't lost.
- **Which host** is only asked with more than one. It starts with the one the user is on. If hosts share their settings, all of them are the first choice.
- **Others may change the same file.** Before saving, the changes are carried over to what the host has now, key by key.
- **Plugins describe their settings, the app draws them** with the same rows as its own. A new plugin needs no new app. Before installing, what it may do is shown in goatty's words, with its code.
- **Shell tools are offered, not explained.** If goatty's own plugins miss their programs, the host's page, the plugins page and the shell check offer to install them, one after the other, without sudo.

### Snippets and commands with blanks

They open in the key bar's place, above the keyboard, so the prompt stays in sight and the terminal keeps its size. Search first, then one blank after the other, with the finished line above them. Folders and numbers get what fits them: suggestions of the host, a number pad. "Insert" puts it at the prompt, "Run" also presses Enter; what deletes something only has "Insert". Touching the terminal closes the list, but never throws away blanks that were half filled in.

### Search (M7.11)

- The field stands above the settings list. It looks through every page, setting, plugin and plugin setting (`settingEntries`), by title and by what else one might call it (`words`).
- Whole words and their beginnings count first, then beginnings of words like `nt` for "New tab". Letters scattered over a name only count if nothing else fits: "path" isn't "Floating **pa**ne wid**th**". One ranking for everything that can be searched (`fuzzy.rs`).
- Choosing a result opens its page, unfolds and scrolls to the row, and the row lights up once (`ui/Aim.kt`).

### How the app looks and speaks

Rules for every screen. The parts are in `ui/Parts.kt`.

- **Say it once, and briefly.** A row has a title and at most one line below it. A state is a word in a `Pill`, not a sentence. If it can be two words, or the row is about names, it gets a line of its own (`ReportLine`): next to a name it leaves no room for it. What needs a paragraph belongs behind "Details" or into the docs.
- **No signs from the keyboard as decoration.** No long dashes, arrows, middle dots, ellipses or curly quotes in texts. Facts next to each other are `Fact`s with icons. `scripts/ui-text.py` refuses such texts in CI.
- **Rows live in a `Group`.** The gap between them separates them. There are no lines to place by hand.
- **Every button has an icon.** One `PrimaryButton` per screen at most, for what one came for.
- **Names say what happens.** "Copy output", not "Last command's output". An icon must fit the verb, not the thing.
- **An icon stands alone only if everyone knows it**: back, close, add, edit, search. Ending a session is a word in a menu.
- **It's called a host**, everywhere.
- **Choosing one of several looks the same everywhere** (`ui/Choice.kt`): a sheet with a title on phones, a menu at its row on wide windows, the current one with a check. It closes on choosing. No list inside a dialog.
- **A name is never a prompt.** Titles from programs, sessions and commands go through `ui/Names.kt`, which takes out prompt signs, symbols of special fonts and line breaks. If only a prompt or path is left, the program's name stands in, then the folder's, then "Shell".
- **Sheets take part of the screen.** At most 72 % of its height. If a sheet scrolls, its rows scroll and only the handle moves the sheet.

### Sync

- [x] **Bring your look from a computer:** read `settings.json` and themes from a connected goatty desktop (protocol v13 can read files), say what was found, then import theme, shortcuts and custom commands. One time, not live.
- [x] Shared shell config (`Shared`, v18): the phone relays between hosts like a desktop client and signs with its own device key. A computer that takes part has to trust it first, with goatty's review dialog.

The phone has no shells, so it never follows the shared settings itself: it changes them and carries them from host to host. `core/.../sync/` does that on top of goatty's own `goatty_config::shared`, which makes, merges and checks the signed entries.

- **Nothing is written to a host unasked.** Looking only reads. After taking part, only hosts get something that follow the same settings, or that the user turned on (`sync::access`).
- **The phone's copy comes first.** A change is signed and kept there, then given to every connected host. One that's off gets it when it connects.
- **Before a change is saved, the host is asked for news.** What the user does then is the newer answer. Two answers to choose from only appear if both devices really couldn't know of each other.
- **Whom a change reaches** stands on top of every page of a host: all synced hosts, or only one. What belongs to one computer (shell, editor, folders, startup files) is never shared, and has a group of its own that says so.
- **Turning a host on** keeps what was set there and adds what it lacks. goatty on a computer also keeps what the host lacks as a difference; on a phone nobody would expect that.
- **What waits for the user** (conflicts, new devices, changes made on a host, plugins to review) is on the Sync page, and its row in the settings says so.
- [x] Export and import a goatty profile. Secrets are never included.

## 15. Changes needed in goatty

These are proposals for the goatty repo. Nothing there has been changed. The milestone in brackets needs the change first.

- [x] **U1 Embedded SSH client** (`goatty-client`, before M2). `SshTarget` runs its commands with the system's `ssh`. Add a `RemoteShell` trait it can use instead. Then the proxy command, Windows detection, install, restart and error diagnosis work on a phone unchanged.
- [ ] **U2 Connection control** (`goatty-client`). `network_changed()`, `probe(timeout)` and a heartbeat interval that can change at run time. **Not needed for M5:** `wire.rs` sits between `goatty-client` and the connection. In the background it answers the client's pings itself and sends a real one every 45 seconds. It also asks for less history on metered networks. U2 would make it smaller.
- [ ] **U3 Status without output** (protocol, before M5 if possible). Subscribe to agent state, title, program, bell and notifications of a session without its output. Saves data on cellular and is the base for push. **Open:** until then, hidden panes on metered networks tell nothing about their agents while they are not shown. New message at the end of the enum, new protocol version.
- [ ] **U4 GPUI-free crates** (`goatty-app`). `box_drawing.rs` and `links.rs` before M3, the rest before M4. Start with the parts that barely touch GPUI:

  | Part | Lines | GPUI mentions |
  |---|---:|---:|
  | `workspace/layout.rs` | 845 | 0 |
  | `workspace/saved.rs` (format and three-way merge) | 1088 | 29 |
  | `terminal/links.rs` | 1026 | 6 |
  | `agent/mod.rs` | 509 | 11 |
  | `terminal/box_drawing.rs` (done: `goatty-term`'s `box_drawing`) | 1186 | 13 |
  | `command_palette/registry.rs` | 847 | 14 |
  | `workspace/store.rs` | 737 | 10 |
  | `workspace/sync.rs`, `multi.rs`, `shared_sync.rs` | 5905 | 287 |

  The last row needs real refactoring: it holds the loop that saves, rebases and reconciles a workspace. If that split is not ready by M4, `goatty-mobile-core` gets its own small loop on top of the shared `merge`, tested against the same cases, and is replaced later. **That is how M4 did it** (`crates/goatty-mobile-core/src/workspace`). Two races found there while saving may exist in the desktop's loop as well and are worth a look. The desktop must use the new crates too, or they will drift.
- [x] **U5 Injectable identity and address** (`goatty-net`, before M6). Merged with goatty's pull request 673. `Identity` from bytes held by a vault, and pairing or login with a plain address instead of a `Tailscale` command line object.
- [x] **U6 Codes for phones** (`goattyd`, before M6). Merged with the same pull request, not in a goatty release yet. `goattyd net pair --qr`, and an SSH variant with address, user and host key fingerprint.
- [ ] **U7 Compatibility promise** (protocol, before the first store release). Client and daemon already negotiate: both use the lower of their two versions, as long as it is inside `MIN_PROTOCOL_VERSION..=PROTOCOL_VERSION`. New messages therefore don't lock anyone out. Only raising the minimum does, as v20 did (minimum and newest are both 20 today). Proposal: after the first store release, the minimum stays at least 6 months behind, tested in goatty's CI.
- [ ] **U8 Compressed live output** (protocol, later). Only if measurements on cellular show a real gain.
- [x] **U9 Android build fixes** (`goatty-term`, before M1). `media.rs` uses `shm_open` and `shm_unlink`, which Android lacks. Turn that image path off there.
- [x] **U12 Rows above the viewport** (`goatty-term`, before M2). `snapshot_into` copies exactly the visible rows. Smooth scrolling shows part of one more.
- [ ] **U10 Push sender** (`goattyd`, before M9). Off by default, set per host.
- [ ] **U11 File upload** (protocol, later). Send a photo or file to a host over Tailscale. SSH hosts can use SSH.

## 16. Quality: budgets, tests, CI, release

### Budgets

These are targets. Reference phone: a mid-range device about three years old, release build.

| What | Target |
|---|---|
| Key to screen on a local echo, p95 | 30 ms |
| Frame work on the UI thread, p95 | 4 ms (fits 120 Hz) |
| Scrolling 10,000 lines | No dropped frames at the display's rate |
| 50 MB of `cat` output | UI keeps responding, Ctrl+C works within 200 ms |
| Cold start to the cached last screen | 700 ms |
| Resume to live on 100 ms latency, SSH | 1.5 s |
| Resume to live on 100 ms latency, Tailscale | 0.8 s |
| Idle in the foreground | 0 frames drawn after the cursor stops blinking |
| Idle in the background | At most 1 MB per hour |
| Download size, one architecture | 40 MB |

**Measurements** (2026-12-22, Pixel 9 with its display at 60 Hz, **release build**, test host in a container behind `adb reverse` over Wi-Fi). A phone from the upper class and 60 Hz: 120 Hz, a slower phone and a real cellular network are still open.

| What | Target | Measured |
|---|---|---|
| Key to the frame with the shell's echo, 60 letters (50th / 95th) | 30 ms at the 95th, for a local echo | 20 / 59 ms, with the way to the host and back over Wi-Fi in it: **not shown yet** |
| Core's part of it: pull / draw (95th) | 4 ms together | 0.53 / 0.54 ms |
| Whole frame while flinging through 10,000 lines (50th / 90th / 95th / 99th) | No dropped frames | 6 / 8 / 8 / 10 ms, none of 1,655 dropped |
| Whole frame while `cat` prints 63 MB | UI keeps responding | 6 / 9 / 12 / 15 ms, none of 77 dropped, over in 2.9 s |
| Ctrl+C during a long `cat`, until the prompt shows | 200 ms | About 120 ms (± 50 ms, from a screen recording) |
| Cold start to the first screen | 700 ms | 169 to 269 ms |
| Back after 60 s, until a typed key arrives | 1.5 s at 100 ms latency | 0.28 s; 0.35 s with 60 ms added each way |
| Idle for 15 s after the cursor stopped blinking | 0 frames | 0 frames |
| Memory (PSS) after a large `cat` | | 139 to 155 MB |
| Release APK | 40 MB | 26.5 MB |
| Interrupting 23 MB of output on a 1 Mbit/s link (command line client) | | Output over after 2.3 s, next answer after 5 ms |

The debug build on the same phone: 9 / 12 / 13 / 17 ms while flinging with 0.48 % janky frames, a cold start of 496 to 697 ms, 190 to 206 MB.

### Tests

- [ ] **Core:** unit tests on the desktop, with no phone needed. Workspace merges run against goatty's own test cases.
- [ ] **End to end:** `testhost` runs a real goattyd and sshd. Never the user's own daemon.
- [ ] **Compatibility:** the core against the oldest supported and the newest goattyd.
- [ ] **Bad networks:** `tc netem` profiles for 4G, weak 3G, 5% loss, 30 s outage, address change.
- [ ] **Rendering:** screenshots for box drawing, Nerd Font icons, emoji, CJK, wide characters and images, compared with the desktop.
- [ ] **IME:** recorded edit sequences from Gboard, Samsung Keyboard, SwiftKey, and Japanese and Chinese input, replayed as tests.
- [ ] **Lifecycle:** process death on every screen, rotation, fold, split screen.
- [ ] **Benchmarks:** Macrobenchmark on a real phone for each release.
- [ ] **By hand, before each release:** a list with vim, htop, tmux, lazygit, fzf, Claude Code, Codex.
- [ ] **Fuzzing:** frame decoding and import formats (keys, `ssh_config`, codes).

### CI

- [ ] Rust checks and tests on Linux for every change, plus type checks for both phone targets.
- [ ] Android build and emulator tests on Linux (`cargo-ndk`).
- [ ] iOS build and simulator tests on macOS, with pictures of every screen on an iPhone and an iPad, and an unsigned app to install (`docs/ios-testing.md`).
- [ ] Licence check that refuses GPL and AGPL, and a dependency security audit.
- [ ] A weekly build against goatty `main`, to notice breaking changes early.

### Release

- [ ] Google Play: internal test track from M2, closed test from M5.
- [x] GitHub releases with signed APKs, which Obtainium installs and updates. F-Droid later, with a build that has no Google services.
- [ ] App Store: TestFlight from M8. Reviewers need a test host to log in to: releases have no demo.
- [ ] Encryption export questions answered for both stores.

## 17. Implementation plan

Each milestone ends with something usable and a check that decides whether it is done. Size is relative effort (S, M, L, XL).

```
M0 prove ─► M1 core ─► M2 first session ─► M3 terminal ─► M3b app ─► M4 workspaces ─┬► M5 cellular ─► M6 connections ─► M7 parity ─► Android 1.0
                                                                                      └► M8 iOS ───────────────────────────────────► iOS 1.0
                                                                                                         M9 push and extras
```

### M0: Prove the risky parts (M)

Throwaway code. No product work before this passes.

- [ ] **M0.1** Build and link the goatty crates, `russh` and UniFFI for a real Android phone and an iOS simulator. Done for Android. iOS waits for a Mac or CI.
- [ ] **M0.2** Android view drawing recorded frames: Canvas with one `RenderNode` per row, measured on a mid-range phone. Meets the budget on a Pixel 9. A mid-range phone is open.
- [ ] **M0.3** Pull frames through JNI at 120 Hz under a flood of output. No dropped frames at 60 Hz, and pulling and drawing take about 1 ms of the 8.3 ms a 120 Hz frame has. Open: a display that runs at 120 Hz.
- [x] **M0.4** `goattyd proxy` over a `russh` channel from a phone, with `goatty-client` on top.
- [ ] **M0.5** IME test: Gboard, Samsung Keyboard and Japanese input against a shell and vim. Gboard passes on a phone. The others only pass with simulated edits.
- [x] **M0.6** Sign an SSH login with a key inside Keystore, using `russh`'s `Signer`.
- [x] **M0.7** Build with 16 KB pages, and measure library size: 10.7 MB for the core, 26.5 MB for the release APK.

**Done when:** M0.2 and M0.3 meet the frame budget, or the OpenGL ES fallback does. If neither does, return to section 5.

### M1: Core and foundations (L)

- [x] **M1.1** Repo layout, build scripts, CI, licence files. The CI file is written but has not run yet. Include a check that every goatty action, setting and protocol message appears in `features.md`.
- [x] **M1.2** U1 and U9 agreed and merged in goatty.
- [x] **M1.3** `goatty-mobile-core`: hosts, connections, panes, versioned state snapshots.
- [x] **M1.4** `goatty-ssh`: login with password, key and keyboard-interactive, host keys, jump hosts, several channels.
- [x] **M1.5** `goatty-mobile-ffi`: UniFFI, frame buffer, panic handling, version check.
- [x] **M1.6** `testhost` with network shaping.
- [x] **M1.7** A small desktop command line client on the core, for tests without a phone.
- [ ] **M1.8** iOS framework builds in CI. The job is written but has not run yet.

**Done when:** the command line client attaches to a goattyd over SSH in `testhost`, survives a 30 s outage, and reattaches.

### M2: First real session on Android (L)

- [x] **M2.1** App shell, goatty theme colors, Inter, icons.
- [x] **M2.2** Add a computer by SSH, host key screen, password login.
- [x] **M2.3** Vault, hardware key, "Set up a key for me".
- [x] **M2.4** Terminal view, direct typing, simple key bar, scrolling.
- [x] **M2.5** List, open, create and detach sessions.
- [x] **M2.6** Reconnect with visible state.
- [x] **M2.7** Detect a missing or old goattyd, install or update after consent.

**Done when:** on a fresh phone, a goatty user reaches a running desktop session over SSH, types in vim, loses the network, and continues in the same session.

### M3: The best terminal on Android (XL)

- [x] **M3.1** Fonts: bundle, fallbacks, import, ligatures, box drawing (first part of U4).
- [x] **M3.2** Gestures and selection with handles and magnifier.
- [ ] **M3.3** All three input modes. Built. Open: composing with real Japanese, Chinese and Samsung keyboards.
- [x] **M3.4** Full key bar with variants, joystick, pages, editor.
- [x] **M3.5** Hardware keyboard, mouse, trackpad.
- [x] **M3.6** Links, images, search, output viewer, command jumps.
- [x] **M3.7** Paste checks, clipboard rules, terminal menu.
- [x] **M3.8** Local echo prediction.
- [ ] **M3.9** Accessibility. Built: lines and new output for screen readers, labels everywhere. Open: a try with TalkBack.

Open budget: key to screen on a local echo. The 59 ms at the 95th percentile measured so far include the network, so they neither meet nor miss the 30 ms.

**Done when:** every budget on typing, scrolling and drawing is met, the IME recordings pass, and the manual program list has no open blockers.

### M3b: Foundations of the app (M)

From using M0 to M3 on a phone: the terminal was there, the app around it wasn't. Done before M4, because workspaces and the start screen build on all of it. Design: sections 7, 8, 9 and 14.

A tick here means built and checked by tests and screenshots. The phone has the last word below.

- [x] **M3b.1** Letters, cursor and selection share one grid at every text size (section 7, Fonts).
- [x] **M3b.2** The key bar vibrates for keys, not for scrolling.
- [x] **M3b.3** One set of parts for all screens, with the rules in section 14 and `scripts/ui-text.py` in CI.
- [x] **M3b.4** Navigation bar with Home, Hosts, Settings. Logo and name in the title of Home.
- [x] **M3b.5** Host page: address and state once, sessions, everything technical under Details.
- [x] **M3b.6** Host form: "Sign in with" password or SSH key, always visible, never chosen in silence.
- [x] **M3b.7** Settings in pages from one model, sliders with steps and a live preview, prepared for search.
- [x] **M3b.8** Terminal menu for a phone: what a thumb can't do otherwise. Previous and next command stay beside the scroll pill and as keys, select all in the menu of a selection, `$EDITOR` as a key.
- [ ] **M3b.9** Try on a phone: cursor and selection at several sizes and with an own font, a selection over a wrapped line, the vibration while scrolling the key bar, pulling and scrolling the menu, sliders at the screen's edge, a host form without a password.

**Done when:** M3b.9 finds nothing new.

### M4: Workspaces and the start screen (L)

- [x] **M4.0** Window size classes in one place, the rail, list and page next to each other, landscape, and `ScreensTest` at five sizes (section 9, Every screen). First, so that everything below is built on it.
- [x] **M4.1** Our own save loop as described in U4. The shared crates come later.
- [x] **M4.2** Join, show, save and merge workspaces. Live updates.
- [x] **M4.3** Tab bar with icons, agent state, activity.
- [x] **M4.4** One pane at a time with the split map, floating panes.
- [x] **M4.5** Home becomes the start screen: needs you, workspaces, still running, new shell. Resume logic, first run, demo.
- [x] **M4.6** Size policy: watch, Fit to phone, minimum columns.
- [x] **M4.7** Command palette, workspace and host switchers.
- [x] **M4.8** Workspaces that span several hosts.
- [x] **M4.9** The terminal on wide windows: splits with dividers, floating panes, tab sidebar. Hinges and half-open foldables. Tried on an emulated tablet and foldable, also half open.

**Done when:** phone and desktop edit the same workspace at the same time without losing a tab, merges match goatty's test cases, only *Fit to phone* or typing resizes a desktop window in use, and every screen passes a look at all five sizes.

**State on 2026-12-22:** all of it holds, in `gm-cli/tests/workspaces.rs` (two clients on one real goattyd), in `DemoTest` and on an emulator with Android 16. The "desktop" in these tests is a second client of this core, not goatty itself, and no real phone has run it yet.

Decided while building:

- goattyd before 0.4.0 has no workspaces a phone can share. The app says that it needs an update instead of working halfway.
- Joining a workspace that is gone makes goattyd show the one used last. The app checks which one it got, and leaves it alone.
- The demo is a host inside the app, with its own small goattyd. Only debug builds offer it. Everything the app does with a host works there, without a network.
- `goatty://` links only lead to settings pages. Unknown ones say so.

### M5: Cellular, background, notifications (L)

- [x] **M5.1** Network changes, fast wake-up, background heartbeat.
- [ ] **M5.2** Foreground service, time limit (both done), Play test track with the `specialUse` explanation (needs the developer account).
- [x] **M5.3** Data saver, hidden panes, data use per host. Without U3.
- [x] **M5.4** Local notifications for agents and programs.
- [x] **M5.5** App lock, hidden previews, encrypted last screen.
- [ ] **M5.6** Battery and data measured over a normal day, on a phone.

**Done when:** all bad-network profiles pass, resume meets its budget, and a day of real cellular use shows no stuck connection.

**State on 2026-12-22:** the profiles (120 ms with loss, 1 Mbit/s, outages) pass in the tests and in the app. After an outage of 50 seconds it is back 7 seconds after the network. Resume was measured in M3 and is within its budget. **Open are the parts that need a phone:** M5.6 and with it the day of cellular use, fingerprints, what vendors' battery savers do, and Play.

### M6: Every way to connect (L)

- [x] **M6.1** U5 and U6 merged (goatty's pull request 673). Codes from a computer need a goatty release after 0.4.6-rc.2.
- [ ] **M6.2** Tailscale with route check, pairing by scan and by six digits. Works on a phone. Open: a real scan with the camera (the reader is tested with drawn pictures), and Tailscale really off on cellular.
- [x] **M6.3** Plain SSH tabs with jump hosts and a command on connect.
- [x] **M6.4** Several routes per host.
- [x] **M6.5** Import keys, `ssh_config`, `known_hosts`.
- [x] **M6.6** Updating goattyd over Tailscale (v19). When goattyd on the computer changes under an open connection and no longer fits, the host's page says so and offers the update.
- [x] **M6.7** Computers in the same network: found by themselves, paired by a short code, encrypted by goatty (goatty's pull request 674). Works on a phone, needs the same goatty release.

**Done when:** each route works from a clean install with only on-screen help, and the app refuses a tailnet address outside the tunnel.

### M7: Parity and Android 1.0 (XL)

- [ ] **M7.1** All client settings marked *same* or *adapted* in `features.md`. Open: files of the host (`links.remote_*`), `panes.focus_follows_mouse`, key bars per host.
- [x] **M7.2** Host settings: Shell, Prompt, History, Environment, Aliases, Expansions, Snippets. PowerShell and WSL are built, but no Windows host has seen them.
- [x] **M7.3** Plugins: browse, review, install, configure, update.
- [x] **M7.4** Snippets and custom commands from palette and key bar.
- [ ] **M7.5** Theme picker, editor, import. "Bring your look from a computer".
- [x] **M7.6** Shared shell config and trust review.
- [ ] **M7.7** Backup, troubleshooting, copyable report.
- [ ] **M7.8** U7 agreed. Compatibility tests in both repos.
- [ ] **M7.9** Security review by someone other than the author.
- [ ] **M7.10** Store page, help, Android 1.0.
- [x] **M7.11** Search over all settings, see section 14.
- [x] M7.12 (Added after initial planning): Support the same hotkeys as the desktop client, especially things like clearing the terminal, opening snippets and so on should all work the same, users expect that. 

**Done when:** `features.md` has no open item marked M7 or earlier for Android, and every budget is met on the reference phone.

### M8: iOS (XL)

Can start after M4 and run beside M5 to M7.

M8.1 to M8.7 are built, up to what Android has, and tested in simulators of an iPhone and an iPad: every screen, and real touches in the terminal. They get their ticks once somebody has used them on a device (`docs/ios-testing.md`). Several windows on an iPad aren't there yet, like on Android tablets.

- [ ] **M8.1** Metal terminal view with glyph atlas.
- [ ] **M8.2** `UITextInput`, marked text, hardware keyboard, key bar.
- [ ] **M8.3** Gestures, selection, menus.
- [ ] **M8.4** Keychain, Secure Enclave, Face ID.
- [ ] **M8.5** Start screen, workspaces, settings.
- [ ] **M8.6** Suspend and resume, clean detach.
- [ ] **M8.7** iPad: splits, several windows, keyboard and pointer.
- [ ] **M8.8** TestFlight, review, iOS 1.0.

**Done when:** the same checks as M3 to M6 pass on an iPhone and an iPad.

### M9: Push and extras (L)

- [ ] **M9.1** Encrypted push with relay (U10), UnifiedPush for F-Droid.
- [ ] **M9.2** Live Activity, widgets, quick settings tile, app shortcuts.
- [ ] **M9.3** Embedded Tailscale.
- [ ] **M9.4** Send a photo or file to a host, open a host's port in the browser.
- [ ] **M9.5** FIDO keys, port forwarding.
- [ ] **M9.6** F-Droid.

## 18. Risks

| Risk | Likelihood | Effect | Answer |
|---|---|---|---|
| goatty raises the minimum protocol version | Medium | Phones are locked out until the store update arrives | Versions are negotiated already. U7 before release, weekly build against `main` |
| goatty changes (U1–U5) are not wanted or slow | Medium | Forked crates | Small separate PRs, useful to the desktop too. You own both repos |
| Android IMEs misbehave | High | Bad typing, bad reviews | M0.5 early, recorded tests, composer as a way out |
| Play rejects `specialUse` | Medium | No long background connection | Early test track. goattyd keeps sessions, so the fallback is fast resume |
| Canvas too slow on cheap phones | Low to medium | Extra renderer work | M0.2 decides, same frame format |
| No Mac available | Certain for now | Bugs only a device shows are found late | Simulator tests with pictures in CI, testers with an iPhone (`docs/ios-testing.md`), an account before M8.8 |
| Scope grows like Haven's | High | Never polished | Non-goals in section 2, "done when" gates |
| rio-vt is pinned to one version and lags on fixes | Medium | Terminal bugs | Same risk as the desktop, fixed once for both |
| Lost trust through a key or host key bug | Low | Severe | Small `goatty-ssh`, fuzzing, outside review (M7.9) |

## 19. Decisions that are yours

The plan assumes the recommendation. None of them blocks M0.

- [x] **D1 Rust core instead of Kotlin.** Decided: yes.
- [ ] **D2 Protocol promise (U7).** Recommended: 6 months of client compatibility from the first store release.
- [x] **D3 Push relay.** Decided: left out for now. Everything else works without it.
- [x] **D4 iOS.** Decided: Android first. There is no Mac or Apple developer account yet, so iOS is built and tested in simulators on GitHub's Macs, and by others on their devices.
- [ ] **D5 Size on open.** Recommended: the phone watches while a desktop has control. The alternative copies the desktop and takes the size at once.
- [ ] **D6 Name and app id.** For example `goatty` with `dev.goatty.mobile`. Cannot be changed after the first store upload.

## 20. What was checked, and what wasn't

This section is the state before M0. What has been tried since is noted at the milestones in section 17 and the budgets in section 16.

**Checked on 2026-12-21**, with Rust 1.100.1, as type checks (`cargo check --lib`) in a scratch copy:

| | iOS (arm64) | Android (arm64) |
|---|---|---|
| `goatty-proto`, `client`, `config`, `net`, `plugin` | passes unchanged | passes unchanged |
| `goatty-term` | passes unchanged | fails: no `shm_open` / `shm_unlink`. Passes with both stubbed |
| `goatty-shell` (not needed by the app) | passes unchanged | fails: no `AT_EACCESS`. Passes with it defined |
| `russh` 0.66.2 with UniFFI 0.33.0 | passes | passes |

C and C++ parts were compiled with Zig against stand-in headers, not the Android NDK or the iOS SDK.

**Not checked:**

- Nothing had been linked, installed, run on a phone or measured at that point.
- The reference projects were read, not run. Notes on how they feel are yours.
- Whether Play accepts `specialUse` for this app.
- Reports about Gobley's release lag are second-hand.
- Ed25519 inside Android Keystore varies by device, so the default is P-256.

**Sources for platform rules:** [Android foreground service types](https://developer.android.com/develop/background-work/services/fgs/service-types), [service time limits](https://developer.android.com/develop/background-work/services/fgs/timeout), [Play service policy](https://support.google.com/googleplay/android-developer/answer/13392821), Apple engineers on [suspension and TCP](https://developer.apple.com/forums/thread/97824) and [TN2277](https://developer.apple.com/library/prerelease/mac/technotes/tn2277/_index.html).
