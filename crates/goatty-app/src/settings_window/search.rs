//! "Search settings" in the sidebar: an index of every setting (its row
//! label, section and extra words), plus the pages and the shortcut
//! actions. Opening a result shows its page, scrolls to the row and
//! highlights it ([`super::kit::set_focus_row`]).
//!
//! Keep `label` identical to the row's label on the page, or the jump
//! lands on the page without a highlight.

use std::time::Instant;

use goatty_config::keys::ACTIONS;
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, px};

use super::kit::{self, card, row, section};
use super::{Page, SettingsWindow};
use crate::ui::icons::Icon;
use crate::ui::style::Ui;

/// Which host OS shows this setting in search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    All,
    Unix,
    Windows,
}

pub struct Entry {
    pub page: Page,
    /// The row's label.
    pub label: &'static str,
    pub section: &'static str,
    /// Other words people search for.
    pub keywords: &'static str,
    /// The settings the row edits (dotted paths in `settings.json` or
    /// `host.json`, by the page): problems with them and `GOATTY_*`
    /// overrides of them show on the row.
    pub keys: &'static [&'static str],
    pub platform: Platform,
}

const fn e(page: Page, section: &'static str, label: &'static str, keywords: &'static str) -> Entry {
    Entry { page, label, section, keywords, keys: &[], platform: Platform::All }
}

impl Entry {
    const fn keys(mut self, keys: &'static [&'static str]) -> Self {
        self.keys = keys;
        self
    }

    const fn unix(mut self) -> Self {
        self.platform = Platform::Unix;
        self
    }

    const fn windows(mut self) -> Self {
        self.platform = Platform::Windows;
        self
    }

    pub const fn matches_platform(&self, windows: bool) -> bool {
        match self.platform {
            Platform::All => true,
            Platform::Unix => !windows,
            Platform::Windows => windows,
        }
    }
}

/// The row on a page that edits `key` (or a setting inside it) on the given
/// host platform, if there is one.
pub fn entry_for_platform(host: bool, key: &str, windows: bool) -> Option<&'static Entry> {
    let issue = goatty_config::Issue::new(key, "");
    INDEX.iter().find(|e| e.page.is_host() == host && e.matches_platform(windows) && e.keys.iter().any(|k| issue.concerns(k)))
}

/// The row on `page` that edits `key` (matched case-insensitively) for the
/// given host platform, if there is one.
pub fn entry_for_page_for(page: Page, key: &str, windows: bool) -> Option<&'static Entry> {
    let norm = key.to_ascii_lowercase();
    let issue = goatty_config::Issue::new(&norm, "");
    INDEX
        .iter()
        .find(|e| e.page == page && e.matches_platform(windows) && e.keys.iter().any(|k| issue.concerns(k)))
        .or_else(|| INDEX.iter().find(|e| e.page == page && e.keys.iter().any(|k| issue.concerns(k))))
}

/// The row on any page that edits `key` (matched case-insensitively) for the
/// given host platform, if there is one.
pub fn entry_for_key_for(key: &str, windows: bool) -> Option<&'static Entry> {
    let norm = key.to_ascii_lowercase();
    let issue = goatty_config::Issue::new(&norm, "");
    INDEX
        .iter()
        .find(|e| e.matches_platform(windows) && e.keys.iter().any(|k| issue.concerns(k)))
        .or_else(|| INDEX.iter().find(|e| e.keys.iter().any(|k| issue.concerns(k))))
}

/// The row on a page that edits `key` (or a setting inside it), if there is one.
#[cfg(test)]
pub fn entry_for(host: bool, key: &str) -> Option<&'static Entry> {
    entry_for_platform(host, key, cfg!(windows))
}

/// The row on `page` that edits `key` (matched case-insensitively), if there is one.
#[cfg(test)]
pub fn entry_for_page(page: Page, key: &str) -> Option<&'static Entry> {
    entry_for_page_for(page, key, cfg!(windows))
}

/// The row on any page that edits `key` (matched case-insensitively), if there is one.
#[cfg(test)]
pub fn entry_for_key(key: &str) -> Option<&'static Entry> {
    entry_for_key_for(key, cfg!(windows))
}

