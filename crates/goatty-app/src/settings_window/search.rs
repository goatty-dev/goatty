//! "Search settings" in the sidebar: an index of every setting (its row
//! label, section and extra words), plus the pages and the shortcut
//! actions. Opening a result shows its page, scrolls to the row and
//! highlights it ([`super::kit::set_focus_row`]).
//!
//! Keep `label` identical to the row's label on the page, or the jump
//! lands on the page without a highlight. A row's page is the page of its
//! topic, not of its file: a host setting on a page for this computer
//! (a `kit::Section::host`) is marked `.host()`. Old page names go into
//! `keywords`, so searching "workspace" still finds what moved.

use std::time::Instant;

use goatty_config::keys::ACTIONS;
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, px};

use super::kit::{self, card, row, section};
use super::prompt::Sub;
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
    /// `keys` are in `host.json` (a host page's rows, or a host section's).
    pub host: bool,
    pub platform: Platform,
    /// The sub-page of Prompt the row is on.
    pub sub: Option<Sub>,
}

const fn e(page: Page, section: &'static str, label: &'static str, keywords: &'static str) -> Entry {
    Entry { page, label, section, keywords, keys: &[], host: page.is_host(), platform: Platform::All, sub: None }
}

impl Entry {
    /// A host setting on a page for this computer (in a host section).
    const fn host(mut self) -> Self {
        self.host = true;
        self
    }

