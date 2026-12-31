---
paths:
  - "mobile/**"
  - "crates/goatty-mobile-core/**"
  - "crates/goatty-mobile-ffi/**"
  - "crates/goatty-plain/**"
  - "crates/goatty-ssh/**"
  - "crates/gm-cli/**"
---
# Mobile apps

Building, testing and the rules for the UI: `mobile/docs/development.md`.

- Logic both apps need belongs in `goatty-mobile-core`, logic the desktop needs too in a shared crate. The UIs contain none.
- Every goattyd's Main has the same `WorkspaceUid::MAIN`. Inside the app use `Catalog::uid_on`/`canonical`, and `wire_uid` for what goattyd is told or says (`docs/workspaces.md`).
- After a pairing go to `NextSteps`, not to the host's page, and draw a host's icon with `HostView.icon()`: the host keeps it for every goatty (`docs/pairing.md`).
- No code from GPL or AGPL projects. After a change to the dependencies, run `mobile/scripts/licenses.py`.
- The display list (`render.rs`) is read by hand in Kotlin and Swift: raise `LAYOUT_VERSION` with every change.
- The end-to-end tests only use the container of `mobile/testhost`, never the user's goattyd.
- Release builds use the `mobile` profile, debug builds of the apps `phone`.