pub const INDEX: &[Entry] = &[
    e(Page::Appearance, "Theme", "Follow the system", "theme light dark mode color scheme").keys(&[
        "theme.follow_system",
        "theme.name",
        "theme.light",
        "theme.dark",
    ]),
    e(Page::Appearance, "Theme", "Customize colors", "palette color editor ansi background foreground cursor accent primary")
        .keys(&["theme.overrides"]),
    e(Page::Appearance, "Text", "Font", "family typeface monospace nerd").keys(&["font.family", "font.fallbacks"]),
    e(Page::Appearance, "Text", "Interface font", "ui gui window tabs settings dialog proportional sans")
        .keys(&["font.ui_family", "font.ui_fallbacks"]),
    e(Page::Appearance, "Text", "Size", "font size zoom bigger smaller").keys(&["font.size"]),
    e(Page::Appearance, "Text", "Line height", "spacing leading").keys(&["font.line_height"]),
    e(Page::Appearance, "Text", "Ligatures", "renderer shaping").keys(&["terminal.renderer"]),
    e(Page::Appearance, "Text", "Bold text in bright colors", "bold bright xterm").keys(&["theme.bold_is_bright"]),
    e(Page::Appearance, "Cursor", "Shape", "cursor block bar beam underline caret").keys(&["terminal.cursor_shape"]),
    e(Page::Appearance, "Cursor", "Blinking", "cursor blink").keys(&["terminal.cursor_blink"]),
    e(Page::Appearance, "Window", "Title bar", "titlebar decorations csd window buttons close minimize maximize tabs gnome")
        .keys(&["window.title_bar"]),
    e(Page::Appearance, "Window", "Padding", "margin spacing border inset").keys(&["terminal.padding"]),
    e(Page::Appearance, "Window", "Corner roundness", "border radius rounded corners square boxy sharp").keys(&["window.roundness"]),
    e(Page::Appearance, "Window", "Background opacity", "transparency transparent alpha see through").keys(&["terminal.opacity"]),
    e(Page::Appearance, "Window", "Blur behind the window", "blur frosted glass").keys(&["terminal.blur"]),
    e(
        Page::Appearance,
        "Window",
        "Tabs and title bar see-through too",
        "transparent translucent opacity blur chrome sidebar tab bar whole window",
    )
    .keys(&["terminal.translucent_chrome"]),
    e(Page::Terminal, "Links", "Open links", "url hyperlink click osc 8").keys(&["links.open_on"]),
    e(Page::Terminal, "Links", "Open files with", "editor file opener path vscode").keys(&["links.file_opener"]),
    e(Page::Terminal, "Links", "Remote files", "ssh remote file fetch download read-only copy").keys(&["links.remote_files"]),
    e(Page::Terminal, "Links", "Open remote files with", "ssh remote editor opener vscode zed neovim").keys(&["links.remote_file_opener"]),
    e(Page::Terminal, "Links", "Max remote file download", "remote file size limit megabytes mib fetch")
        .keys(&["links.remote_max_size_mb"]),
    e(Page::Terminal, "Selection", "Copy when you select", "auto copy on select clipboard toast").keys(&["selection.auto_copy"]),
    e(Page::Terminal, "Selection", "Unselect after copying", "auto copy clear deselect highlight keep selection")
        .keys(&["selection.clear_after_copy"]),
    // The row exists only where there's a primary selection.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    e(Page::Terminal, "Selection", "Middle click pastes what you select", "primary selection middle click paste")
        .keys(&["selection.primary"]),
    e(Page::Terminal, "Clipboard", "When a program copies", "osc 52 osc52 copy clipboard remote ssh wl-copy xclip pbcopy toast")
        .keys(&["clipboard.programs"]),
    e(Page::Terminal, "Mouse", "Right click", "context menu mouse button paste copy vim tmux shift").keys(&["mouse.right_click"]),
    e(Page::Terminal, "Mouse", "Wheel scrolls", "scroll speed wheel lines notch mouse scrolling fast slow").keys(&["mouse.scroll_lines"]),
    e(Page::Terminal, "Pasting", "Middle click pastes", "middle mouse button paste").keys(&["paste.middle_click"]),
    e(Page::Terminal, "Pasting", "Ask before pasting", "paste confirm protection bracketed multiline").keys(&["paste.confirm"]),
    // The row exists only on macOS.
    #[cfg(target_os = "macos")]
    e(Page::Terminal, "Keyboard", "Use Option as Meta", "option alt meta esc word mac keyboard").keys(&["keyboard.option_as_meta"]),
    e(Page::Terminal, "Keyboard", "Ctrl+Backspace", "ctrl backspace delete word kill backward bash ssh").keys(&["keyboard.ctrl_backspace"]),
    e(Page::Terminal, "Keyboard", "Ctrl+Delete", "ctrl delete del word kill forward bash ssh").keys(&["keyboard.ctrl_delete"]),
    e(
        Page::Workspace,
        "Startup",
        "When goatty starts",
        "restore reattach session launch open windows hosts remote reconnect workspace workspaces",
    )
    .keys(&["workspace.on_launch"]),
    e(Page::Workspace, "Tabs", "Style", "tab style modern compact vertical sidebar side arc zen").keys(&["tabs.style"]),
    e(Page::Workspace, "Tabs", "Show the tab bar", "hide tabs").keys(&["tabs.show"]),
    e(Page::Workspace, "Tabs", "Sidebar width", "vertical tabs side panel size resize wide narrow").keys(&["tabs.sidebar_width"]),
    e(Page::Workspace, "Tabs", "Fold the sidebar to icons", "vertical tabs collapse rail compact hide").keys(&["tabs.sidebar_collapsed"]),
    e(Page::Workspace, "Tabs", "Switch tabs with the mouse wheel", "scroll wheel tab change next previous")
        .keys(&["tabs.scroll_to_switch"]),
    e(Page::Workspace, "Tabs", "Program icons", "nerd font icon tab logo coding agent claude codex").keys(&["tabs.icons"]),
    e(Page::Workspace, "Tabs", "Mark tabs that ring the bell", "bell alert notify background attention").keys(&["tabs.mark_bell"]),
    e(Page::Workspace, "Tabs", "Mark tabs with activity", "activity output command finished done notify background osc 133")
        .keys(&["tabs.mark_activity"]),
    e(Page::Workspace, "Panes", "Fade inactive panes", "dim split focus").keys(&["panes.dim_inactive"]),
    e(Page::Workspace, "Panes", "Floating pane width", "floating popup overlay size width resize zellij").keys(&["panes.floating_width"]),
    e(Page::Workspace, "Panes", "Floating pane height", "floating popup overlay size height resize zellij")
        .keys(&["panes.floating_height"]),
    e(Page::Workspace, "Panes", "Ask before closing a running program", "confirm close quit").keys(&["panes.confirm_close"]),
    e(Page::Workspace, "Notifications", "Notifications in goatty", "notify toast alert agent claude codex in-app message")
        .keys(&["notifications.in_app"]),
    e(Page::Workspace, "Notifications", "Desktop notifications", "notify system os notification center alert agent")
        .keys(&["notifications.system"]),
    e(Page::Workspace, "Notifications", "A coding agent waits for you", "agent claude codex opencode permission question blocked osc 7501")
        .keys(&["notifications.agent_waiting"]),
    e(Page::Workspace, "Notifications", "A coding agent finishes", "agent claude codex done finished failed error osc 7501")
        .keys(&["notifications.agent_done"]),
    e(Page::Workspace, "Notifications", "A program asks to notify you", "osc 9 osc 777 notify-send program notification")
        .keys(&["notifications.programs"]),
    // Entries goatty dropped from `ssh.hosts` show in a banner over the list.
    e(Page::Hosts, "Your hosts", "Your hosts", "ssh add host list user server color tab group").keys(&["ssh.hosts", "tabs.host_colors"]),
    e(Page::Hosts, "Connecting", "Open hosts in", "ssh window tab remote").keys(&["ssh.open_in"]),
    e(Page::Hosts, "Connecting", "Show typing before the host echoes it", "local echo prediction latency lag slow mosh remote")
        .keys(&["ssh.local_echo"]),
    e(
        Page::Hosts,
        "Shared shell config",
        "Shared shell config",
        "sync copy mirror plugins aliases prompt remote same everywhere follow member override trust device",
    ),
    e(Page::Hosts, "From ~/.ssh/config", "List these hosts too", "ssh config discover").keys(&["ssh.discover"]),
    e(Page::Network, "Tailscale", "Tailscale", "tailscale tailnet status installed connected logged in sign in"),
    e(Page::Network, "Your computers", "Your computers", "tailscale tailnet connect paired hosts peers forget remote without ssh"),
    e(
        Page::Network,
        "Add a computer",
        "Pair with a code or Tailscale name",
        "tailscale tailnet pair pairing code token goatty-pair host ip port add headless vps server goattyd net pair",
    ),
    e(Page::Network, "Add a computer", "Pair a server over SSH", "tailscale tailnet pair ssh server vps one click"),
    e(
        Page::Network,
        "Share this computer",
        "Allow connections over Tailscale",
        "tailscale tailnet serve share available remote reach without ssh",
    ),
    e(Page::Network, "Share this computer", "Pair a new device", "pair pairing code allow tailscale tailnet trust"),
    e(Page::Network, "Share this computer", "Port", "tailscale tailnet serve port"),
    e(
        Page::Network,
        "Devices allowed on this computer",
        "Devices allowed on this computer",
        "paired devices revoke remove trust tailscale tailnet",
    ),
    e(Page::Network, "Discovery", "Find computers on your tailnet", "tailscale tailnet discover peers switcher")
        .keys(&["tailnet.discover"]),
    e(Page::Network, "Discovery", "Include tagged and shared computers", "tailscale tailnet tagged shared devices vps server other users")
        .keys(&["tailnet.all_devices"]),
    e(Page::Plugins, "Updates", "Tell me about plugin updates", "plugin update notify notification new version")
        .keys(&["plugins.notify_updates"]),
    e(Page::Shortcuts, "Custom", "Custom commands", "custom command shortcut lazygit split tab send keys").keys(&["commands.custom"]),
    e(Page::Shortcuts, "Plugins", "Plugin command placement", "open in split tab current pane plugin command").keys(&["commands.open_in"]),
    e(Page::Shell, "", "goatty's managed zsh", "zsh managed dotfiles").keys(&["shell.managed"]).unix(),
    e(Page::Shell, "", "goatty's managed PowerShell", "powershell pwsh managed profile").keys(&["shell.managed"]).windows(),
    e(
        Page::Shell,
        "",
        super::everywhere::LABEL,
        "every terminal everywhere vscode ide editor tmux ssh zshenv profile hook other terminals",
    ),
    e(Page::Expansions, "", "Expand as you type", "expansion abbreviation abbr space rewrite shortcut phrase").keys(&["shell.expansions"]),
    e(Page::Expansions, "My expansions", "My expansions", "expansion abbreviation abbr shortcut gc git cursor").keys(&["expansions"]),
    e(Page::Snippets, "My snippets", "My snippets", "snippet cheatsheet template blanks fill in").keys(&["snippets"]),
    e(Page::Shell, "Program", "Shell", "program zsh bash fish powershell pwsh cmd login shell").keys(&["shell.program"]),
    e(Page::Shell, "Program", "Editor", "editor visual nano micro vim nvim neovim helix emacs vscode code zed sublime notepad git commit")
        .keys(&["shell.editor"]),
    e(Page::Shell, "Your dotfiles", "Dotfiles", "zshrc bashrc dotfiles import oh-my-zsh existing config").unix(),
    e(Page::Shell, "Your profile", "Shell profile", "profile powershell pwsh dotfiles import existing config").windows(),
    e(
        Page::Dotfiles,
        "Import from your shell",
        "Use what your shell sets up",
        "import zshrc bashrc profile powershell path editor existing oh-my-zsh installer nvm conda command not found",
    )
    .keys(&["shell.import.enabled"]),
    e(Page::Dotfiles, "Import from your shell", "Read from", "import zsh bash login shell").keys(&["shell.import.from"]).unix(),
    e(Page::Dotfiles, "Your aliases", "Copy your aliases", "import aliases zshrc bashrc profile copy"),
    e(Page::Dotfiles, "What your shell sets up", "What your shell sets up", "import check variables path skip")
        .keys(&["shell.import.skip_vars"]),
    e(Page::Dotfiles, "Run your files in goatty's shell", "Use ~/.zshenv and ~/.zprofile", "dotfiles environment path")
        .keys(&["shell.zsh.user_env"])
        .unix(),
    e(Page::Dotfiles, "Run your files in goatty's shell", "Also run ~/.zshrc", "zshrc dotfiles functions key bindings oh-my-zsh")
        .keys(&["shell.zsh.user_rc"])
        .unix(),
    e(
        Page::Dotfiles,
        "Run your profile in goatty's shell",
        "Also run your PowerShell $PROFILE",
        "profile powershell pwsh startup functions key bindings",
    )
    .keys(&["shell.powershell.user_profile"])
    .windows(),
    e(Page::Shell, "Integration", "PATH", "path bin directory folder programs environment"),
    e(Page::Path, "Your folders", "Add a folder", "path bin directory folder add edit export programs").keys(&["shell.path"]),
    e(
        Page::Path,
        "PATH in a new shell",
        "PATH in a new shell",
        "path where which find check folder origin profile zprofile zshenv missing remove edit windows user system registry admin",
    ),
    e(Page::Shell, "Integration", "Shell integration", "osc 133 osc 7 prompt marks directory")
        .keys(&["shell.zsh.integration", "shell.powershell.integration"]),
    e(
        Page::Shell,
        "Integration",
        "Suggest a fix for mistyped commands",
        "spell spelling typo autocorrect correct sprompt command not found",
    )
    .keys(&["shell.correct_commands"]),
    e(Page::Shell, "Integration", "Highlight pasted text", "paste selected marked reverse video zle_highlight bracketed")
        .keys(&["shell.zsh.highlight_paste"])
        .unix(),
    e(Page::Shell, "After a restart", "Reopen tabs", "restore resurrect reboot crash sessions come back").keys(&["restore.sessions"]),
    e(Page::Shell, "After a restart", "Resume coding agents", "restore resume claude codex opencode copilot agent conversation reboot")
        .keys(&["restore.agents"]),
    e(Page::Shell, "After a restart", "Programs to start again", "restore restart lazygit htop programs reboot")
        .keys(&["restore.programs"]),
    e(Page::Shell, "After a restart", "Claude Code hook", "agent hook resume session conversation reboot claude"),
    e(Page::Shell, "After a restart", "Codex hook", "agent hook resume session conversation reboot codex openai"),
    e(Page::Shell, "After a restart", "Copilot CLI hook", "agent hook resume session conversation reboot copilot github"),
    e(Page::Shell, "After a restart", "Antigravity hook", "agent hook resume session conversation reboot agy gemini google"),
    e(Page::Shell, "After a restart", "OpenCode hook", "agent hook resume session conversation reboot opencode"),
    e(Page::Prompt, "Look", "Look", "preset template goatty pills slanted bar starship pure minimal rainbow accent finished look p10k"),
    e(Page::Prompt, "Content", "Content", "preset layout split left right venv python modules full minimal clock").keys(&["prompt.show"]),
    e(Page::Prompt, "Content", "Choose modules", "modules rust node python venv aws kubernetes time battery git symbol right side")
        .keys(&["prompt.modules", "prompt.time_format"]),
    e(Page::Prompt, "Content", "Arrange modules", "order reorder move first before after left right sort").keys(&["prompt.order"]),
    e(Page::Prompt, "Style", "Style", "starship lean classic segments rainbow powerline p10k powerlevel look theme")
        .keys(&["prompt.style"]),
    e(Page::Prompt, "Style", "Segment colors", "palette accent tonal bright pastel theme hues colors rainbow classic")
        .keys(&["prompt.colors.palette"]),
    e(Page::Prompt, "Style", "Symbols", "icons nerd font emoji text plain ascii").keys(&["prompt.symbols"]),
    e(Page::Prompt, "Style", "Separators", "powerline angled round slanted vertical").keys(&["prompt.separator"]),
    e(Page::Prompt, "Style", "Segment heads", "powerline round edges ends caps sharp pill").keys(&["prompt.heads"]),
    e(Page::Prompt, "Style", "Segment tails", "powerline round edges ends caps sharp pill").keys(&["prompt.tails"]),
    e(
        Page::Prompt,
        "Style",
        "Icons in other terminals",
        "nerd font icons vscode ide everywhere glyphs boxes ghostty wezterm kitty automatic always never",
    )
    .keys(&["prompt.icons_elsewhere"]),
    e(Page::Prompt, "Layout", "Input on its own line", "two line newline").keys(&["prompt.two_line"]),
    e(Page::Prompt, "Layout", "Frame", "box border lines").keys(&["prompt.frame"]),
    e(Page::Prompt, "Layout", "Connection line", "fill dotted solid gap").keys(&["prompt.connection"]),
    e(Page::Prompt, "Layout", "Empty line before each prompt", "newline blank space sparse compact").keys(&["prompt.newline_before"]),
    e(Page::Prompt, "Layout", "Shrink old prompts", "transient prompt scrollback").keys(&["prompt.transient"]),
    e(Page::Prompt, "Layout", "Show how long commands took", "duration time took").keys(&["prompt.duration_threshold_ms"]),
    e(Page::Prompt, "Colors", "Follow terminal theme", "follow theme dynamic matugen pywal auto sync reload colors")
        .keys(&["prompt.colors.follow_theme"]),
    e(Page::Prompt, "Colors", "Prompt character", "color green accent success").keys(&["prompt.character.success_color"]),
    e(Page::Prompt, "Colors", "Prompt character after failure", "color red error").keys(&["prompt.character.error_color"]),
    e(Page::Prompt, "Colors", "Readable segments", "contrast wcag readable legible fit theme"),
    e(Page::Prompt, "Colors", "Accent color", "accent hero directory highlight tonal").keys(&["prompt.colors.accent"]),
    e(Page::Prompt, "Colors", "Text on accent", "accent foreground text contrast").keys(&["prompt.colors.accent_text"]),
    e(Page::Prompt, "Colors", "Bar background", "classic segment primary surface background gray").keys(&["prompt.colors.segment"]),
    e(Page::Prompt, "Colors", "Secondary surface", "tonal surface background alternating").keys(&["prompt.colors.surface"]),
    e(Page::Prompt, "Colors", "Separator color", "classic separator").keys(&["prompt.colors.separator"]),
    e(Page::Prompt, "Colors", "Text on segments", "segments rainbow foreground").keys(&["prompt.colors.segment_text"]),
    e(Page::Prompt, "Colors", "Frame and connection line", "frame fill color").keys(&["prompt.colors.frame"]),
    e(Page::Prompt, "Directory", "Folders shown", "path truncate length cwd").keys(&["prompt.directory.truncation_length"]),
    e(Page::Prompt, "Directory", "Cut folders", "abbreviate fish shorten path").keys(&["prompt.directory.abbreviate"]),
    e(Page::Prompt, "Directory", "Start at the repository", "git repo root truncate").keys(&["prompt.directory.truncate_to_repo"]),
    e(Page::Prompt, "Directory", "Highlight the repository", "git repo root bold anchor").keys(&["prompt.directory.repo_root"]),
    e(Page::Prompt, "Directory", "Lock on read-only folders", "read only lock permission").keys(&["prompt.directory.read_only"]),
    e(Page::Prompt, "Directory", "Home folder as", "home tilde symbol").keys(&["prompt.directory.home_symbol"]),
    e(Page::Prompt, "Directory", "Cut folders as", "truncation symbol ellipsis").keys(&["prompt.directory.truncation_symbol"]),
    e(Page::Prompt, "Directory", "Directory color", "path color cwd").keys(&["prompt.modules.directory"]),
    e(Page::Prompt, "Directory", "Path replacements", "substitutions alias rename path").keys(&["prompt.directory.substitutions"]),
    e(Page::Prompt, "Prompt character", "After success", "character symbol arrow chevron").keys(&["prompt.character.success"]),
    e(Page::Prompt, "Prompt character", "After failure", "character symbol error").keys(&["prompt.character.error"]),
    e(Page::Prompt, "Prompt character", "In vi command mode", "character vim vicmd normal mode").keys(&["prompt.character.vicmd"]),
    e(Page::Prompt, "Starship", "Starship", "prompt git").keys(&["plugins.starship.enabled"]),
    e(Page::Prompt, "Starship", "Use my own starship.toml", "starship config").keys(&["plugins.starship.settings.prefer_user_config"]),
    e(Page::History, "Saving", "Commands to keep", "size length histsize").keys(&["history.size"]),
    e(Page::History, "Saving", "Skip duplicates", "dedupe repeat").keys(&["history.ignore_duplicates"]),
    e(Page::History, "Saving", "Skip commands starting with a space", "secret ignore space private").keys(&["history.ignore_space"]),
    e(Page::History, "Saving", "Share between running shells", "sync share tabs").keys(&["history.share_between_sessions"]),
    e(Page::History, "Search", "Fuzzy history search", "ctrl+r fzf history search ctrl+t alt+c files").keys(&["plugins.fzf.enabled"]),
    e(Page::History, "Search", "Fuzzy Tab completion", "fzf-tab completion menu tab").keys(&["plugins.fzf-tab.enabled"]),
    e(Page::History, "Search", "Previews in Tab completion", "fzf-tab preview eza bat").keys(&["plugins.fzf-tab.settings.previews"]),
    e(Page::History, "Search", "Atuin", "atuin history database sync plugin"),
    e(Page::Diagnostics, "Shell", "Startup time", "slow startup speed doctor status"),
    e(Page::Diagnostics, "Shell", "Configuration", "generation doctor status zdotdir"),
    e(Page::Diagnostics, "Shell", "Program", "doctor status setup features installed missing tools starship fzf fd bat eza"),
    e(Page::Profile, "Files", "Appearance, shortcuts, workspace and hosts", "settings.json config file path"),
    e(Page::Profile, "Share", "Export a profile", "backup save file"),
    e(Page::Profile, "Share", "Import a profile", "restore load file"),
    e(Page::Profile, "Shell configuration history", "Generation", "rollback generations undo name changes diff what changed"),
    e(Page::Profile, "Reset", "Reset appearance, shortcuts and workspace", "defaults factory reset"),
    e(Page::About, "Details", "goatty", "version about update bug report"),
    e(Page::About, "Updates", "New releases", "update upgrade new version release install automatic check").keys(&["updates.mode"]),
    e(Page::About, "Updates", "Release channel", "update pre-release prerelease release candidate rc beta nightly channel")
        .keys(&["updates.channel"]),
];

