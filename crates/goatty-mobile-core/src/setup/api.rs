//! What the UI can do with a host's setup, and with commands and shortcuts.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use goatty_config::{keys, path_entry_problem_for};
use goatty_plugin::snippets::Pack;

use super::config::AliasDraft;
use super::filling::Filling;
use super::lists::{self, ExpansionCheck, ExpansionDraft, SnippetCheck, SnippetDraft, sentence};
use super::look::{self, PromptSetup};
use super::plugins::{self, PluginOffer, PluginPlan, PluginProgress};
use super::status::{self, AgentHook, FoundAlias, Generation, ShellReport};
use super::{HostConfig, HostSetup, Setup};
use crate::commands::{self, CommandDraft, CommandRow, OpensIn, ShortcutCheck, ShortcutGroup};
use crate::custom::{self, BackupContents, DesktopSettings, ThemeDraft};
use crate::{App, CoreError, Topic};

fn gone(what: &str) -> CoreError {
    CoreError::from(format!("This {what} isn't there anymore."))
}

impl App {
    fn setup_of(&self, host: &str) -> Arc<Setup> {
        self.core.setups.of(&self.core, self.core.conn(host))
    }

    /// Change the app's settings and tell everybody.
    fn edit_settings<T>(&self, f: impl FnOnce(&mut crate::settings::Store) -> Result<T, String>) -> Result<T, CoreError> {
        let done = {
            let mut store = self.core.ctx.settings.write();
            let done = f(&mut store)?;
            store.save()?;
            done
        };
        self.settings_changed();
        Ok(done)
    }

    fn all_commands(&self, host: Option<&str>, pane: Option<u64>) -> Vec<CommandRow> {
        let view = pane.and_then(|id| self.pane(id)).map(|p| p.view());
        let settings = self.core.ctx.settings.read();
        let mut out = commands::custom(settings.client(), view.as_ref());
        if let Some(host) = host {
            let installed = self.setup_of(host).installed();
            out.extend(commands::of_plugins(settings.client(), &installed, view.as_ref()));
        }
        out
    }
}

#[uniffi::export]
impl App {
    /// How a host's shells are set up, as far as it's known.
    /// [`Topic::Setup`] tells when that changes.
    pub fn setup(&self, host: String) -> HostSetup {
        self.setup_of(&host).view()
    }

    /// Every host's whose setup was asked for.
    pub fn setups(&self) -> Vec<HostSetup> {
        self.core.setups.all().iter().map(|s| s.view()).collect()
    }

    /// Read it from the host, in the background.
    pub fn load_setup(&self, host: String) {
        self.setup_of(&host).load(true);
    }

    /// On a host that shares its settings: change it only (`true`), or all of
    /// them. Blocks.
    pub fn set_only_here(&self, host: String, only: bool) -> Result<(), CoreError> {
        self.setup_of(&host).set_only_here(only)
    }

    /// Save again what couldn't be saved.
    pub fn retry_setup(&self, host: String) {
        self.setup_of(&host).retry();
    }

    /// Take the last changes back.
    pub fn undo_setup(&self, host: String) {
        self.setup_of(&host).undo();
    }

    /// The message about the last save isn't needed anymore.
    pub fn setup_seen(&self, host: String) {
        self.setup_of(&host).seen();
    }

    pub fn set_host_config(&self, host: String, config: HostConfig) -> Result<(), CoreError> {
        let s = self.setup_of(&host);
        let windows = s.windows();
        s.edit(|h| config.put(h, windows))
    }

    /// Why `dir` can't be a folder for `PATH` there.
    pub fn path_problem(&self, host: String, dir: String) -> Option<String> {
        path_entry_problem_for(self.setup_of(&host).windows(), dir.trim()).map(sentence)
    }

    // ---- aliases ----

    /// `old`: the name it had. `suffix`: for files by the end of their name.
    pub fn alias_problem(&self, host: String, suffix: bool, old: Option<String>, name: String) -> Option<String> {
        lists::alias_problem(
            &self.setup_of(&host).settings()?,
            suffix,
            old.as_deref(),
            name.trim().trim_start_matches(if suffix { "." } else { "" }),
        )
    }

