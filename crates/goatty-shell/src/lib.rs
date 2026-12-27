//! goatty's managed shell environment (Stage 3).
//!
//! A goatty session runs zsh with `ZDOTDIR` pointing at startup files
//! goatty generates, so the user gets autosuggestions, syntax highlighting,
//! fuzzy history search and completion (fzf), Starship and shell integration
//! without touching their dotfiles. The user's `.zshenv`/`.zprofile` still
//! run (and `.zshrc` on request, or what it sets up imported); the user's `ZDOTDIR` is restored once
//! startup is done.
//!
//! * [`aliases`]: the user's and the plugins' aliases, `goattyd alias …`,
//! * [`import`]: what the user's own shell sets up (PATH, variables,
//!   aliases from `.zshrc`/`.bashrc`), harvested in a separate process,
//! * [`launch`]: which shell a session runs, and its environment,
//! * [`everywhere`]: goatty's shell in every terminal, the opt-in line in
//!   the user's `.zshenv`,
//! * [`zsh`]: the startup files, rendered from the host settings,
//! * [`generation`]: build, validate, activate and roll back configurations,
//! * [`history`]: what each generation changed, names for them,
//! * [`builtins`]: the plugins that come with goatty (autosuggestions,
//!   syntax highlighting, Starship, fzf, fzf-tab),
//! * [`plugins`]: registries, install plans, installs, what goes into the shell,
//! * [`packages`]: where a plugin's package is found (system or goatty's copy),
//! * [`install`]: user-space installs of packages (no sudo),
//! * [`completions`]: zsh completion functions of goatty and goatty's tools,
//! * [`doctor`]: asks a real managed shell what it loaded,
//! * [`path_report`]: the shell's PATH and where each folder came from,
//! * [`service`]: host settings operations (goattyd's API, `goatty --local`),
//! * [`setup`]: diagnostics and installing the built-in tools, for the GUI,
//! * [`requirement`]: the shell goatty's features need (zsh, PowerShell 7.6+), when it's missing or old,
//! * [`sync`]: what bringing this computer's shell setup to another host takes,
//! * [`cli`]: the commands `goatty` and `goattyd` share (clap definitions),
//! * [`cmd`]: the `goattyd shell ...` commands.
//!
//! goatty writes under its own directories ([`dirs`]): no edits to
//! `~/.zshrc`, the global PATH or the login shell. The one exception is
//! opt-in: with the user's consent, [`everywhere`] adds one guarded line to
//! their `.zshenv` (and removes exactly that line when they turn it off).

pub mod agent_hooks;
pub mod agent_skills;
pub mod aliases;
pub mod builtins;
pub mod cli;
pub mod cmd;
pub mod completions;
pub mod dirs;
pub mod doctor;
pub mod editors;
pub mod everywhere;
pub mod expansion_cmd;
pub mod expansions;
pub mod fonts;
pub mod generation;
pub mod history;
pub mod import;
pub mod install;
pub mod launch;
pub mod packages;
pub mod path_edit;
pub mod path_report;
pub mod plugins;
pub mod powershell;
pub mod requirement;
pub mod service;
pub mod setup;
pub mod shared;
pub mod snippet_cmd;
pub mod snippets;
pub mod starship;
pub mod sync;
#[cfg(windows)]
pub(crate) mod winlink;
pub mod zsh;

pub use dirs::Dirs;
pub use launch::{Launch, Launcher};
pub use service::HostService;
