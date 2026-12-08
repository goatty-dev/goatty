//! The host's shell pages: Shell and History (Prompt is in `prompt.rs`).

use goatty_config::HostSettings;
use goatty_shell::editors::{Editor, Known};
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, px};

use super::kit::{self, group, opt, row, section};
use super::{Page, SettingsWindow, builtin_bool_default};
use crate::ui::controls::{Tone, banner, toggle};
use crate::ui::icons::Icon;
use crate::ui::style::Ui;

/// The built-in plugins the Shell page used to switch, now on Plugins.
const BUILTIN_TOOLS: &[&str] = &["autosuggestions", "syntax-highlighting", "fzf", "fzf-tab", "starship"];

/// The editors the host has, for the Editor dropdown (`shell.editor`, #479).
#[derive(Default)]
pub(super) struct EditorsState {
    /// `None`: not asked yet, or the host can't say (an older goattyd):
    /// every editor is offered.
    list: Option<Vec<Editor>>,
    loading: bool,
    /// "Other…" was picked: the command line field shows before anything is typed.
    custom: bool,
}

impl EditorsState {
    /// Whether the host has `command`; `None` when it isn't known.
    fn installed(&self, command: &str) -> Option<bool> {
        self.list.as_ref().map(|l| l.iter().any(|e| e.command == command && e.path.is_some()))
    }
}