    pub fn save_alias(&self, host: String, suffix: bool, old: Option<String>, draft: AliasDraft) -> Result<(), CoreError> {
        if let Some(why) = self.alias_problem(host.clone(), suffix, old.clone(), draft.name.clone()) {
            return Err(why.into());
        }
        let name = if suffix { draft.name.trim().trim_start_matches('.') } else { draft.name.trim() }.to_string();
        self.setup_of(&host).edit(|h| {
            let all = if suffix { &mut h.suffix_aliases } else { &mut h.aliases };
            if let Some(old) = old {
                all.remove(&old);
            }
            all.insert(name, draft.alias());
        })
    }

    pub fn delete_alias(&self, host: String, suffix: bool, name: String) -> Result<(), CoreError> {
        self.setup_of(&host).edit(|h| drop(if suffix { h.suffix_aliases.remove(&name) } else { h.aliases.remove(&name) }))
    }

    /// `plugin`: whose it is; empty: the user's.
    pub fn set_alias_on(&self, host: String, suffix: bool, plugin: String, name: String, on: bool) -> Result<(), CoreError> {
        self.setup_of(&host).edit(|h| {
            if plugin.is_empty() {
                let all = if suffix { &mut h.suffix_aliases } else { &mut h.aliases };
                if let Some(a) = all.get_mut(&name) {
                    a.enabled = on;
                }
                return;
            }
            h.edit_plugin(&plugin, |p| switch(if suffix { &mut p.disabled_suffix_aliases } else { &mut p.disabled_aliases }, name, on));
        })
    }

    /// Aliases of the user's own shell that goatty doesn't have. Blocks.
    pub fn found_aliases(&self, host: String) -> Result<Vec<FoundAlias>, CoreError> {
        self.setup_of(&host).found_aliases()
    }

    pub fn take_over_aliases(&self, host: String, aliases: Vec<FoundAlias>) -> Result<(), CoreError> {
        self.setup_of(&host).edit(|h| status::take_over(h, aliases))
    }

    // ---- expansions ----

    /// A plugin's becomes one of the user's own.
    pub fn expansion_draft(&self, host: String, plugin: String, id: String) -> Result<ExpansionDraft, CoreError> {
        let s = self.setup_of(&host);
        let settings = s.settings().ok_or(CoreError::NotConnected)?;
        ExpansionDraft::of(&settings, &s.lists(), &plugin, &id).ok_or_else(|| gone("expansion"))
    }

    pub fn check_expansion(&self, draft: ExpansionDraft) -> ExpansionCheck {
        draft.check()
    }

    pub fn save_expansion(&self, host: String, draft: ExpansionDraft) -> Result<(), CoreError> {
        let mut done = Ok(String::new());
        self.setup_of(&host).edit(|h| done = lists::save_expansion(h, &draft))?;
        done.map(drop).map_err(Into::into)
    }

    pub fn delete_expansion(&self, host: String, id: String) -> Result<(), CoreError> {
        self.setup_of(&host).edit(|h| drop(h.expansions.remove(&id)))
    }

    pub fn set_expansion_on(&self, host: String, plugin: String, id: String, on: bool) -> Result<(), CoreError> {
        self.setup_of(&host).edit(|h| {
            if plugin.is_empty() {
                return enable(h.expansions.get_mut(&id), on);
            }
            h.edit_plugin(&plugin, |p| switch(&mut p.disabled_expansions, id, on));
        })
    }

    // ---- snippets ----

    /// A new one with `line` as its command.
    pub fn new_snippet(&self, line: String) -> SnippetDraft {
        SnippetDraft::new(&line)
    }

    /// A plugin's becomes one of the user's own.
    pub fn snippet_draft(&self, host: String, plugin: String, id: String) -> Result<SnippetDraft, CoreError> {
        let s = self.setup_of(&host);
        let on = s.settings().and_then(|h| h.snippets.get(&id)?.get("enabled")?.as_bool()).unwrap_or(true);
        s.snippet(&plugin, &id).map(|s| SnippetDraft::of(&s, on)).ok_or_else(|| gone("snippet"))
    }

    pub fn check_snippet(&self, host: String, draft: SnippetDraft) -> SnippetCheck {
        let old = self.setup_of(&host).snippet(&draft.from_plugin, &draft.from_id);
        draft.check(old.map(|s| s.snippet).as_ref())
    }

    pub fn save_snippet(&self, host: String, draft: SnippetDraft) -> Result<String, CoreError> {
        let s = self.setup_of(&host);
        let old = s.snippet(&draft.from_plugin, &draft.from_id).map(|s| s.snippet);
        let mut done = Ok(String::new());
        s.edit(|h| done = lists::save_snippet(h, &draft, old.as_ref()))?;
        done.map_err(Into::into)
    }

