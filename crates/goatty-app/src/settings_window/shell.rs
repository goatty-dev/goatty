//! The host's shell pages: Shell and History (Prompt is in `prompt.rs`,
//! PATH and variables in `environment.rs`).
//!
//! Shell is about the shell itself (#529): *Your shell* (the program,
//! goatty's setup for it, the editor: this host only), *Your existing
//! setup* (what goatty brings in from the user's own startup files, their
//! aliases, and, folded, running those files in goatty's shell: this host
//! only) and *Features* (shared).

use goatty_config::{HostSettings, ImportFrom};
use goatty_shell::editors::{Editor, Known};
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, px};

use super::kit::{self, opt, row, section};
use super::{Page, SettingsWindow, builtin_bool_default};
use crate::toast::{self, Toast};
use crate::ui::controls::{ButtonKind, Tone, banner, button_with, toggle};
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
        self.host_page(ui, |h| {
            let supported = crate::shell_path::is_managed_program(h.shell.program.as_deref(), windows);
            let off = !(h.shell.managed && supported);
            vec![
                self.your_shell(ui, h, windows, supported, cx).into_any_element(),
                self.existing_setup(ui, h, windows, off, cx).into_any_element(),
                self.shell_features(ui, h, windows, off, cx).into_any_element(),
            ]
        })
    }

    /// Your shell (this host only): the program, goatty's setup for it,
    /// using it in other terminals, and the editor.
    fn your_shell(&self, ui: Ui, h: &HostSettings, windows: bool, supported: bool, cx: &Context<'_, Self>) -> kit::Section {
        let shell_name = crate::shell_path::managed_shell_name(windows);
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
        let managed = h.shell.managed;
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
        section(ui, "Your shell")
            .child(row(ui, "Shell").control(self.select("program", "Shell", program_opts, &choice, cx, move |c: &str, _, cx| {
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
                                h.shell.program.clone().filter(|p| !built_in.contains(&p.as_str())).or(Some(fallback.into()))
                            }
                            name => Some(name.into()),
                        }
                    })
                });
            })))
            .when_some_child((choice == "custom").then_some(()), |_| {
                row(ui, "Program to run").desc("A path or a name on PATH. Enter saves").below(self.shell_path.clone()).into_any_element()
            })
            .child(
                row(ui, managed_label(windows))
                    .icon(Icon::Zap)
                    .desc(if supported {
                        if windows {
                            "Plugins, the prompt and history search. Off: your own PowerShell profile, unchanged"
                        } else {
                            "Plugins, the prompt and history search. Off: your own zsh config, unchanged"
                        }
                    } else if windows {
                        "Only for PowerShell: pick PowerShell or Automatic above to use it"
                    } else {
                        "Only for zsh: pick zsh or Automatic above to use it"
                    })
                    .disabled(!supported)
                    .control(toggle("managed", managed && supported, ui, self.host(cx, |h| h.shell.managed = !h.shell.managed))),
            )
            .child(self.everywhere_row(ui, managed && supported, cx))
            .children(self.editor_rows(ui, h, windows, off, shell_name, cx))
    }

    /// Your existing setup (this host only; "Your PowerShell profile" on
    /// Windows): what goatty brings in from the user's own startup files,
    /// their aliases, and (advanced) running those files in goatty's shell.
    fn existing_setup(&self, ui: Ui, h: &HostSettings, windows: bool, off: bool, cx: &Context<'_, Self>) -> kit::Section {
        let shell_name = crate::shell_path::managed_shell_name(windows);
        let imp = &h.shell.import;
        let only = format!("Only with goatty's setup for {shell_name}: turn it on above");
        let this = cx.entity().downgrade();
        let files = |kind: &str| match kind {
            "zsh" => "~/.zshenv, ~/.zprofile, ~/.zshrc",
            _ => "~/.profile, ~/.bash_profile, ~/.bashrc",
        };
        let harvest = self.dotfiles.status.as_ref().and_then(|s| s.harvest.as_ref());
        let see_desc = match harvest {
            Some(hv) => {
                let folders = hv.added_path().len();
                let vars = super::environment::items(hv, h);
                let n_off = vars.iter().filter(|i| !i.on).count() + usize::from(folders > 0 && !super::environment::path_imported(h));
                let mut d = format!("{} and {}", count(folders, "PATH folder"), count(vars.len(), "variable"));
                if n_off > 0 {
                    d.push_str(&format!(" · {n_off} off"));
                }
                d
            }
            None => "Each PATH folder and variable, with its own switch".to_string(),
        };
        let aliases = harvest.map(|hv| {
            let list = goatty_shell::import::offer_aliases(hv, h);
            (list.iter().filter(|a| a.own).count(), list.len())
        });
        let aliases_desc = match aliases {
            Some((_, 0)) => "Every alias your shell defines is in goatty already".to_string(),
            Some((0, n)) => format!("{n} from frameworks and plugins you load; pick the ones you want"),
            Some((own, _)) => format!("{own} of your own to copy into goatty's aliases, once"),
            None => "Copy the ones your startup files define into goatty's aliases, once".to_string(),
        };
        let mut s = section(ui, if windows { "Your PowerShell profile" } else { "Your existing setup" })
            .child(
                row(ui, import_label(windows))
                    .icon(Icon::Download)
                    .desc(if off {
                        only.clone()
                    } else if windows {
                        "The PATH folders and variables your profile sets, without running it in goatty's shell".to_string()
                    } else {
                        "The PATH folders and variables they set, without running them in goatty's shell".to_string()
                    })
                    .disabled(off)
                    .control(toggle("import-on", imp.enabled, ui, self.host(cx, |h| h.shell.import.enabled = !h.shell.import.enabled))),
            )
            .when_some_child((!windows).then_some(()), |_| {
                row(ui, "Startup files to read")
                    .disabled(off)
                    .control(self.select(
                        "import-from",
                        "Startup files to read",
                        vec![
                            opt(ImportFrom::Auto, "Automatic").desc("Your login shell's files: zsh's, or bash's when zsh has none"),
                            opt(ImportFrom::Zsh, "zsh").desc(files("zsh")),
                            opt(ImportFrom::Bash, "bash").desc(files("bash")),
                        ],
                        &imp.from,
                        cx,
                        move |from, _, cx| {
                            let _ = this.update(cx, |v, cx| v.edit_host(cx, |h| h.shell.import.from = from));
                        },
                    ))
                    .into_any_element()
            })
            .child(
                row(ui, "See each folder and variable")
                    .icon(Icon::Variable)
                    .desc(see_desc)
                    .on_click("shell-environment", self.listener_go(cx, Page::Environment)),
            )
            .child(
                row(ui, "Copy your aliases")
                    .icon(Icon::Tag)
                    .desc(aliases_desc)
                    .on_click("import-aliases-go", self.listener_go(cx, Page::Aliases)),
            );
        // Advanced: running the user's files in goatty's shell itself (the
        // import covers what most people need). Unfolded while one is on,
        // so nothing that's in use is hidden.
        let z = &h.shell.zsh;
        let in_use = if windows { h.shell.powershell.user_profile } else { z.user_env || z.user_rc };
        let open = in_use || self.dotfiles.advanced || ADVANCED_ROWS.iter().any(|l| kit::is_focus_row(l));
        if !in_use {
            s = s.child(
                row(ui, if open { "Hide advanced settings" } else { "Show advanced settings" })
                    .desc(if windows {
                        "Run your profile in goatty's shell: most setups only need the import"
                    } else {
                        "Run your startup files in goatty's shell: most setups only need the import"
                    })
                    .on_click(
                        "shell-advanced",
                        cx.listener(|v, _, _, cx| {
                            v.dotfiles.advanced = !v.dotfiles.advanced;
                            cx.notify();
                        }),
                    ),
            );
        }
        if open {
            if windows {
                s = s.child(
                    row(ui, "Also run your PowerShell $PROFILE")
                        .desc(if off {
                            only.clone()
                        } else {
                            "For functions and key bindings the import can't bring. Most profiles load their own prompt".to_string()
                        })
                        .disabled(off)
                        .control(toggle(
                            "user-profile",
                            h.shell.powershell.user_profile,
                            ui,
                            self.host(cx, |h| h.shell.powershell.user_profile = !h.shell.powershell.user_profile),
                        )),
                );
            } else {
                s = s
                    .child(
                        row(ui, "Run ~/.zshenv and ~/.zprofile")
                            .desc(if off { only.clone() } else { "Your environment: PATH, EDITOR, …".to_string() })
                            .disabled(off)
                            .control(toggle("user-env", z.user_env, ui, self.host(cx, |h| h.shell.zsh.user_env = !h.shell.zsh.user_env))),
                    )
                    .child(
                        row(ui, "Also run ~/.zshrc")
                            .desc(if off {
                                only.clone()
                            } else {
                                "For functions and key bindings the import can't bring. Prompts and frameworks it loads are skipped"
                                    .to_string()
                            })
                            .disabled(off)
                            .control(toggle("user-rc", z.user_rc, ui, self.host(cx, |h| h.shell.zsh.user_rc = !h.shell.zsh.user_rc))),
                    );
            }
        }
        s.child(self.additions_row(ui, windows, cx))
    }

    /// Where the user's own additions for goatty's shell go, with a button
    /// that opens the file when the host is this computer.
    fn additions_row(&self, ui: Ui, windows: bool, cx: &Context<'_, Self>) -> AnyElement {
        let desc = if windows {
            r"Functions, key bindings and more for goatty's PowerShell go in %APPDATA%\goatty\profile.ps1"
        } else {
            "Functions, key bindings and more for goatty's zsh go in ~/.config/goatty/zshrc"
        };
        let local = self.link.as_ref().is_some_and(super::HostLink::is_local);
        let mut r = row(ui, "Your own additions").icon(Icon::FileText).desc(if local {
            desc.to_string()
        } else {
            format!("{desc} on {}", self.host_label())
        });
        if local {
            r = r.control(button_with(
                "shell-additions-open",
                Some(Icon::ExternalLink),
                "Open",
                ButtonKind::Ghost,
                ui,
                self.act(cx, move |_, cx| open_additions(windows, cx)),
            ));
        }
        r.into_any_element()
    }

    /// Features (shared): what goatty's shell does in each tab.
    fn shell_features(&self, ui: Ui, h: &HostSettings, windows: bool, off: bool, cx: &Context<'_, Self>) -> kit::Section {
        let shell_name = crate::shell_path::managed_shell_name(windows);
        let z = &h.shell.zsh;
        let ps = &h.shell.powershell;
        let only = format!("Only with goatty's setup for {shell_name}");
        let on = BUILTIN_TOOLS.iter().filter(|id| h.plugin_enabled(id)).count();
        section(ui, "Features")
            .child(
                row(ui, "Shell integration")
                    .desc(if off {
                        only.clone()
                    } else {
                        "Needed to jump between prompts, see a command's output and open new tabs in the same folder".to_string()
                    })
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
                    .desc(if off { only.clone() } else { "Asks before running a close match when a command isn't found".to_string() })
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
                    .desc(if off { only.clone() } else { "Shows a paste in reverse video until you press the next key".to_string() })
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
                    .desc(format!("Autosuggestions, syntax highlighting, fzf, fzf-tab and Starship · {on} of {} on", BUILTIN_TOOLS.len()))
                    .on_click("shell-plugins", self.listener_go(cx, Page::Plugins)),
            )
            .footer("Shell integration marks prompts and commands (OSC 133) and reports the current folder (OSC 7).")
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

/// The rows in Shell's folded advanced part: a search for one unfolds it.
const ADVANCED_ROWS: [&str; 3] = ["Run ~/.zshenv and ~/.zprofile", "Also run ~/.zshrc", "Also run your PowerShell $PROFILE"];

/// The switch for goatty's managed shell.
pub(super) fn managed_label(windows: bool) -> &'static str {
    if windows { "Use goatty's setup for PowerShell" } else { "Use goatty's setup for zsh" }
}

/// The import's main switch (`shell.import.enabled`).
pub(super) fn import_label(windows: bool) -> &'static str {
    if windows { "Bring in what your profile sets up" } else { "Bring in what your startup files set up" }
}

/// `1 PATH folder`, `3 variables`.
fn count(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

/// Open the user's additions file on this computer, made empty first when
/// it isn't there (opening a missing file shows nothing).
fn open_additions(windows: bool, cx: &mut gpui::App) {
    let Some(dirs) = goatty_shell::Dirs::from_env() else {
        toast::show(cx, Toast::error("Can't find goatty's config folder").body("No home directory is set.").key(ADDITIONS_KEY));
        return;
    };
    let path = if windows { dirs.user_ps_profile() } else { dirs.user_zshrc() };
    if !path.exists() {
        let created = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, ""));
        if let Err(e) = created {
            toast::show(cx, Toast::error(format!("Couldn't create {}", path.display())).body(e.to_string()).key(ADDITIONS_KEY));
            return;
        }
    }
    cx.open_with_system(&path);
    toast::show(cx, Toast::info("Opening your additions").body(path.display().to_string()).key(ADDITIONS_KEY));
}

const ADDITIONS_KEY: &str = "shell.additions";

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
