# Testing goatty on an iPhone or iPad

The app isn't in the App Store yet. There are two ways to put it on a device of your own. Both need iOS or iPadOS 17 or later and an Apple ID. A free one is enough.

With a free Apple ID an app runs for 7 days. After that, sign and install it again the same way: hosts, keys and settings stay. A paid developer account makes that a year.

## With the finished file

1. Download `goatty-ios` from the newest successful run of the [macOS workflow](https://github.com/goatty-dev/goatty/actions/workflows/macos.yml?query=branch%3Amain+is%3Asuccess) (you have to be logged in to GitHub) and unpack it. Inside is `goatty.ipa`.
2. Install [Sideloadly](https://sideloadly.io) on Windows or macOS, or [AltStore](https://altstore.io).
3. Connect the phone with a cable, open `goatty.ipa` in Sideloadly, enter your Apple ID and start.
4. On the phone, turn on **Settings, Privacy & Security, Developer Mode**. It appears after the first install and restarts the phone.
5. Allow the app under **Settings, General, VPN & Device Management**: tap your Apple ID, then **Trust**.

## With Xcode

Needs a Mac with Xcode 26, [Rust](https://rustup.rs) and [XcodeGen](https://github.com/yonaskolb/XcodeGen).

```sh
git clone https://github.com/goatty-dev/goatty
cd goatty/mobile
scripts/ios-setup.sh          # builds the core and makes ios/Goatty.xcodeproj, about 10 minutes
open ios/Goatty.xcodeproj
```

In Xcode, pick the target **Goatty**, then **Signing & Capabilities**, choose your team, and change the bundle identifier to one of your own if Xcode says it's taken. Then pick your phone at the top and run. For a build as fast as a release, use `scripts/ios-setup.sh mobile` and the **Release** configuration.

## What to try

**Look around first** on the start screen opens a demo that needs no computer. For your own computer, tap **Scan a code** or **Add a host**.

Nobody has held this app on a real device yet, so these are the parts to look at first:

- [ ] Typing: autocorrect, swipe, dictation, an emoji, a language with composed text such as Japanese, holding Backspace
- [ ] The key bar: Ctrl held while typing, repeating arrows, a long press for more, swiping it up
- [ ] Scrolling: by hand, with a fling, at the top and the bottom, in `less` and `vim`
- [ ] Selecting text: the handles, the loupe, Copy, dragging to the edge
- [ ] Pinch to change the text size, swiping between tabs and panes
- [ ] A code from the computer with the camera: **Pair a phone** in goatty's settings under Network, and `goattyd net pair --qr` in a dark terminal and a light one
- [ ] A key in the Secure Enclave ("Set up a key for me"), Face ID, the app lock
- [ ] The question about the local network, and computers found nearby
- [ ] Leaving the app for a minute and an hour, then coming back: the last screen is there at once and the shell goes on
- [ ] From Wi-Fi to cellular while something runs
- [ ] Notifications from an agent, in the app and shortly after leaving it
- [ ] VoiceOver, larger text and Reduce Motion
- [ ] iPad: rotating, a window next to another app, a keyboard with goatty's shortcuts, a trackpad
- [ ] Warmth and battery after an hour of use

**Settings, Troubleshooting, Show drawing times** puts frame times over the terminal. A screen recording with that on is the best report of anything that stutters.