    pub fn delete_snippet(&self, host: String, id: String) -> Result<(), CoreError> {
        self.setup_of(&host).edit(|h| drop(h.snippets.remove(&id)))
    }

    pub fn set_snippet_on(&self, host: String, id: String, on: bool) -> Result<(), CoreError> {
        self.setup_of(&host).edit(|h| enable(h.snippets.get_mut(&id), on))
    }

    /// The user's snippets and expansions as a file to share.
    pub fn export_snippets(&self, host: String) -> Result<String, CoreError> {
        let h = self.setup_of(&host).settings().ok_or(CoreError::NotConnected)?;
        let snippets = h.snippets.iter().filter_map(|(id, v)| goatty_plugin::snippets::Snippet::from_user(id, v).ok()).collect();
        let expansions = h.expansions.values().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect();
        Ok(Pack { snippets, expansions }.to_toml())
    }

    /// Add those of a file. Returns how many.
    pub fn import_snippets(&self, host: String, text: String) -> Result<u32, CoreError> {
        let pack = Pack::from_toml(&text).map_err(|_| CoreError::from("This isn't a file with goatty's snippets.".to_string()))?;
        let mut n = 0;
        self.setup_of(&host).edit(|h| n = lists::add_pack(h, pack))?;
        Ok(n)
    }

    /// Fill in a snippet and put it into a terminal.
    pub fn fill_snippet(&self, host: String, plugin: String, id: String) -> Result<Arc<Filling>, CoreError> {
        Filling::snippet(self.setup_of(&host), self.core.clone(), &plugin, &id)
    }

    // ---- the prompt ----

    /// Pictures in the app's colors.
    pub fn prompt(&self, host: String) -> Option<PromptSetup> {
        let theme = self.core.ctx.settings.read().theme_colors();
        Some(look::view(&self.setup_of(&host).settings()?, &theme))
    }

    pub fn set_prompt(&self, host: String, key: String, value: String) -> Result<(), CoreError> {
        let theme = self.core.ctx.settings.read().theme_colors();
        self.setup_of(&host).edit(|h| {
            if !look::set(h, &key, &value, &theme) {
                log::warn!("the prompt has no {key} {value}");
            }
        })
    }

    // ---- plugins ----

    pub fn set_plugin_on(&self, host: String, plugin: String, on: bool) -> Result<(), CoreError> {
        self.setup_of(&host).edit(|h| h.edit_plugin(&plugin, |p| p.enabled = on))
    }

    /// `value`: one text, or the entries of a list; `None`: the default.
    pub fn set_plugin_setting(&self, host: String, plugin: String, setting: String, value: Option<Vec<String>>) -> Result<(), CoreError> {
        let s = self.setup_of(&host);
        let p = s.installed().into_iter().find(|p| p.id == plugin).ok_or_else(|| gone("plugin"))?;
        let mut done = Ok(());
        s.edit(|h| done = plugins::set(h, &p, &setting, value.as_deref()))?;
        done.map_err(Into::into)
    }

    /// Every setting as the plugin has it.
    pub fn reset_plugin(&self, host: String, plugin: String) -> Result<(), CoreError> {
        self.setup_of(&host).edit(|h| h.edit_plugin(&plugin, |p| p.settings.clear()))
    }

    /// Keep a secret on the host, for the plugin only; `None` forgets it.
    /// Blocks, like those below.
    pub fn set_plugin_secret(&self, host: String, plugin: String, setting: String, value: Option<String>) -> Result<(), CoreError> {
        self.setup_of(&host).set_secret(plugin, setting, value)
    }

    /// What the registries have for this host.
    pub fn plugin_offers(&self, host: String, refresh: bool) -> Result<Vec<PluginOffer>, CoreError> {
        self.setup_of(&host).offers(refresh)
    }

    /// What installing or updating it does.
    pub fn plan_plugin(&self, host: String, plugin: String) -> Result<PluginPlan, CoreError> {
        self.setup_of(&host).plan(plugin)
    }

    /// After the user agreed. Returns when it's done.
    pub fn install_plugin(&self, host: String, plan: PluginPlan) -> Result<(), CoreError> {
        self.setup_of(&host).install(plan)
    }

    pub fn plugin_installs(&self, host: String) -> Result<HashMap<String, PluginProgress>, CoreError> {
        self.setup_of(&host).installs()
    }

    pub fn cancel_plugin(&self, host: String, plugin: String) -> Result<(), CoreError> {
        self.setup_of(&host).cancel_install(plugin)
    }

