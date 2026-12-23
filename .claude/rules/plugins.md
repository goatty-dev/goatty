---
paths:
  - "crates/goatty-plugin/**"
  - "crates/goatty-shell/src/plugins/**"
  - "crates/goatty-shell/plugins/**"
---
# Plugins

Format and trust model: `docs/plugins.md`.

- Plugins are data, and they are checked twice:
  - Permissions are derived from the manifest, never declared by the plugin itself.
  - Installs carry the plan digest the user approved.
  - Everything that gets sourced is re-checked against the lock.
- Quote all generated shell code with `goatty_plugin::zsh::quote`. The only code a plugin runs is its reviewed `zsh.init`.
- A new pin must be a release at least 2 weeks old, with its sha256 matched against upstream's digest.
- Snippets (`[[snippet]]`, docs/snippets.md): every `{input}` becomes one quoted word (`snippets::render`); a placeholder inside quotes is a validation error. Sources run the host's own definition (a client sends only ids), argv-only for plugins (`sh` is for the user's own snippets), with a timeout and an output cap. Expansions reach zsh only as quoted data (`snippets::render_table`).
- Scripts (`[[script]]`) are programs: `binaries`, copied into the generation's `bin/` from lock-checked files, never parsed as shell code. Personal plugins travel in the shared config as text bundles (`personal/<id>`, `goatty_plugin::personal::Bundle`: no packages, ≤ 48 KiB); a host that follows the shared config installs and updates them without asking, since only entries from devices it trusts count, and never replaces a plugin it got from a folder or a registry. On a host that follows the shared config, a personal plugin is shared by default: the GUI with "Applies to" on all synced hosts, and the CLI's `create`/`reload`/`install --path` unless `--host`, or unless the shared config holds a removal marker for it. Hints to run `goattyd plugin install <id>` go through `plugins::explain_missing`, so they only appear when something on that host offers the plugin.
- To add a manifest field: add it to `manifest.rs` (with validation, and permissions if it can run code), render it in `zsh.rs`, and document it in `docs/plugins.md` and in the template repo.
- Related repos:
  - `../goatty-registry` (https://github.com/goatty-dev/goatty-registry) is the official registry. Its index is signed offline with the key in `~/.local/share/goatty-registry-keys/`. Never commit that key or put it in CI.
  - `../goatty-plugin-template` (https://github.com/goatty-dev/goatty-plugin-template) is the template for plugin authors.
