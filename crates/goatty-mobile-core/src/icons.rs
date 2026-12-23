//! Who runs in a pane, as an icon: a coding agent's logo, or a Nerd Font glyph
//! for known tools (the terminal font has them). The table is goatty's own
//! (`goatty-app/src/workspace/icons.rs`).

use crate::agent::Agent;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ProgramIcon {
    Agent {
        agent: Agent,
    },
    /// A program that says what it's doing, but isn't one of the known agents.
    Bot,
    /// `ansi`: a color of the theme; else the text's.
    Glyph {
        glyph: String,
        ansi: Option<u8>,
    },
    /// Nothing special.
    Terminal,
}

/// Icon colors come from the theme, so icons fit every palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconColor {
    Text,
    Ansi(u8),
}

// Nerd Fonts v3 code points (names as in its `glyphnames.json`).
const TERMINAL: char = '\u{e795}'; // nf-dev-terminal
const VIM: char = '\u{e62b}'; // nf-custom-vim
const NEOVIM: char = '\u{f36f}'; // nf-linux-neovim
const EMACS: char = '\u{e632}'; // nf-custom-emacs
const PENCIL: char = '\u{f040}'; // nf-fa-pencil
const GIT: char = '\u{e702}'; // nf-dev-git
const GITHUB: char = '\u{f09b}'; // nf-fa-github
const DOCKER: char = '\u{f308}'; // nf-linux-docker
const KUBERNETES: char = '\u{f10fe}'; // nf-md-kubernetes
const PYTHON: char = '\u{e73c}'; // nf-dev-python
const NODE: char = '\u{e718}'; // nf-dev-nodejs_small
const NPM: char = '\u{e71e}'; // nf-dev-npm
const RUST: char = '\u{e7a8}'; // nf-dev-rust
const GO: char = '\u{e627}'; // nf-seti-go
const RUBY: char = '\u{e739}'; // nf-dev-ruby
const JAVA: char = '\u{e738}'; // nf-dev-java
const LUA: char = '\u{e620}'; // nf-seti-lua
const DATABASE: char = '\u{f1c0}'; // nf-fa-database
const SERVER: char = '\u{f233}'; // nf-fa-server
const CHART: char = '\u{f080}'; // nf-fa-bar_chart
const BOOK: char = '\u{f02d}'; // nf-fa-book
const FOLDER: char = '\u{f07c}'; // nf-fa-folder_open
const SEARCH: char = '\u{f002}'; // nf-fa-search
const GLOBE: char = '\u{f0ac}'; // nf-fa-globe
const COGS: char = '\u{f085}'; // nf-fa-cogs
const COLUMNS: char = '\u{f0db}'; // nf-fa-columns
const SHIELD: char = '\u{f132}'; // nf-fa-shield
const CLOCK: char = '\u{f017}'; // nf-fa-clock_o
const ROBOT: char = '\u{f06a9}'; // nf-md-robot

/// Shells: the tab is "at the prompt".
pub fn is_shell(name: &str) -> bool {
    const SHELLS: &[&str] =
        &["zsh", "bash", "fish", "sh", "dash", "ksh", "tcsh", "csh", "nu", "elvish", "xonsh", "pwsh", "powershell", "cmd", "ion"];
    SHELLS.contains(&name)
}

/// The icon for a program, if goatty knows it. Interpreter versions
/// (`python3.12`, `node22`) count as the interpreter.
fn glyph_for(process: &str) -> Option<(char, IconColor)> {
    use IconColor::{Ansi, Text};
    let name = process.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let (glyph, color) = match name {
        _ if is_shell(process) || is_shell(name) => (TERMINAL, Text),
        "vim" | "vi" | "gvim" | "vimdiff" => (VIM, Ansi(2)),
        "nvim" => (NEOVIM, Ansi(2)),
        "emacs" | "emacsclient" => (EMACS, Ansi(5)),
        "nano" | "micro" | "hx" | "helix" | "kak" | "ed" => (PENCIL, Ansi(6)),
        "git" | "lazygit" | "tig" | "gitui" => (GIT, Ansi(1)),
        "gh" => (GITHUB, Text),
        "docker" | "docker-compose" | "podman" | "lazydocker" | "ctop" => (DOCKER, Ansi(4)),
        "kubectl" | "k9s" | "helm" | "minikube" | "kind" => (KUBERNETES, Ansi(4)),
        "python" | "ipython" | "pip" | "uv" | "uvx" | "poetry" | "pytest" => (PYTHON, Ansi(3)),
        "node" | "deno" | "bun" | "yarn" | "tsx" | "ts-node" => (NODE, Ansi(2)),
        "npm" | "npx" | "pnpm" => (NPM, Ansi(1)),
        "cargo" | "rustc" | "rustup" | "rust-analyzer" | "bacon" => (RUST, Ansi(3)),
        "go" | "gopls" => (GO, Ansi(6)),
        "ruby" | "irb" | "bundle" | "rails" | "gem" => (RUBY, Ansi(1)),
        "java" | "javac" | "gradle" | "mvn" | "kotlin" | "sbt" => (JAVA, Ansi(1)),
        "lua" | "luajit" => (LUA, Ansi(4)),
        "psql" | "mysql" | "mariadb" | "sqlite" | "redis-cli" | "mongosh" | "pgcli" | "litecli" => (DATABASE, Ansi(5)),
        "ssh" | "mosh" | "mosh-client" | "et" | "telnet" | "sftp" => (SERVER, Ansi(5)),
        "htop" | "btop" | "top" | "atop" | "glances" | "nvtop" | "bottom" | "btm" => (CHART, Ansi(2)),
        "man" | "less" | "more" | "most" | "bat" | "glow" => (BOOK, Ansi(3)),
        "yazi" | "ranger" | "lf" | "nnn" | "mc" | "broot" | "vifm" => (FOLDER, Ansi(3)),
        "fzf" | "sk" | "rg" | "grep" | "fd" | "find" | "atuin" => (SEARCH, Ansi(6)),
        "curl" | "wget" | "http" | "xh" | "ping" | "mtr" | "aria2c" => (GLOBE, Ansi(4)),
        "make" | "cmake" | "ninja" | "just" | "meson" | "bazel" => (COGS, Text),
        "tmux" | "zellij" | "screen" => (COLUMNS, Ansi(2)),
        "sudo" | "doas" | "su" | "run0" => (SHIELD, Ansi(1)),
        "watch" | "sleep" => (CLOCK, Text),
        "ollama" | "llama-cli" | "llama-server" => (ROBOT, Ansi(3)),
        _ => return None,
    };
    Some((glyph, color))
}

/// The icon for the program in the foreground.
pub fn icon_for(process: &str) -> ProgramIcon {
    match glyph_for(process) {
        Some((TERMINAL, _)) | None => ProgramIcon::Terminal,
        Some((glyph, color)) => ProgramIcon::Glyph {
            glyph: glyph.into(),
            ansi: match color {
                IconColor::Text => None,
                IconColor::Ansi(n) => Some(n),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_programs() {
        let glyph = |p: &str| match icon_for(p) {
            ProgramIcon::Glyph { glyph, .. } => glyph.chars().next(),
            _ => None,
        };
        assert_eq!(glyph("nvim"), Some(NEOVIM));
        assert_eq!(glyph("python3.12"), Some(PYTHON));
        assert_eq!(glyph("node22"), Some(NODE));
        assert_eq!(icon_for("zsh"), ProgramIcon::Terminal);
        assert_eq!(icon_for("some-random-tool"), ProgramIcon::Terminal);
        assert!(is_shell("bash") && !is_shell("vim"));
    }
}