    pub fn uninstall_plugin(&self, host: String, plugin: String) -> Result<(), CoreError> {
        self.setup_of(&host).uninstall(plugin)
    }

    // ---- looking after it ----

    pub fn shell_report(&self, host: String) -> Result<ShellReport, CoreError> {
        self.setup_of(&host).shell_report()
    }

    /// Put what one of goatty's own plugins uses on the host. Takes as long as the download there.
    pub fn install_tool(&self, host: String, plugin: String) -> Result<(), CoreError> {
        self.setup_of(&host).install_tool(&plugin)
    }

    /// The user saw the offer to install them.
    pub fn tools_offered(&self, host: String) -> Result<(), CoreError> {
        self.setup_of(&host).tools_offered()
    }

    /// The coding agents set up on the host, and whether each tells goatty its conversation.
    pub fn agent_hooks(&self, host: String) -> Result<Vec<AgentHook>, CoreError> {
        self.setup_of(&host).agent_hooks(None)
    }

    pub fn set_agent_hook(&self, host: String, agent: String, on: bool) -> Result<Vec<AgentHook>, CoreError> {
        self.setup_of(&host).agent_hooks(Some((agent, on)))
    }

    pub fn generations(&self, host: String) -> Result<Vec<Generation>, CoreError> {
        self.setup_of(&host).generations()
    }

    pub fn roll_back(&self, host: String, generation: u32) -> Result<(), CoreError> {
        self.setup_of(&host).roll_back(generation)
    }

    /// Give running shells the new settings too. Returns how many.
    pub fn reload_shells(&self, host: String) -> Result<u32, CoreError> {
        self.setup_of(&host).reload_shells()
    }

    // ---- commands ----

    /// The user's and those of the host's plugins. `pane`: only what fits
    /// what runs there.
    pub fn commands(&self, host: Option<String>, pane: Option<u64>) -> Vec<CommandRow> {
        self.all_commands(host.as_deref(), pane)
    }

    /// Run a command by its action name.
    pub fn fill_command(&self, host: String, action: String) -> Result<Arc<Filling>, CoreError> {
        let (setup, core) = (self.setup_of(&host), self.core.clone());
        if let Some(id) = keys::parse_custom_action(&action) {
            return Filling::custom(setup, core, id);
        }
        let (plugin, id) = keys::parse_plugin_action(&action).ok_or_else(|| gone("command"))?;
        Filling::plugin(setup, core, plugin, id)
    }

    pub fn command_draft(&self, action: String) -> Result<CommandDraft, CoreError> {
        let id = keys::parse_custom_action(&action).ok_or_else(|| gone("command"))?;
        let settings = self.core.ctx.settings.read();
        settings.client().commands.custom.get(id).map(|u| CommandDraft::of(id, u)).ok_or_else(|| gone("command"))
    }

    pub fn command_problem(&self, draft: CommandDraft) -> Option<String> {
        commands::problem(&draft)
    }

    /// Returns its action name.
    pub fn save_command(&self, draft: CommandDraft) -> Result<String, CoreError> {
        let id = self.edit_settings(|s| s.edit_client(|c| commands::save(c, &draft)))?;
        Ok(keys::custom_command_action(&id))
    }

    pub fn delete_command(&self, action: String) -> Result<(), CoreError> {
        let Some(id) = keys::parse_custom_action(&action) else { return Ok(()) };
        self.edit_settings(|s| {
            s.edit_client(|c| commands::delete(c, id));
            s.mobile.keys.forget(&action);
            Ok(())
        })
    }

    /// Where a plugin's command opens.
    pub fn set_command_place(&self, action: String, place: OpensIn) -> Result<(), CoreError> {
        self.edit_settings(|s| {
            s.edit_client(|c| c.commands.open_in.insert(action, place.into()));
            Ok(())
        })
    }

    // ---- shortcuts ----

    /// `host`: with its plugins' commands.
    pub fn shortcuts(&self, host: Option<String>) -> Vec<ShortcutGroup> {
        let rows = self.all_commands(host.as_deref(), None);
        commands::shortcuts(self.core.ctx.settings.read().client(), rows)
    }

    /// What `key` for `action` would mean.
    pub fn check_shortcut(&self, action: String, key: String) -> ShortcutCheck {
        commands::check_shortcut(self.core.ctx.settings.read().client(), &action, &key)
    }

