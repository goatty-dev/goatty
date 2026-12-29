// @ts-check
import sitemap from "@astrojs/sitemap";
import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import starlightLlmsTxt from "starlight-llms-txt";

// Update this URL once your Cloudflare Workers subdomain or custom domain is finalized.
const site = process.env.SITE_URL ?? "https://goatty.leon-goett.workers.dev";
const ogImage = new URL("/og.png", site).href;

export default defineConfig({
  site,
  output: "static",
  trailingSlash: "never",
  redirects: {
    "/docs": "/docs/getting-started",
  },
  integrations: [
    starlight({
      title: "goatty",
      description:
        "Documentation for goatty — the GPU-rendered terminal for Linux, macOS, and Windows with a managed shell, visual GPUI settings, and persistent daemon sessions.",
      disable404Route: true,
      credits: false,
      favicon: "/favicon.svg",
      social: [
        {
          icon: "github",
          label: "GitHub",
          href: "https://github.com/goatty-dev/goatty",
        },
      ],
      head: [
        {
          tag: "meta",
          attrs: { name: "theme-color", content: "#080809" },
        },
        {
          tag: "meta",
          attrs: {
            name: "robots",
            content:
              "index, follow, max-image-preview:large, max-snippet:-1, max-video-preview:-1",
          },
        },
        { tag: "meta", attrs: { property: "og:image", content: ogImage } },
        { tag: "meta", attrs: { property: "og:image:width", content: "1200" } },
        { tag: "meta", attrs: { property: "og:image:height", content: "630" } },
        { tag: "meta", attrs: { name: "twitter:image", content: ogImage } },
        {
          tag: "link",
          attrs: {
            rel: "alternate",
            type: "text/plain",
            title: "LLM-friendly docs",
            href: "/llms.txt",
          },
        },
        {
          tag: "link",
          attrs: { rel: "preconnect", href: "https://fonts.googleapis.com" },
        },
        {
          tag: "link",
          attrs: {
            rel: "preconnect",
            href: "https://fonts.gstatic.com",
            crossorigin: true,
          },
        },
        {
          tag: "link",
          attrs: {
            rel: "stylesheet",
            href: "https://fonts.googleapis.com/css2?family=Epilogue:wght@400;500;600;700&family=JetBrains+Mono:wght@400;500&family=Silkscreen:wght@400&display=swap",
          },
        },
      ],
      plugins: [
        // Generates /llms.txt, /llms-full.txt and /llms-small.txt from the docs
        // so AI assistants can read them as plain Markdown.
        starlightLlmsTxt({
          projectName: "goatty",
          description:
            "goatty is a fast, batteries-included GPU-rendered terminal for Linux, macOS, and Windows, with Android and iOS companion apps. It ships a managed shell (autosuggestions, syntax highlighting, fuzzy search and a prompt work from the first command), a visual settings GUI instead of config files, tabs/panes/workspaces, remote hosts over the local network, Tailscale, SSH and WSL, plugins, and a daemon (goattyd) that keeps sessions running after the window closes.",
          details: [
            "- Install on Linux or macOS: `curl -fsSL " +
              new URL("/install.sh", site).href +
              " | sh` (no root needed).",
            "- Install on Windows (PowerShell): `irm " +
              new URL("/install.ps1", site).href +
              " | iex`.",
            "- Also available via Homebrew (`brew install --cask goatty-dev/tap/goatty`), the AUR (`goatty-bin`), and .deb/.rpm/.dmg packages on GitHub Releases.",
            "- Source code: https://github.com/goatty-dev/goatty (MIT OR Apache-2.0).",
          ].join("\n"),
          optionalLinks: [
            {
              label: "Technical docs",
              url: "https://github.com/goatty-dev/goatty/tree/main/docs",
              description: "architecture and internals in the goatty repo",
            },
            {
              label: "Changelog",
              url: new URL("/changelog", site).href,
              description: "what changed in each release",
            },
            {
              label: "Releases",
              url: "https://github.com/goatty-dev/goatty/releases",
              description: "downloads and release notes",
            },
          ],
          customSets: [
            {
              label: "Using goatty",
              paths: ["docs/using/**"],
              description:
                "tabs, panes, workspaces, sessions, coding agents, managed shell, snippets, remote hosts and mobile apps",
            },
            {
              label: "Customize",
              paths: ["docs/customize/**"],
              description: "settings, profiles, sync and plugins",
            },
            {
              label: "Reference",
              paths: ["docs/reference/**"],
              description:
                "keyboard shortcuts, command line, goatty:// links and troubleshooting",
            },
          ],
          promote: ["docs/getting-started*"],
          customSelectors: {
            // Heading anchor links and the install tab buttons add noise to
            // plain text; each install panel carries a hidden .panel-label.
            all: [
              ".sl-anchor-link",
              ".os-tablist-wrap",
              ".linux-methods-header",
            ],
          },
        }),
      ],
      customCss: ["./src/styles/starlight.css"],
      components: {
        SiteTitle: "./src/components/docs/DocsSiteTitle.astro",
        ThemeProvider: "./src/components/docs/DocsThemeProvider.astro",
        ThemeSelect: "./src/components/docs/EmptyThemeSelect.astro",
        PageTitle: "./src/components/docs/DocsPageTitle.astro",
      },
      expressiveCode: {
        themes: ["vesper"],
        styleOverrides: {
          borderRadius: "6px",
          borderColor: "#202026",
          codeBackground: "#0f0f12",
          codeFontFamily:
            '"JetBrains Mono", ui-monospace, SFMono-Regular, monospace',
          uiFontFamily: '"Epilogue", system-ui, -apple-system, sans-serif',
          frames: {
            frameBoxShadowCssValue: "none",
            editorBackground: "#0f0f12",
            editorTabBarBackground: "#0a0a0d",
            editorTabBarBorderBottomColor: "#202026",
            editorActiveTabBackground: "#0f0f12",
            editorActiveTabBorderColor: "#202026",
            editorActiveTabIndicatorTopColor: "#ff5a00",
            terminalBackground: "#0f0f12",
            terminalTitlebarBackground: "#0a0a0d",
            terminalTitlebarBorderBottomColor: "#202026",
            inlineButtonBackground: "#141418",
            inlineButtonBorder: "#32323c",
          },
        },
      },
      sidebar: [
        {
          label: "Getting Started",
          items: [
            {
              label: "Quickstart & Install",
              slug: "docs/getting-started",
            },
          ],
        },
        {
          label: "Using goatty",
          items: [
            { label: "Terminal basics", slug: "docs/using/terminal" },
            {
              label: "Tabs, panes & workspaces",
              slug: "docs/using/tabs-workspaces",
            },
            { label: "Sessions & resuming", slug: "docs/using/sessions" },
            { label: "Coding agents", slug: "docs/using/coding-agents" },
            { label: "Managed shell", slug: "docs/using/managed-zsh" },
            { label: "Snippets & commands", slug: "docs/using/snippets" },
            { label: "Remote hosts", slug: "docs/using/remote-hosts" },
            { label: "Mobile apps", slug: "docs/using/mobile" },
          ],
        },
        {
          label: "Customize",
          items: [
            { label: "Settings & profiles", slug: "docs/customize/settings" },
            { label: "Sync across hosts", slug: "docs/customize/sync" },
            { label: "Plugins", slug: "docs/customize/plugins" },
            { label: "Plugin gallery", link: "/plugins" },
          ],
        },
        {
          label: "Reference",
          items: [
            { label: "Keyboard shortcuts", slug: "docs/reference/shortcuts" },
            { label: "Command line", slug: "docs/reference/cli" },
            { label: "goatty:// links", slug: "docs/reference/links" },
            {
              label: "Troubleshooting",
              slug: "docs/reference/troubleshooting",
            },
          ],
        },
        {
          label: "Go deeper",
          items: [
            { label: "Changelog", link: "/changelog" },
            {
              label: "Technical docs",
              link: "https://github.com/goatty-dev/goatty/tree/main/docs",
              attrs: { target: "_blank", rel: "noopener" },
            },
            {
              label: "Plugin template",
              link: "https://github.com/goatty-dev/goatty-plugin-template",
              attrs: { target: "_blank", rel: "noopener" },
            },
            {
              label: "Plugin registry",
              link: "https://github.com/goatty-dev/goatty-registry",
              attrs: { target: "_blank", rel: "noopener" },
            },
          ],
        },
      ],
    }),
    sitemap(),
  ],
  server: {
    port: 4815,
    host: false,
  },
  vite: {
    server: {
      port: 4815,
      strictPort: true,
    },
    preview: {
      port: 4816,
      strictPort: true,
    },
  },
});
