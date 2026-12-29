---
paths:
  - "website/**"
---
# Website

Astro + Starlight, on Cloudflare Workers. Needs `bun`. In `website/`: `bun install`, `bun run dev`, and `bun run ci:check` for what CI checks (or `just website-dev`, `just website-check`).

- The guides (`src/content/docs/docs/`) are for users; how goatty works inside belongs in the root `docs/`. Read the code or run the CLI for commands, keys, defaults and setting names, never write them from memory.
- Stable releases deploy the site (`docs/releasing.md`), so guides describe `main` and need no "coming soon" or "since" notes.
- A new guide also goes in the sidebar in `astro.config.mjs`.
- `src/content/changelog/` has one file per stable release, started by `just bump` (`docs/releasing.md`). Don't add entries for unreleased changes.
- The plugin gallery comes from goatty-registry at build time. Change a plugin's texts and examples there.
- `/install.sh` and `/install.ps1` are in every README and blog post: never break these redirects.