    /// A row on one of Prompt's sub-pages.
    const fn sub(mut self, sub: Sub) -> Self {
        self.sub = Some(sub);
        self
    }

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
    INDEX.iter().find(|e| e.host == host && e.matches_platform(windows) && e.keys.iter().any(|k| issue.concerns(k)))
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
    e(
        Page::Appearance,
        "Theme",
        "Light and dark",
        "theme follow the system mode omarchy desktop color scheme gallery custom customize copy palette color editor ansi background foreground \
         cursor accent primary add new import paste iterm windows terminal base16 export rename duplicate delete",
    )
    .keys(&["theme.follow_system", "theme.name", "theme.light", "theme.dark", "theme.overrides"]),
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
    e(Page::Appearance, "Tabs", "Style", "tab style modern compact vertical sidebar side arc zen workspace").keys(&["tabs.style"]),
    e(Page::Appearance, "Tabs", "Show the tab bar", "hide tabs workspace").keys(&["tabs.show"]),
    e(Page::Appearance, "Tabs", "Fold the sidebar to icons", "vertical tabs collapse rail compact hide workspace")
        .keys(&["tabs.sidebar_collapsed"]),
    e(Page::Appearance, "Tabs", "Program icons", "nerd font icon tab logo coding agent claude codex workspace").keys(&["tabs.icons"]),
    e(Page::Keyboard, "How keys behave", "Ctrl+Backspace", "ctrl backspace delete word kill backward bash ssh terminal")
        .keys(&["keyboard.ctrl_backspace"]),
    e(Page::Keyboard, "How keys behave", "Ctrl+Delete", "ctrl delete del word kill forward bash ssh terminal")
        .keys(&["keyboard.ctrl_delete"]),
    // The row exists only on macOS.
    #[cfg(target_os = "macos")]
    e(Page::Keyboard, "How keys behave", "Use Option as Meta", "option alt meta esc word mac terminal").keys(&["keyboard.option_as_meta"]),
    e(Page::Mouse, "Copying", "Copy when you select", "auto copy on select clipboard toast selection terminal")
        .keys(&["selection.auto_copy"]),
    e(Page::Mouse, "Copying", "Unselect after copying", "auto copy clear deselect highlight keep selection terminal")
        .keys(&["selection.clear_after_copy"]),
    // The row exists only where there's a primary selection.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    e(Page::Mouse, "Copying", "Share what you select with other apps", "primary selection middle click paste x11 wayland terminal")
        .keys(&["selection.primary"]),
    e(Page::Mouse, "Copying", "When a program copies", "osc 52 osc52 copy clipboard remote ssh wl-copy xclip pbcopy toast terminal")
        .keys(&["clipboard.programs"]),
    e(Page::Mouse, "Pasting", "Middle click pastes", "middle mouse button paste primary selection clipboard terminal")
        .keys(&["paste.middle_click"]),
    e(Page::Mouse, "Pasting", "Ask before pasting", "paste confirm protection bracketed multiline terminal").keys(&["paste.confirm"]),
    e(Page::Mouse, "Links", "Open links", "url hyperlink click osc 8 terminal").keys(&["links.open_on"]),
    e(Page::Mouse, "Links", "Open files with", "editor file opener path vscode terminal").keys(&["links.file_opener"]),
    e(Page::Mouse, "Links", "Remote files", "ssh remote file fetch download read-only copy terminal").keys(&["links.remote_files"]),
    e(Page::Mouse, "Links", "Open remote files with", "ssh remote editor opener vscode zed neovim terminal")
        .keys(&["links.remote_file_opener"]),
    e(Page::Mouse, "Links", "Max remote file download", "remote file size limit megabytes mib fetch terminal")
        .keys(&["links.remote_max_size_mb"]),
    e(Page::Mouse, "Mouse", "Right click", "context menu mouse button paste copy vim tmux shift terminal").keys(&["mouse.right_click"]),
    e(Page::Mouse, "Mouse", "Wheel scrolls", "scroll speed wheel lines notch mouse scrolling fast slow terminal")
        .keys(&["mouse.scroll_lines"]),
    e(Page::Mouse, "Mouse", "Touchpad scrolls", "scroll speed touchpad trackpad swipe fast slow sensitivity scrolling terminal")
        .keys(&["mouse.touchpad_speed"]),
    e(
        Page::Tabs,
        "When goatty starts",
        "What opens",
        "when goatty starts restore reattach session launch startup open windows hosts remote reconnect workspace workspaces",
    )
    .keys(&["workspace.on_launch"]),
    e(Page::Tabs, "Tabs", "Switch tabs with the mouse wheel", "scroll wheel tab change next previous workspace")
        .keys(&["tabs.scroll_to_switch"]),
    e(Page::Tabs, "Tabs", "Mark tabs that ring the bell", "bell alert notify background attention workspace").keys(&["tabs.mark_bell"]),
    e(Page::Tabs, "Tabs", "Mark tabs with activity", "activity output command finished done notify background osc 133 workspace")
        .keys(&["tabs.mark_activity"]),
    e(Page::Tabs, "Panes", "Fade inactive panes", "dim split focus workspace").keys(&["panes.dim_inactive"]),
    e(
        Page::Tabs,
        "Panes",
        "Focus follows mouse",
        "hover pointer cursor split floating pane auto focus sloppy mouse workspace",
    )
    .keys(&["panes.focus_follows_mouse"]),
    e(Page::Tabs, "Panes", "Closing a running program", "confirm ask close detach quit workspace").keys(&["panes.close_running"]),
    e(Page::Tabs, "After a reboot", "Reopen tabs", "restore resurrect reboot restart crash sessions come back shell")
        .keys(&["restore.sessions"])
        .host(),
    e(
        Page::Tabs,
        "After a reboot",
        "Resume coding agents",
        "restore resume claude codex opencode copilot agent conversation restart shell",
    )
    .keys(&["restore.agents"])
    .host(),
    e(Page::Tabs, "After a reboot", "Programs to start again", "restore restart lazygit htop programs reboot shell")
        .keys(&["restore.programs"])
        .host(),
    e(Page::Tabs, "Coding agent hooks", "Claude Code hook", "agent hook resume session conversation reboot restart claude"),
    e(Page::Tabs, "Coding agent hooks", "Codex hook", "agent hook resume session conversation reboot restart codex openai"),
    e(Page::Tabs, "Coding agent hooks", "Copilot CLI hook", "agent hook resume session conversation reboot restart copilot github"),
    e(Page::Tabs, "Coding agent hooks", "Antigravity hook", "agent hook resume session conversation reboot restart agy gemini google"),
    e(Page::Tabs, "Coding agent hooks", "OpenCode hook", "agent hook resume session conversation reboot restart opencode"),
    e(Page::Notifications, "In goatty", "Notifications in goatty", "notify toast alert agent claude codex in-app message workspace")
        .keys(&["notifications.in_app"]),
    e(Page::Notifications, "On the desktop", "Desktop notifications", "notify system os notification center alert agent workspace")
        .keys(&["notifications.system"]),
    e(Page::Notifications, "Events", "A coding agent waits for you", "agent claude codex opencode permission question blocked osc 7501")
        .keys(&["notifications.agent_waiting"]),
    e(Page::Notifications, "Events", "A coding agent finishes", "agent claude codex done finished failed error osc 7501")
        .keys(&["notifications.agent_done"]),
    e(Page::Notifications, "Events", "A program asks to notify you", "osc 9 osc 777 notify-send program notification")
        .keys(&["notifications.programs"]),
    e(Page::Notifications, "Updates", "Tell me about plugin updates", "plugin update notify notification new version plugins")
        .keys(&["plugins.notify_updates"]),
    // Entries goatty dropped from `ssh.hosts` show in a banner over the list.
    e(Page::Hosts, "Your hosts", "Your hosts", "ssh add host list user server color tab group").keys(&["ssh.hosts", "tabs.host_colors"]),
    e(Page::Hosts, "Connecting", "Open hosts in", "ssh window tab remote").keys(&["ssh.open_in"]),
    e(Page::Hosts, "Connecting", "Show typing before the host echoes it", "local echo prediction latency lag slow mosh remote")
        .keys(&["ssh.local_echo"]),
    e(Page::Hosts, "Connecting", "Show each computer once", "merge combine duplicate hosts routes tailscale lan ssh paired fallback")
        .keys(&["ssh.merge_routes", "ssh.first_routes"]),
    e(Page::Hosts, "Connecting", "Try first", "prefer preferred connection route tailscale lan ssh paired fallback default")
        .keys(&["ssh.prefer_route"]),
    e(
        Page::Sync,
        super::sync::HOSTS,
        super::sync::HOSTS,
        "shared shell config sync copy mirror plugins aliases prompt remote same everywhere follow member override trust device \
         conflict hosts",
    ),
    e(
        Page::Sync,
        super::sync::BACKGROUND,
        super::sync::BACKGROUND,
        "shared shell config automatic background visit idle hosts without tab waiting to sync",
    )
    .keys(&["ssh.background_sync"]),
    e(Page::Hosts, "From ~/.ssh/config", "List these hosts too", "ssh config discover").keys(&["ssh.discover"]),
    e(Page::Hosts, "Idle distributions", "Let WSL stop an idle distribution", "wsl windows distribution idle stop release vm memory shutdown")
        .keys(&["wsl.release_when_idle"])
        .host(),
    e(Page::Hosts, "Idle distributions", "Wait before stopping", "wsl windows distribution idle stop release delay minutes timeout")
        .keys(&["wsl.idle_minutes"])
        .host(),
    e(
        Page::Network,
        "Connect your computers",
        "Connect your computers",
        "pair pairing add a computer show pairing code lan local network mdns discover autodiscovery tailscale tailnet ssh headless vps server goattyd net pair token short code without ssh",
    ),
    e(
        Page::Network,
        "Connect your computers",
        "Pair a phone",
        "qr code scan phone mobile android iphone ios ipad tablet app pairing connect show",
    ),
    e(
        Page::Network,
        "Connect your computers",
        "Add a device to several computers",
        "qr code pair phone multiple hosts at once share forward access rights permissions",
    ),
    e(
        Page::Network,
        "Your computers",
        "Your computers",
        "connect open paired hosts discovered devices unpair revoke remove forget peers lan local network tailscale tailnet",
    ),
    e(
        Page::Network,
        "Sharing",
        "Discoverable on local network (LAN)",
        "lan local network mdns bonjour discoverable share encrypted allow connections phone mobile",
    ),
    e(Page::Network, "Advanced", "Let paired computers open this one over Tailscale", "tailscale tailnet serve share available allow connections"),
    e(Page::Network, "Advanced", "LAN port", "lan local network port gateway"),
    e(Page::Network, "Advanced", "Tailscale port", "tailscale tailnet serve port"),
    e(Page::Network, "Advanced", "Find computers on your local network (LAN)", "lan local network mdns discover autodiscovery peers switcher")
        .keys(&["tailnet.discover_lan"]),
    e(Page::Network, "Advanced", "Find computers on your Tailscale network", "tailscale tailnet discover peers switcher")
        .keys(&["tailnet.discover"]),
    e(Page::Network, "Advanced", "Include tagged and shared devices", "tailscale tailnet tagged shared devices vps server other users")
        .keys(&["tailnet.all_devices"]),
    e(Page::Commands, "Plugin commands", "Where plugin commands open", "open in split tab current pane plugin command placement")
        .keys(&["commands.open_in"]),
    e(Page::Commands, "Your commands", "Custom commands", "custom command shortcut lazygit split tab send keys palette run program")
        .keys(&["commands.custom"]),
    e(Page::Shell, "Your shell", "Use goatty's setup for zsh", "zsh managed goatty's managed zsh plugins prompt history dotfiles")
        .keys(&["shell.managed"])
        .unix(),
    e(Page::Shell, "Your shell", "Use goatty's setup for PowerShell", "powershell pwsh managed goatty's managed powershell profile")
        .keys(&["shell.managed"])
        .windows(),
    e(
        Page::Shell,
        "Your shell",
        super::everywhere::LABEL,
        "every terminal everywhere vscode ide editor tmux ssh zshenv profile hook other terminals",
    ),
    e(
        Page::Plugins,
        "Installed",
        super::agent_skill::LABEL,
        "agent skill claude code codex cursor copilot gemini opencode ai assistant create plugin script alias snippet write tools sync SKILL.md",
    ),
    e(Page::Expansions, "", "Expand as you type", "expansion abbreviation abbr space rewrite shortcut phrase").keys(&["shell.expansions"]),
    e(Page::Expansions, "", "Show what was expanded", "expansion hint message reminder below prompt backspace undo quiet")
        .keys(&["shell.expansion_hint"])
        .unix(),
    e(Page::Expansions, "My expansions", "My expansions", "expansion abbreviation abbr shortcut gc git cursor").keys(&["expansions"]),
    e(Page::Snippets, "My snippets", "My snippets", "snippet cheatsheet template blanks fill in").keys(&["snippets"]),
    e(Page::Shell, "Your shell", "Shell", "program zsh bash fish powershell pwsh cmd login shell").keys(&["shell.program"]),
    e(
        Page::Shell,
        "Your shell",
        "Editor",
        "editor visual nano micro vim nvim neovim helix emacs vscode code zed sublime notepad git commit",
    )
    .keys(&["shell.editor"]),
    e(
        Page::Shell,
        "Your existing setup",
        "Bring in what your startup files set up",
        "import dotfiles zshrc bashrc path editor existing oh-my-zsh installer nvm conda command not found",
    )
    .keys(&["shell.import.enabled"])
    .unix(),
    e(
        Page::Shell,
        "Your PowerShell profile",
        "Bring in what your profile sets up",
        "import profile powershell pwsh path editor existing installer command not found",
    )
    .keys(&["shell.import.enabled"])
    .windows(),
    e(Page::Shell, "Your existing setup", "Startup files to read", "import read from zsh bash login shell dotfiles")
        .keys(&["shell.import.from"])
        .unix(),
    e(Page::Shell, "Your existing setup", "See each folder and variable", "import path variables environment dotfiles"),
    e(Page::Shell, "Your existing setup", "Copy your aliases", "import aliases zshrc bashrc profile copy dotfiles"),
    e(Page::Shell, "Your existing setup", "Run ~/.zshenv and ~/.zprofile", "dotfiles environment path zshenv zprofile advanced")
        .keys(&["shell.zsh.user_env"])
        .unix(),
    e(Page::Shell, "Your existing setup", "Also run ~/.zshrc", "zshrc dotfiles functions key bindings oh-my-zsh advanced")
        .keys(&["shell.zsh.user_rc"])
        .unix(),
    e(
        Page::Shell,
        "Your PowerShell profile",
        "Also run your PowerShell $PROFILE",
        "profile powershell pwsh startup functions key bindings advanced",
    )
    .keys(&["shell.powershell.user_profile"])
    .windows(),
    e(Page::Shell, "Your existing setup", "Your own additions", "zshrc profile.ps1 config functions key bindings own additions edit file"),
    e(Page::Environment, "Your folders", "Add a folder", "path bin directory folder add edit export programs").keys(&["shell.path"]),
    e(
        Page::Environment,
        "Full PATH in a new shell",
        "Full PATH in a new shell",
        "path where which find check folder origin profile zprofile zshenv missing remove edit windows user system registry admin",
    ),
    e(Page::Environment, "Full PATH in a new shell", super::environment::PATH_IMPORT, "path import folders zshrc bashrc dotfiles startup")
        .unix(),
    e(Page::Environment, "Full PATH in a new shell", super::environment::PATH_IMPORT_WINDOWS, "path import folders profile powershell")
        .windows(),
    e(Page::Environment, "Variables", "Variables", "import environment variables export env skip editor fzf dotfiles")
        .keys(&["shell.import.skip_vars"]),
    e(Page::Shell, "Features", "Shell integration", "osc 133 osc 7 prompt marks directory")
        .keys(&["shell.zsh.integration", "shell.powershell.integration"]),
    e(Page::Shell, "Features", "Suggest a fix for mistyped commands", "spell spelling typo autocorrect correct sprompt command not found")
        .keys(&["shell.correct_commands"]),
    e(Page::Shell, "Features", "Highlight pasted text", "paste selected marked reverse video zle_highlight bracketed")
        .keys(&["shell.zsh.highlight_paste"])
        .unix(),
    e(Page::Prompt, "Prompt", "Starship", "prompt git starship recommended").keys(&["plugins.starship.enabled"]),
    e(Page::Prompt, "Prompt", "Simple", "simple built-in plain minimal no starship off"),
    e(Page::Prompt, "Prompt", "My own starship.toml", "use my own starship toml config file prefer user")
        .keys(&["plugins.starship.settings.prefer_user_config"]),
    e(
        Page::Prompt,
        "Look",
        "Look",
        "preset template goatty pills slanted bar starship pure minimal rainbow accent finished look p10k style lean classic segments powerline powerlevel theme",
    )
    .keys(&["prompt.style"]),
    e(Page::Prompt, "Look", "Match the terminal theme", "follow theme dynamic matugen pywal auto sync reload colors fit")
        .keys(&["prompt.colors.follow_theme"]),
    e(Page::Prompt, "Content", "Content", "preset layout split left right venv python modules full minimal clock").keys(&["prompt.show"]),
    e(Page::Prompt, "Fine-tune", "Modules", "choose modules rust node python venv aws kubernetes time battery git symbol right side")
        .keys(&["prompt.modules", "prompt.time_format"]),
    e(Page::Prompt, "Fine-tune", "Order", "arrange order reorder move modules first before after left right sort").keys(&["prompt.order"]),
    e(Page::Prompt, "Shapes & symbols", "Symbols", "icons nerd font emoji text plain ascii").keys(&["prompt.symbols"]).sub(Sub::Shapes),
    e(Page::Prompt, "Shapes & symbols", "Segment colors", "palette accent tonal bright pastel theme hues colors rainbow classic")
        .keys(&["prompt.colors.palette"])
        .sub(Sub::Shapes),
    e(Page::Prompt, "Shapes & symbols", "Segment start", "tails powerline round edges ends caps sharp pill outer")
        .keys(&["prompt.tails"])
        .sub(Sub::Shapes),
    e(Page::Prompt, "Shapes & symbols", "Segment end", "heads powerline round edges ends caps sharp pill arrow")
        .keys(&["prompt.heads"])
        .sub(Sub::Shapes),
    e(Page::Prompt, "Shapes & symbols", "Separators", "powerline angled round slanted vertical").keys(&["prompt.separator"]).sub(Sub::Shapes),
    e(
        Page::Prompt,
        "Shapes & symbols",
        "Icons in other terminals",
        "nerd font icons vscode ide everywhere glyphs boxes ghostty wezterm kitty automatic always never",
    )
    .keys(&["prompt.icons_elsewhere"])
    .sub(Sub::Shapes),
    e(Page::Prompt, "Layout", "Input on its own line", "two line newline").keys(&["prompt.two_line"]).sub(Sub::Layout),
    e(Page::Prompt, "Layout", "Frame", "box border lines").keys(&["prompt.frame"]).sub(Sub::Layout),
    e(Page::Prompt, "Layout", "Line across the gap", "connection line fill dotted solid gap right side").keys(&["prompt.connection"]).sub(Sub::Layout),
    e(Page::Prompt, "Layout", "Empty line before each prompt", "newline blank space sparse compact")
        .keys(&["prompt.newline_before"])
        .sub(Sub::Layout),
    e(Page::Prompt, "Layout", "Shrink old prompts", "transient prompt scrollback").keys(&["prompt.transient"]).sub(Sub::Layout),
    e(Page::Prompt, "Layout", "Show how long commands took", "duration time took")
        .keys(&["prompt.duration_threshold_ms"])
        .sub(Sub::Layout),
    e(Page::Prompt, "Colors", "Prompt character", "color green accent success").keys(&["prompt.character.success_color"]).sub(Sub::Colors),
    e(Page::Prompt, "Colors", "Prompt character after failure", "color red error")
        .keys(&["prompt.character.error_color"])
        .sub(Sub::Colors),
    e(Page::Prompt, "Colors", "Readable text on segments", "contrast wcag readable legible fit theme").sub(Sub::Colors),
    e(Page::Prompt, "Colors", "Accent color", "accent hero directory highlight tonal").keys(&["prompt.colors.accent"]).sub(Sub::Colors),
    e(Page::Prompt, "Colors", "Text on the accent segment", "text on accent foreground contrast")
        .keys(&["prompt.colors.accent_text"])
        .sub(Sub::Colors),
    e(Page::Prompt, "Colors", "Segment background", "bar background classic segment primary surface gray")
        .keys(&["prompt.colors.segment"])
        .sub(Sub::Colors),
    e(Page::Prompt, "Colors", "Second segment color", "secondary surface tonal background alternating")
        .keys(&["prompt.colors.surface"])
        .sub(Sub::Colors),
    e(Page::Prompt, "Colors", "Separator color", "classic separator").keys(&["prompt.colors.separator"]).sub(Sub::Colors),
    e(Page::Prompt, "Colors", "Text on segments", "segments rainbow foreground").keys(&["prompt.colors.segment_text"]).sub(Sub::Colors),
    e(Page::Prompt, "Colors", "Frame and line across the gap", "frame connection fill color").keys(&["prompt.colors.frame"]).sub(Sub::Colors),
    e(Page::Prompt, "Directory", "Folders shown", "path truncate length cwd")
        .keys(&["prompt.directory.truncation_length"])
        .sub(Sub::Directory),
    e(Page::Prompt, "Directory", "Cut folders", "abbreviate fish shorten path").keys(&["prompt.directory.abbreviate"]).sub(Sub::Directory),
    e(Page::Prompt, "Directory", "Start at the repository", "git repo root truncate")
        .keys(&["prompt.directory.truncate_to_repo"])
        .sub(Sub::Directory),
    e(Page::Prompt, "Directory", "Highlight the repository", "git repo root bold anchor")
        .keys(&["prompt.directory.repo_root"])
        .sub(Sub::Directory),
    e(Page::Prompt, "Directory", "Lock on read-only folders", "read only lock permission")
        .keys(&["prompt.directory.read_only"])
        .sub(Sub::Directory),
    e(Page::Prompt, "Directory", "Home folder as", "home tilde symbol").keys(&["prompt.directory.home_symbol"]).sub(Sub::Directory),
    e(Page::Prompt, "Directory", "Cut folders as", "truncation symbol ellipsis")
        .keys(&["prompt.directory.truncation_symbol"])
        .sub(Sub::Directory),
    e(Page::Prompt, "Directory", "Directory color", "path color cwd").keys(&["prompt.modules.directory"]).sub(Sub::Directory),
    e(Page::Prompt, "Directory", "Path replacements", "substitutions alias rename path")
        .keys(&["prompt.directory.substitutions"])
        .sub(Sub::Directory),
    e(Page::Prompt, "Prompt character", "After success", "character symbol arrow chevron")
        .keys(&["prompt.character.success"])
        .sub(Sub::Character),
    e(Page::Prompt, "Prompt character", "After failure", "character symbol error").keys(&["prompt.character.error"]).sub(Sub::Character),
    e(Page::Prompt, "Prompt character", "In vi command mode", "character vim vicmd normal mode")
        .keys(&["prompt.character.vicmd"])
        .sub(Sub::Character),
    e(Page::History, "Saving", "Commands to keep", "size length histsize").keys(&["history.size"]),
    e(Page::History, "Saving", "Skip duplicates", "dedupe repeat").keys(&["history.ignore_duplicates"]),
    e(Page::History, "Saving", "Skip commands starting with a space", "secret ignore space private").keys(&["history.ignore_space"]),
    e(Page::History, "Saving", "Share between running shells", "sync share tabs").keys(&["history.share_between_sessions"]),
    e(Page::History, "Search", "Fuzzy history search", "ctrl+r fzf history search ctrl+t alt+c files").keys(&["plugins.fzf.enabled"]),
    e(Page::History, "Search", "Fuzzy Tab completion", "fzf-tab completion menu tab").keys(&["plugins.fzf-tab.enabled"]),
    e(Page::History, "Search", "Previews in Tab completion", "fzf-tab preview eza bat").keys(&["plugins.fzf-tab.settings.previews"]),
    e(
        Page::Troubleshooting,
        "Settings files",
        "Problems in the settings",
        "problems errors invalid warnings issues copy report profile diagnostics",
    ),
    e(Page::Troubleshooting, "Overrides", "Overrides", "environment variables goatty_ env override diagnostics"),
    e(Page::Troubleshooting, "Shell", "Startup time", "slow startup speed doctor status diagnostics"),
    e(Page::Troubleshooting, "Shell", "Configuration", "generation doctor status zdotdir diagnostics"),
    e(
        Page::Troubleshooting,
        "Shell",
        "Program",
        "doctor status setup features installed missing tools starship fzf fd bat eza diagnostics",
    ),
    e(Page::Backup, "Export and import", "Export a profile", "backup save file share profile"),
    e(Page::Backup, "Export and import", "Import a profile", "restore load file share profile"),
    e(
        Page::Backup,
        "Earlier versions of your shell settings",
        "Earlier versions",
        "rollback roll back go back generations generation undo name changes diff what changed history profile",
    ),
    e(Page::Backup, "Where the files are", "Appearance, keyboard, tabs and hosts", "settings.json config file path profile"),
    e(Page::Backup, "Reset", "Reset this computer's settings", "defaults factory reset profile appearance shortcuts workspace"),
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
        .filter(|p| all(&format!("{} {} {} {}", p.title_for(windows), p.title(), p.summary_for(windows), p.keywords())))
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
                if e.page == Page::Prompt {
                    self.prompt.sub = e.sub.unwrap_or_default();
                }
                self.highlight = Some((e.label.into(), Instant::now()));
            }
            Hit::Page(p) => self.go(*p, cx),
            Hit::Action(label, _) => {
                self.go(Page::Keyboard, cx);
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
                row(ui, label).icon(Icon::Keyboard).desc(format!("Keyboard › {group}")).on_click(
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
        assert!(labels("accent").contains(&"Light and dark"));
        assert!(labels("import theme").contains(&"Light and dark"));
        assert!(labels("cursor blink").contains(&"Blinking"));
        assert!(labels("starship").contains(&"My own starship.toml"));
        assert!(labels("connection line").contains(&"Line across the gap"));
        assert!(labels("heads").contains(&"Segment end"));
        assert!(labels("gui font").contains(&"Interface font"));
        assert!(labels("typo").contains(&"Suggest a fix for mistyped commands"));
        assert!(labels("nano").contains(&"Editor"));
        assert!(labels("focus follows mouse").contains(&"Focus follows mouse"));
        assert!(labels("sloppy").contains(&"Focus follows mouse"));
        assert!(labels("zzzz").is_empty());
    }

    #[test]
    fn keys_name_real_settings() {
        use goatty_config::{ClientSettings, HostSettings, store::is_known_key};
        for e in INDEX {
            for k in e.keys {
                let known = if e.host { is_known_key::<HostSettings>(k) } else { is_known_key::<ClientSettings>(k) };
                assert!(known, "{}: {k}", e.label);
            }
        }
        assert_eq!(entry_for(false, "terminal.padding.top").map(|e| e.label), Some("Padding"));
        assert_eq!(entry_for(false, "font.ui_family").map(|e| e.label), Some("Interface font"));
        assert_eq!(entry_for(true, "prompt.style").map(|e| (e.page, e.label)), Some((Page::Prompt, "Look")));
        assert_eq!(entry_for(false, "tabs.style").map(|e| (e.page, e.label)), Some((Page::Appearance, "Style")));
        // A host setting in a host section on a page for this computer.
        assert_eq!(entry_for(true, "restore.sessions").map(|e| (e.page, e.label)), Some((Page::Tabs, "Reopen tabs")));
        assert!(entry_for(false, "restore.sessions").is_none());
        assert_eq!(entry_for(false, "plugins.notify_updates").map(|e| e.page), Some(Page::Notifications));
        assert_eq!(entry_for(false, "commands.custom.lazygit").map(|e| e.page), Some(Page::Commands));
        assert_eq!(entry_for(false, "keyboard.ctrl_backspace").map(|e| e.page), Some(Page::Keyboard));
        assert_eq!(entry_for(false, "paste.middle_click").map(|e| e.page), Some(Page::Mouse));
        assert_eq!(entry_for(false, "ssh.hosts.2").map(|e| (e.page, e.label)), Some((Page::Hosts, "Your hosts")));
        assert!(entry_for(false, "keybindings.ctrl-k").is_none());
        assert!(entry_for(false, "").is_none());

        // Case-insensitive lookups for `goatty://settings` links.
        assert_eq!(entry_for_page(Page::Mouse, "LINKS.OPEN_ON").map(|e| e.label), Some("Open links"));
        assert!(entry_for_page(Page::Appearance, "links.open_on").is_none());
        assert_eq!(entry_for_key("Prompt.Style").map(|e| (e.page, e.label)), Some((Page::Prompt, "Look")));
        assert!(entry_for_key("no.such.key").is_none());
    }

    /// Every setting has exactly one home: no two rows edit the same key.
    #[test]
    fn every_setting_has_one_row() {
        let mut seen = std::collections::HashMap::new();
        for e in INDEX {
            for k in e.keys {
                if let Some(other) = seen.insert((e.host, *k, e.platform as u8), e.label) {
                    panic!("{k} is on {other} and on {}", e.label);
                }
            }
        }
    }

    #[test]
    fn old_page_names_still_find_things() {
        let has_page = |q: &str, p: Page| search(q).iter().any(|h| matches!(h, Hit::Page(x) if *x == p));
        assert!(has_page("workspace", Page::Tabs));
        assert!(has_page("terminal", Page::Mouse));
        assert!(has_page("shortcuts", Page::Keyboard));
        assert!(has_page("profile", Page::Backup));
        assert!(has_page("diagnostics", Page::Troubleshooting));
        assert!(has_page("path", Page::Environment));
        assert!(has_page("dotfiles", Page::Shell));
        assert!(has_page("import", Page::Environment));
        let labels = |q: &str| {
            search(q)
                .into_iter()
                .filter_map(|h| match h {
                    Hit::Setting(e) => Some(e.label),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(labels("workspace").contains(&"What opens"));
        assert!(labels("workspace").contains(&"Style"));
        assert!(labels("profile").contains(&"Export a profile"));
        assert!(labels("reboot").contains(&"Reopen tabs"));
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
        assert!(labels("managed", true).contains(&"Use goatty's setup for PowerShell"));
        assert!(!labels("managed", true).contains(&"Use goatty's setup for zsh"));
        assert!(labels("managed", false).contains(&"Use goatty's setup for zsh"));
        assert!(!labels("managed", false).contains(&"Use goatty's setup for PowerShell"));
        assert!(labels("profile", true).contains(&"Also run your PowerShell $PROFILE"));
        assert!(labels("import", true).contains(&"Bring in what your profile sets up"));
        assert!(labels("import", false).contains(&"Bring in what your startup files set up"));
        assert!(!labels("zprofile", true).contains(&"Use ~/.zshenv and ~/.zprofile"));
        assert!(!labels("zshrc", true).contains(&"Also run ~/.zshrc"));
        // The Dotfiles page (Windows: "Shell profile") went into Shell and Environment (#529).
        assert_eq!(Page::from_name("shell profile"), Some(Page::Shell));
        assert_eq!(Page::from_name("dotfiles"), Some(Page::Shell));
        assert!(search_for("shell profile", true).iter().any(|h| matches!(h, Hit::Page(Page::Shell))));
        assert!(search_for("dotfiles", true).iter().any(|h| matches!(h, Hit::Page(Page::Shell))));
        assert_eq!(entry_for_key_for("shell.import.skip_vars", false).map(|e| e.page), Some(Page::Environment));
        assert_eq!(entry_for_key_for("shell.import.enabled", false).map(|e| e.page), Some(Page::Shell));
        assert_eq!(entry_for_platform(true, "shell.managed", true).map(|e| e.label), Some("Use goatty's setup for PowerShell"));
        assert_eq!(entry_for_platform(true, "shell.managed", false).map(|e| e.label), Some("Use goatty's setup for zsh"));
        assert_eq!(entry_for_page_for(Page::Shell, "shell.managed", true).map(|e| e.label), Some("Use goatty's setup for PowerShell"));
        assert_eq!(entry_for_key_for("shell.managed", true).map(|e| e.label), Some("Use goatty's setup for PowerShell"));
    }
}