impl SettingsWindow {
    /// Ask the host which editors it has.
    pub(super) fn load_editors(&mut self, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        if self.editors.loading {
            return;
        }
        self.editors.loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { link.editors() }).await;
            let _ = this.update(cx, |v, cx| {
                v.editors.loading = false;
                match result {
                    Ok(list) => v.editors.list = Some(list),
                    // An older goattyd doesn't know: offer them all.
                    Err(e) => log::debug!("the host's editors: {e:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The Shell page's Editor row (and the command line for "Other…").
    fn editor_rows(&self, ui: Ui, h: &HostSettings, windows: bool, off: bool, shell_name: &str, cx: &Context<'_, Self>) -> Vec<AnyElement> {
        let current = h.shell.editor.clone();
        let choice: String = match current.as_deref() {
            _ if self.editors.custom => "custom".into(),
            None => "env".into(),
            Some(c) => Known::of(c).map_or_else(|| "custom".into(), |k| k.command.into()),
        };
        let mut opts = vec![opt("env".to_string(), "From my environment").desc("EDITOR and VISUAL as your environment sets them")];
        for k in Known::offered(windows) {
            let o = opt(k.command.to_string(), k.name);
            opts.push(match self.editors.installed(k.command) {
                Some(false) => o.desc("Not installed").disabled(true),
                _ => o.desc(k.command),
            });
        }
        opts.push(opt("custom".to_string(), "Other…").desc("A command line you type"));
        let this = cx.entity().downgrade();
        let select = self.select("editor", "Editor", opts, &choice, cx, move |c: String, _, cx| {
            let _ = this.update(cx, |v, cx| {
                v.editors.custom = c == "custom";
                if c == "custom" {
                    cx.notify();
                    return;
                }
                v.edit_host(cx, |h| h.shell.editor = (c != "env").then_some(c));
            });
        });
        let mut rows = vec![
            row(ui, "Editor")
                .desc(if off {
                    format!("Only with goatty's managed {shell_name}")
                } else {
                    "What git, crontab -e and editing the command line open (EDITOR, VISUAL)".to_string()
                })
                .disabled(off)
                .control(select)
                .into_any_element(),
        ];
        if choice == "custom" {
            rows.push(
                row(ui, "Editor command")
                    .desc("A program and its arguments; GUI editors need their wait flag. Enter saves")
                    .disabled(off)
                    .below(self.editor_command.clone())
                    .into_any_element(),
            );
        }
        rows
    }

    /// Problems loading the host's settings, shown on top of its pages.
    /// `None` in the second place: nothing to edit (yet).
    pub(super) fn host_status(&self, ui: Ui) -> (Vec<AnyElement>, Option<HostSettings>) {
        let mut notes = Vec::new();
        if let Some(e) = &self.host_error {
            notes.push(
                banner(ui, Tone::Danger, format!("Couldn't load the settings of {}", self.host_label()), vec![e.clone()])
                    .into_any_element(),
            );
            return (notes, None);
        }
        if self.host.is_none() {
            notes.push(
                kit::empty(ui, Icon::Loader, "Loading…", format!("Asking {} for its settings", self.host_label())).into_any_element(),
            );
            return (notes, None);
        };
        // Problems with a setting on this page show on its row.
        let (issues, vars) = self.unshown_host_problems(self.page);
        if !issues.is_empty() {
            notes.push(banner(ui, Tone::Warning, "Some settings couldn't be read", issues).into_any_element());
        }
        if !vars.is_empty() {
            notes.push(
                banner(ui, Tone::Neutral, format!("Overridden on {} by {}", self.host_label(), vars.join(", ")), Vec::new())
                    .into_any_element(),
            );
        }
        (notes, self.host_value().cloned())
    }

    pub(super) fn host_page(&self, ui: Ui, sections: impl FnOnce(&HostSettings) -> Vec<AnyElement>) -> AnyElement {
        let (notes, h) = self.host_status(ui);
        let mut page = div().flex().flex_col().gap(px(28.)).children(notes);
        if let Some(h) = h {
            page = page.children(sections(&h));
        }
        page.into_any_element()
    }

    pub(super) fn shell(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let windows = self.host_is_windows();
        let shell_name = crate::shell_path::managed_shell_name(windows);
        self.host_page(ui, |h| {
            let program = h.shell.program.clone();
            let choice = if windows {
                match program.as_deref() {
                    None => "auto",
                    Some("pwsh.exe" | "pwsh") => "pwsh.exe",
                    Some("powershell.exe" | "powershell") => "powershell.exe",
                    Some("cmd.exe" | "cmd") => "cmd.exe",
                    Some(_) => "custom",
                }
            } else {
                match program.as_deref() {
                    None => "auto",
                    Some("zsh") => "zsh",
                    Some("bash") => "bash",
                    Some("fish") => "fish",
                    Some(_) => "custom",
                }
            };
            // A path to the managed shell (/opt/homebrew/bin/zsh, C:\...\pwsh.exe) counts too.
            let supported = crate::shell_path::is_managed_program(program.as_deref(), windows);
            let z = &h.shell.zsh;
            let ps = &h.shell.powershell;
            let managed = h.shell.managed;
            let hero = group(ui)
                .child(
                    row(ui, format!("goatty's managed {shell_name}"))
                        .icon(Icon::Zap)
                        .desc(if supported {
                            if windows {
                                "Plugins, prompt, history and shell integration in goatty's tabs. Off: plain PowerShell with your own profile"
                            } else {
                                "Plugins, prompt, history and shell integration in goatty's tabs. Off: plain zsh with your own config"
                            }
                        } else if windows {
                            "Only for PowerShell: pick PowerShell or Automatic below to use it"
                        } else {
                            "Only for zsh: pick zsh or Automatic below to use it"
                        })
                        .disabled(!supported)
                        .control(toggle("managed", managed && supported, ui, self.host(cx, |h| h.shell.managed = !h.shell.managed))),
                )
                .child(self.everywhere_row(ui, managed && supported, cx));
            let this = cx.entity().downgrade();
            let program_opts = if windows {
                vec![
                    opt("auto", "Automatic").desc("PowerShell 7 if installed, else Windows PowerShell"),
                    opt("pwsh.exe", "PowerShell 7 (pwsh)"),
                    opt("powershell.exe", "Windows PowerShell (5.1)"),
                    opt("cmd.exe", "Command Prompt (cmd)"),
                    opt("custom", "Other…").desc("A program you name"),
                ]
            } else {
                vec![
                    opt("auto", "Automatic").desc("zsh if it's installed, else your login shell"),
                    opt("zsh", "zsh"),
                    opt("bash", "bash"),
                    opt("fish", "fish"),
                    opt("custom", "Other…").desc("A program you name"),
                ]
            };
            let off = !(managed && supported);
            let program_section = section(ui, "Program")
                .child(row(ui, "Shell").control(self.select(
                    "program",
                    "Shell",
                    program_opts,
                    &choice,
                    cx,
                    move |c: &str, _, cx| {
                        let _ = this.update(cx, |v, cx| {
                            v.edit_host(cx, |h| {
                                h.shell.program = match c {
                                    "auto" => None,
                                    "custom" => {
                                        let built_in: &[&str] = if windows {
                                            &["pwsh.exe", "pwsh", "powershell.exe", "powershell", "cmd.exe", "cmd"]
                                        } else {
                                            &["zsh", "bash", "fish"]
                                        };
                                        let fallback = if windows { "cmd.exe" } else { "/bin/sh" };
                                        h.shell
                                            .program
                                            .clone()
                                            .filter(|p| !built_in.contains(&p.as_str()))
                                            .or(Some(fallback.into()))
                                    }
                                    name => Some(name.into()),
                                }
                            })
                        });
                    },
                )))
                .when_some_child((choice == "custom").then_some(()), |_| {
                    row(ui, "Program to run")
                        .desc("A path or a name on PATH. Enter saves")
                        .below(self.shell_path.clone())
                        .into_any_element()
                })
                .children(self.editor_rows(ui, h, windows, off, shell_name, cx));
            let imp = &h.shell.import;
            let mut used = Vec::new();
            if imp.enabled {
                used.push(if windows { "importing what your profile sets up" } else { "importing what your shell sets up" });
            }
            if windows {
                if ps.user_profile {
                    used.push("your PowerShell $PROFILE");
                }
            } else {
                if z.user_env {
                    used.push("~/.zshenv and ~/.zprofile");
                }
                if z.user_rc {
                    used.push("~/.zshrc");
                }
            }
            let dotfiles = section(ui, if windows { "Your profile" } else { "Your dotfiles" }).child(
                row(ui, Page::Dotfiles.title_for(windows))
                    .icon(Icon::FileText)
                    .desc(if off {
                        format!("Only with goatty's managed {shell_name}")
                    } else if used.is_empty() {
                        if windows {
                            "PATH folders and variables from your PowerShell profile · nothing used".to_string()
                        } else {
                            "PATH folders and variables from your .zshrc or .bashrc · nothing used".to_string()
                        }
                    } else {
                        format!("Using {}", used.join(", "))
                    })
                    .on_click("shell-dotfiles", self.listener_go(cx, Page::Dotfiles)),
            );
            let on = BUILTIN_TOOLS.iter().filter(|id| h.plugin_enabled(id)).count();
            let integration = section(ui, "Integration")
                .child(
                    row(ui, "Shell integration")
                        .desc("Marks prompts and commands (OSC 133) and reports the directory (OSC 7)")
                        .disabled(off)
                        .control(toggle(
                            "integration",
                            if windows { ps.integration } else { z.integration },
                            ui,
                            self.host(cx, move |h| {
                                if windows {
                                    h.shell.powershell.integration = !h.shell.powershell.integration;
                                } else {
                                    h.shell.zsh.integration = !h.shell.zsh.integration;
                                }
                            }),
                        )),
                )
                .child(
                    row(ui, "Suggest a fix for mistyped commands")
                        .desc("Asks before running a close match when a command isn't found")
                        .disabled(off)
                        .control(toggle(
                            "correct-commands",
                            h.shell.correct_commands,
                            ui,
                            self.host(cx, |h| h.shell.correct_commands = !h.shell.correct_commands),
                        )),
                )
                .when_some_child((!windows).then_some(()), |_| {
                    row(ui, "Highlight pasted text")
                        .desc("Shows a paste in reverse video until you press the next key")
                        .disabled(off)
                        .control(toggle(
                            "highlight-paste",
                            z.highlight_paste,
                            ui,
                            self.host(cx, |h| h.shell.zsh.highlight_paste = !h.shell.zsh.highlight_paste),
                        ))
                        .into_any_element()
                })
                .child(
                    row(ui, "Built-in plugins")
                        .icon(Icon::Puzzle)
                        .desc(format!(
                            "Autosuggestions, syntax highlighting, fzf, fzf-tab and Starship · {on} of {} on",
                            BUILTIN_TOOLS.len()
                        ))
                        .on_click("shell-plugins", self.listener_go(cx, Page::Plugins)),
                )
                .child(
                    row(ui, "PATH")
                        .icon(Icon::FolderOpen)
                        .desc(match h.shell.path.len() {
                            0 => "Where the shell looks for programs, and where each folder comes from".to_string(),
                            1 => "1 folder added by goatty · where each folder comes from".to_string(),
                            n => format!("{n} folders added by goatty · where each folder comes from"),
                        })
                        .on_click("shell-path", self.listener_go(cx, Page::Path)),
                );
            let r = &h.restore;
            let back = r.sessions;
            let restore = section(ui, "After a restart")
                .child(
                    row(ui, "Reopen tabs")
                        .desc("When a reboot or crash ended the shells, each tab comes back in its folder")
                        .control(toggle("restore-sessions", back, ui, self.host(cx, |h| h.restore.sessions = !h.restore.sessions))),
                )
                .child(
                    row(ui, "Resume coding agents")
                        .desc(if back {
                            "Claude Code, Codex, OpenCode, Copilot and Antigravity continue their conversation"
                        } else {
                            "Only when tabs reopen"
                        })
                        .disabled(!back)
                        .control(toggle("restore-agents", r.agents && back, ui, self.host(cx, |h| h.restore.agents = !h.restore.agents))),
                )
                .child(
                    row(ui, "Programs to start again")
                        .desc(if back {
                            "With the arguments they had. Anything else isn't started again. Enter saves"
                        } else {
                            "Only when tabs reopen"
                        })
                        .disabled(!back)
                        .below(self.restore_programs.clone()),
                )
                .children(self.agent_hook_rows(ui, back && r.agents, cx))
                .footer("A restart of goattyd keeps the shells and what runs in them; this is for when they ended.");
            vec![
                hero.into_any_element(),
                program_section.into_any_element(),
                dotfiles.into_any_element(),
                integration.into_any_element(),
                restore.into_any_element(),
            ]
        })
    }

    // ---- History -----------------------------------------------------------------

    pub(super) fn history(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        self.host_page(ui, |h| {
            let hs = h.history.clone();
            let mut sizes: Vec<u32> = vec![1_000, 10_000, 100_000, 1_000_000];
            if !sizes.contains(&hs.size) {
                sizes.push(hs.size);
                sizes.sort_unstable();
            }
            let size_opts = sizes.into_iter().map(|n| opt(n, group_digits(n))).collect();
            let this = cx.entity().downgrade();
            let fzf = h.plugin_enabled("fzf");
            let fzf_tab = h.plugin_enabled("fzf-tab");
            let kept =
                section(ui, "Saving")
                    .child(row(ui, "Commands to keep").desc("In memory and in the history file").control(self.select(
                        "hist-size",
                        "Commands to keep",
                        size_opts,
                        &hs.size,
                        cx,
                        move |n, _, cx| {
                            let _ = this.update(cx, |v, cx| v.edit_host(cx, |h| h.history.size = n));
                        },
                    )))
                    .child(row(ui, "Skip duplicates").desc("Don't save a command that repeats the one before").control(toggle(
                        "dups",
                        hs.ignore_duplicates,
                        ui,
                        self.host(cx, |h| h.history.ignore_duplicates = !h.history.ignore_duplicates),
                    )))
                    .child(
                        row(ui, "Skip commands starting with a space").desc("Handy for one-off commands with secrets in them").control(
                            toggle("space", hs.ignore_space, ui, self.host(cx, |h| h.history.ignore_space = !h.history.ignore_space)),
                        ),
                    )
                    .child(row(ui, "Share between running shells").desc("Commands show up in other tabs right away").control(toggle(
                        "share",
                        hs.share_between_sessions,
                        ui,
                        self.host(cx, |h| h.history.share_between_sessions = !h.history.share_between_sessions),
                    )));
            let search = section(ui, "Search")
                .child(
                    row(ui, "Fuzzy history search")
                        .desc("Ctrl+R searches your history with fzf as you type; Ctrl+T picks files, Alt+C directories")
                        .control(toggle("fzf", fzf, ui, self.toggle_plugin(cx, "fzf"))),
                )
                .child(
                    row(ui, "Fuzzy Tab completion")
                        .desc(if fzf { "Tab opens the matches in fzf (fzf-tab)" } else { "Needs fuzzy history search (fzf)" })
                        .disabled(!fzf)
                        .control(toggle("fzf-tab", fzf_tab, ui, self.toggle_plugin(cx, "fzf-tab"))),
                )
                .child(
                    row(ui, "Previews in Tab completion")
                        .desc(if fzf && fzf_tab {
                            "Directories with eza, files with bat (when installed), processes, variables, git"
                        } else {
                            "Needs fuzzy Tab completion"
                        })
                        .disabled(!(fzf && fzf_tab))
                        .control(toggle(
                            "fzf-tab-previews",
                            h.plugin_bool("fzf-tab", "previews", builtin_bool_default("fzf-tab", "previews")),
                            ui,
                            self.toggle_plugin_bool(cx, "fzf-tab", "previews"),
                        )),
                )
                .child(
                    row(ui, "Atuin")
                        .icon(Icon::Puzzle)
                        .desc("History in a database with each command's directory and exit status, synced between machines if you like: a plugin")
                        .on_click("history-plugins", self.listener_go(cx, Page::Plugins)),
                );
            vec![kept.into_any_element(), search.into_any_element()]
        })
    }
}

/// The "Programs to start again" field: names split at commas and spaces.
pub(super) fn parse_programs(text: &str) -> Vec<String> {
    text.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).map(String::from).collect()
}

/// `100000` → `100 000`.
fn group_digits(n: u32) -> SharedString {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{2009}');
        }
        out.push(ch);
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_are_grouped() {
        assert_eq!(group_digits(1_000).as_ref(), "1\u{2009}000");
        assert_eq!(group_digits(100_000).as_ref(), "100\u{2009}000");
        assert_eq!(group_digits(999).as_ref(), "999");
    }
}