    pub fn set_shortcut(&self, action: String, key: String, on: bool) -> Result<(), CoreError> {
        self.edit_settings(|s| {
            s.edit_client(|c| commands::set_shortcut(c, &action, &key, on));
            Ok(())
        })
    }

    /// goatty's own keys for it; `None`: for everything.
    pub fn reset_shortcuts(&self, action: Option<String>) -> Result<(), CoreError> {
        self.edit_settings(|s| {
            s.edit_client(|c| match action {
                Some(a) => keys::reset_action(&mut c.keybindings, &a),
                None => c.keybindings.clear(),
            });
            Ok(())
        })
    }

    /// How goatty writes a key press: `ctrl-shift-t`.
    pub fn spell_key(&self, key: crate::input::KeyInput) -> Option<String> {
        crate::chord::spell(&key)
    }

    // ---- themes ----

    /// To change it. One of goatty's becomes a copy.
    pub fn theme_draft(&self, id: String) -> Result<ThemeDraft, CoreError> {
        self.core.ctx.settings.read().theme_draft(&id).ok_or_else(|| gone("theme"))
    }

    pub fn save_theme(&self, draft: ThemeDraft) -> Result<String, CoreError> {
        self.edit_settings(|s| s.save_theme(&draft))
    }

    pub fn delete_theme(&self, id: String) -> Result<(), CoreError> {
        self.edit_settings(|s| s.delete_theme(&id))
    }

    /// `name`: the file's, for formats without one. Returns the ids.
    pub fn import_themes(&self, text: String, name: String) -> Result<Vec<String>, CoreError> {
        self.edit_settings(|s| s.import_themes(&text, &name))
    }

    pub fn export_theme(&self, id: String) -> Option<String> {
        self.core.ctx.settings.read().export_theme(&id)
    }

    // ---- backup ----

    /// The app's settings, and those of `host` too.
    pub fn export_settings(&self, host: Option<String>) -> Result<String, CoreError> {
        let host = host.map(|h| self.setup_of(&h).settings().ok_or(CoreError::NotConnected)).transpose()?;
        Ok(self.core.ctx.settings.read().export(host.as_ref()))
    }

    pub fn read_backup(&self, text: String) -> Result<BackupContents, CoreError> {
        custom::contents(&text).map_err(Into::into)
    }

    /// Use a backup's settings instead of the app's, or of a host's.
    pub fn restore_settings(&self, text: String, app: bool, host: Option<String>) -> Result<(), CoreError> {
        if app {
            self.edit_settings(|s| s.import(&text))?;
        }
        if let Some(host) = host {
            let s = self.setup_of(&host);
            let now = s.settings().ok_or(CoreError::NotConnected)?;
            if let Some(new) = custom::host_part(&text, &now)? {
                s.edit(|h| *h = new)?;
            }
        }
        Ok(())
    }

    /// goatty's settings on a computer, to use them here. Blocks, like the
    /// next one.
    pub fn look_at_desktop(&self, host: String) -> Result<DesktopSettings, CoreError> {
        let (c, themes) = custom::desktop(&*self.setup_of(&host).link()?)?;
        let own = themes.iter().find(|(id, _)| *id == c.theme.name).map(|(_, t)| t.name.clone());
        let name = own.or_else(|| goatty_config::find_theme(&c.theme.name).map(|t| t.name.to_string()));
        Ok(DesktopSettings {
            theme: name.unwrap_or(c.theme.name),
            shortcuts: c.keybindings.len() as u32,
            commands: c.commands.custom.len() as u32,
        })
    }

    pub fn use_desktop(&self, host: String, theme: bool, shortcuts: bool, commands: bool) -> Result<(), CoreError> {
        let (c, themes) = custom::desktop(&*self.setup_of(&host).link()?)?;
        self.edit_settings(|s| {
            s.take_desktop(c, themes, theme, shortcuts, commands);
            Ok(())
        })?;
        self.core.ctx.changed(Topic::Hosts);
        Ok(())
    }
}

/// `off` lists what's off.
fn switch(off: &mut BTreeSet<String>, name: String, on: bool) {
    if on {
        off.remove(&name);
    } else {
        off.insert(name);
    }
}

/// `enabled` of one of the user's own; only `false` is written.
fn enable(entry: Option<&mut serde_json::Value>, on: bool) {
    if let Some(o) = entry.and_then(|v| v.as_object_mut()) {
        if on {
            o.remove("enabled");
        } else {
            o.insert("enabled".into(), false.into());
        }
    }
}