/// A search hit.
pub enum Hit {
    Setting(&'static Entry),
    Page(Page),
    /// A shortcut action: (label, group).
    Action(&'static str, &'static str),
}

/// Everything that matches every word of `query` (lowercase) for the given host OS.
pub fn search_for(query: &str, windows: bool) -> Vec<Hit> {
    let words: Vec<&str> = query.split_whitespace().collect();
    let all = |hay: &str| {
        let hay = hay.to_lowercase();
        words.iter().all(|w| hay.contains(w))
    };
    let mut hits: Vec<Hit> = Page::ALL
        .into_iter()
        .filter(|p| all(&format!("{} {} {}", p.title_for(windows), p.title(), p.summary_for(windows))))
        .map(Hit::Page)
        .collect();
    hits.extend(
        INDEX
            .iter()
            .filter(|e| {
                e.matches_platform(windows)
                    && all(&format!("{} {} {} {} {}", e.label, e.section, e.page.title_for(windows), e.page.title(), e.keywords))
            })
            .map(Hit::Setting),
    );
    hits.extend(ACTIONS.iter().filter(|a| all(&format!("{} {} shortcut key", a.label, a.group))).map(|a| Hit::Action(a.label, a.group)));
    hits
}

/// Everything that matches every word of `query` (lowercase) on this OS.
#[cfg(test)]
pub fn search(query: &str) -> Vec<Hit> {
    search_for(query, cfg!(windows))
}

impl SettingsWindow {
    pub(super) fn open_hit(&mut self, hit: &Hit, cx: &mut Context<'_, Self>) {
        self.search.update(cx, |i, cx| i.set_text("", cx));
        match hit {
            Hit::Setting(e) => {
                self.go(e.page, cx);
                if e.section == "Theme" && e.label == "Customize colors" {
                    self.colors_open = true;
                }
                self.highlight = Some((e.label.into(), Instant::now()));
            }
            Hit::Page(p) => self.go(*p, cx),
            Hit::Action(label, _) => {
                self.go(Page::Shortcuts, cx);
                self.shortcuts_search(label, cx);
            }
        }
        cx.notify();
    }

    /// Enter in the search field: open the first result.
    pub(super) fn open_first_result(&mut self, cx: &mut Context<'_, Self>) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        if let Some(hit) = search_for(&query, self.host_is_windows()).into_iter().next() {
            self.open_hit(&hit, cx);
        }
    }

    pub(super) fn search_results(&self, ui: Ui, query: &str, cx: &Context<'_, Self>) -> AnyElement {
        let windows = self.host_is_windows();
        let hits = search_for(query, windows);
        if hits.is_empty() {
            return card(ui)
                .child(kit::empty(
                    ui,
                    Icon::Search,
                    format!("Nothing found for \u{201c}{query}\u{201d}"),
                    "Try another word: settings are also found by what they do.",
                ))
                .into_any_element();
        }
        let mut page = div().flex().flex_col().gap(px(28.));
        let pages: Vec<&Hit> = hits.iter().filter(|h| matches!(h, Hit::Page(_))).collect();
        if !pages.is_empty() {
            page = page.child(section(ui, "Pages").children(pages.into_iter().enumerate().map(|(i, h)| {
                let Hit::Page(p) = h else { unreachable!() };
                let p = *p;
                row(ui, p.title_for(windows))
                    .icon(p.icon())
                    .desc(p.summary_for(windows))
                    .on_click(("search-page", i), cx.listener(move |v, _, _, cx| v.open_hit(&Hit::Page(p), cx)))
            })));
        }
        for p in Page::ALL {
            let in_page: Vec<&'static Entry> = hits
                .iter()
                .filter_map(|h| match h {
                    Hit::Setting(e) if e.page == p => Some(*e),
                    _ => None,
                })
                .collect();
            if in_page.is_empty() {
                continue;
            }
            let page_title = p.title_for(windows);
            page = page.child(section(ui, page_title).children(in_page.into_iter().map(|e| {
                let desc = if e.section.is_empty() { page_title.to_string() } else { format!("{page_title} › {}", e.section) };
                row(ui, e.label).icon(p.icon()).desc(desc).on_click(
                    SharedString::from(format!("search-{}-{}", p.title(), e.label)),
                    cx.listener(move |v, _, _, cx| v.open_hit(&Hit::Setting(e), cx)),
                )
            })));
        }
        let actions: Vec<(&'static str, &'static str)> = hits
            .iter()
            .filter_map(|h| match h {
                Hit::Action(l, g) => Some((*l, *g)),
                _ => None,
            })
            .collect();
        if !actions.is_empty() {
            page = page.child(section(ui, "Shortcuts").children(actions.into_iter().take(12).map(|(label, group)| {
                row(ui, label).icon(Icon::Keyboard).desc(format!("Shortcuts › {group}")).on_click(
                    SharedString::from(format!("search-action-{label}")),
                    cx.listener(move |v, _, _, cx| v.open_hit(&Hit::Action(label, group), cx)),
                )
            })));
        }
        page.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_settings_by_label_and_keywords() {
        let labels = |q: &str| {
            search(q)
                .into_iter()
                .filter_map(|h| match h {
                    Hit::Setting(e) => Some(e.label),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(labels("opacity").contains(&"Background opacity"));
        assert!(labels("transparent").contains(&"Background opacity"));
        assert!(labels("accent").contains(&"Customize colors"));
        assert!(labels("cursor blink").contains(&"Blinking"));
        assert!(labels("starship").contains(&"Use my own starship.toml"));
        assert!(labels("gui font").contains(&"Interface font"));
        assert!(labels("typo").contains(&"Suggest a fix for mistyped commands"));
        assert!(labels("nano").contains(&"Editor"));
        assert!(labels("zzzz").is_empty());
    }

    #[test]
    fn keys_name_real_settings() {
        use goatty_config::{ClientSettings, HostSettings, store::is_known_key};
        for e in INDEX {
            for k in e.keys {
                let known = if e.page.is_host() { is_known_key::<HostSettings>(k) } else { is_known_key::<ClientSettings>(k) };
                assert!(known, "{}: {k}", e.label);
            }
        }
        assert_eq!(entry_for(false, "terminal.padding.top").map(|e| e.label), Some("Padding"));
        assert_eq!(entry_for(false, "font.ui_family").map(|e| e.label), Some("Interface font"));
        assert_eq!(entry_for(true, "prompt.style").map(|e| (e.page, e.label)), Some((Page::Prompt, "Style")));
        assert_eq!(entry_for(false, "tabs.style").map(|e| (e.page, e.label)), Some((Page::Workspace, "Style")));
        assert_eq!(entry_for(false, "ssh.hosts.2").map(|e| (e.page, e.label)), Some((Page::Hosts, "Your hosts")));
        assert!(entry_for(false, "keybindings.ctrl-k").is_none());
        assert!(entry_for(false, "").is_none());

        // Case-insensitive lookups for `goatty://settings` links.
        assert_eq!(entry_for_page(Page::Terminal, "LINKS.OPEN_ON").map(|e| e.label), Some("Open links"));
        assert!(entry_for_page(Page::Appearance, "links.open_on").is_none());
        assert_eq!(entry_for_key("Prompt.Style").map(|e| (e.page, e.label)), Some((Page::Prompt, "Style")));
        assert!(entry_for_key("no.such.key").is_none());
    }

    #[test]
    fn finds_pages_and_shortcuts() {
        let hits = search("split");
        assert!(hits.iter().any(|h| matches!(h, Hit::Action(..))));
        assert!(search("plugins").iter().any(|h| matches!(h, Hit::Page(Page::Plugins))));
    }

    #[test]
    fn search_respects_host_platform() {
        let labels = |q: &str, windows: bool| {
            search_for(q, windows)
                .into_iter()
                .filter_map(|h| match h {
                    Hit::Setting(e) => Some(e.label),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(labels("managed", true).contains(&"goatty's managed PowerShell"));
        assert!(!labels("managed", true).contains(&"goatty's managed zsh"));
        assert!(labels("managed", false).contains(&"goatty's managed zsh"));
        assert!(!labels("managed", false).contains(&"goatty's managed PowerShell"));
        assert!(labels("profile", true).contains(&"Also run your PowerShell $PROFILE"));
        assert!(labels("shell profile", true).contains(&"Shell profile"));
        assert!(!labels("zprofile", true).contains(&"Use ~/.zshenv and ~/.zprofile"));
        assert!(!labels("zshrc", true).contains(&"Also run ~/.zshrc"));
        assert_eq!(Page::Dotfiles.title_for(true), "Shell profile");
        assert_eq!(Page::Dotfiles.title_for(false), "Dotfiles");
        assert_eq!(Page::from_name("shell profile"), Some(Page::Dotfiles));
        assert!(search_for("shell profile", true).iter().any(|h| matches!(h, Hit::Page(Page::Dotfiles))));
        assert!(search_for("dotfiles", true).iter().any(|h| matches!(h, Hit::Page(Page::Dotfiles))));
        assert_eq!(entry_for_platform(true, "shell.managed", true).map(|e| e.label), Some("goatty's managed PowerShell"));
        assert_eq!(entry_for_platform(true, "shell.managed", false).map(|e| e.label), Some("goatty's managed zsh"));
        assert_eq!(entry_for_page_for(Page::Shell, "shell.managed", true).map(|e| e.label), Some("goatty's managed PowerShell"));
        assert_eq!(entry_for_key_for("shell.managed", true).map(|e| e.label), Some("goatty's managed PowerShell"));
    }
}
