//! What the user does with tabs, panes and workspaces.

use std::sync::Arc;

use goatty_proto::{SessionId, WorkspaceUid};

use super::catalog::Area;
use super::desk::{Shared, spawn};
use super::layout::{Direction, MinSize};
use super::saved;
use super::tabs::{Open, Placement};
use crate::CoreError;

/// A pane isn't made smaller than this.
const MIN_COLS: f32 = 10.0;
const MIN_ROWS: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

impl From<Side> for Direction {
    fn from(s: Side) -> Self {
        match s {
            Side::Left => Self::Left,
            Side::Right => Self::Right,
            Side::Up => Self::Up,
            Side::Down => Self::Down,
        }
    }
}

/// Something to do in the open workspace. Without `tab`, it's the active one;
/// panes are the focused one.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum WorkspaceAction {
    /// `host`: another one of the workspace's.
    NewTab {
        host: Option<String>,
    },
    SelectTab {
        tab: u64,
    },
    /// From 1.
    SelectIndex {
        index: u32,
    },
    SelectLast,
    /// Forward or back, around the ends.
    StepTab {
        by: i32,
    },
    StepHost {
        by: i32,
    },
    CloseTab {
        tab: Option<u64>,
    },
    DetachTab {
        tab: Option<u64>,
    },
    CloseOthers {
        tab: Option<u64>,
    },
    DetachOthers {
        tab: Option<u64>,
    },
    /// Put away every tab of the active tab's host.
    DetachHost {
        host: Option<String>,
    },
    /// `None`: what was detached last.
    Reattach {
        tab: Option<u64>,
    },
    /// End what a detached tab runs.
    EndDetached {
        tab: u64,
    },
    RenameTab {
        tab: Option<u64>,
        name: Option<String>,
    },
    DuplicateTab {
        tab: Option<u64>,
    },
    MoveTab {
        tab: Option<u64>,
        by: i32,
    },
    /// Bring tab `from` into this one.
    MergeTab {
        from: u64,
        into: Option<u64>,
    },

    FocusPane {
        tab: u64,
        session: u64,
    },
    FocusSide {
        side: Side,
    },
    Split {
        side: Side,
    },
    ClosePane,
    DetachPane,
    Zoom,
    Equalize,
    ResizePane {
        side: Side,
    },
    SwapPane {
        side: Side,
    },
    RotatePanes {
        back: bool,
    },
    /// `None`: into a tab of its own.
    MovePane {
        to: Option<u64>,
    },

    /// `done`: the finger is up. Until then nothing is saved.
    SetDivider {
        tab: u64,
        path: Vec<u32>,
        index: u32,
        fraction: f32,
        done: bool,
    },
    EqualizeSplit {
        tab: u64,
        path: Vec<u32>,
    },
    PlaceFloating {
        tab: u64,
        session: u64,
        area: Area,
        done: bool,
    },

    /// Show or hide the floating panes; makes one if there's none.
    ToggleFloating,
    NewFloating,
    MinimizeFloating,
    /// Float the pane, or put it back between the others.
    FloatPane,
}

/// What one of goatty's actions does here (`goatty-config`'s names). `None`:
/// it needs a question first, or isn't about the workspace.
#[uniffi::export]
pub fn workspace_action(name: &str) -> Option<WorkspaceAction> {
    use WorkspaceAction as A;
    if let Some(n) = name.strip_prefix("select_tab_") {
        return Some(A::SelectIndex { index: n.parse().ok()? });
    }
    let side = |what: &str| {
        Some(match name.strip_prefix(what)? {
            "left" => Side::Left,
            "right" => Side::Right,
            "up" => Side::Up,
            "down" => Side::Down,
            _ => return None,
        })
    };
    if let Some(side) = side("split_") {
        return Some(A::Split { side });
    }
    if let Some(side) = side("focus_pane_") {
        return Some(A::FocusSide { side });
    }
    if let Some(side) = side("resize_pane_") {
        return Some(A::ResizePane { side });
    }
    if let Some(side) = side("swap_pane_") {
        return Some(A::SwapPane { side });
    }
    Some(match name {
        "new_tab" => A::NewTab { host: None },
        "duplicate_tab" => A::DuplicateTab { tab: None },
        "close_tab" => A::CloseTab { tab: None },
        "close_other_tabs" => A::CloseOthers { tab: None },
        "detach_tab" => A::DetachTab { tab: None },
        "detach_other_tabs" => A::DetachOthers { tab: None },
        "detach_host" => A::DetachHost { host: None },
        "reattach_detached" => A::Reattach { tab: None },
        "next_tab" => A::StepTab { by: 1 },
        "previous_tab" => A::StepTab { by: -1 },
        "next_host" => A::StepHost { by: 1 },
        "previous_host" => A::StepHost { by: -1 },
        "select_last_tab" => A::SelectLast,
        "move_tab_left" => A::MoveTab { tab: None, by: -1 },
        "move_tab_right" => A::MoveTab { tab: None, by: 1 },
        "close_pane" => A::ClosePane,
        "detach_pane" => A::DetachPane,
        "toggle_pane_zoom" => A::Zoom,
        "equalize_panes" => A::Equalize,
        "rotate_panes" => A::RotatePanes { back: false },
        "rotate_panes_back" => A::RotatePanes { back: true },
        "move_pane_to_new_tab" => A::MovePane { to: None },
        "toggle_floating_panes" => A::ToggleFloating,
        "new_floating_pane" => A::NewFloating,
        "minimize_floating_pane" => A::MinimizeFloating,
        "toggle_pane_floating" => A::FloatPane,
        _ => return None,
    })
}

fn gone(open: &mut Open, tab: Option<u64>, others: bool) -> Vec<u64> {
    let Some(tab) = tab.or(open.active()) else { return vec![] };
    if others { open.ids().into_iter().filter(|&t| t != tab).collect() } else { vec![tab] }
}

impl Shared {
    fn min_size(&self) -> MinSize {
        let area = self.desk.lock().area();
        MinSize { w: (MIN_COLS / area.cols.max(1) as f32).min(0.5), h: (MIN_ROWS / area.rows.max(1) as f32).min(0.5) }
    }

    /// Change the open workspace; what's changed is saved and shown.
    fn change<T>(self: &Arc<Self>, f: impl FnOnce(&mut Open) -> T) -> Result<T, CoreError> {
        let done = {
            let mut d = self.desk.lock();
            f(d.open.as_mut().ok_or_else(|| CoreError::from("There's no open workspace.".to_string()))?)
        };
        self.settle();
        Ok(done)
    }

    /// The same for what's shared: only where the host takes it.
    fn edit<T>(self: &Arc<Self>, tab: Option<u64>, f: impl FnOnce(&mut Open) -> T) -> Result<T, CoreError> {
        {
            let d = self.desk.lock();
            let open = d.open.as_ref();
            let part = open.and_then(|o| o.tab(tab.or(o.active())?)).map(|(h, _)| h.joined);
            if part == Some(false) {
                return Err(CoreError::NotConnected);
            }
        }
        self.change(f)
    }

    fn end(self: &Arc<Self>, sessions: Vec<(String, SessionId)>) {
        if sessions.is_empty() {
            return;
        }
        let me = self.clone();
        spawn("goatty-end", move || {
            let mut hosts = Vec::new();
            for (host, session) in sessions {
                let conn = me.conn(&host);
                // Ended ones are only still in the layout.
                if let Some(Err(e)) = conn.connection().map(|c| c.kill(session)) {
                    log::info!("ending session {session}: {e:#}");
                }
                if !hosts.contains(&host) {
                    hosts.push(host);
                }
            }
            for host in hosts {
                me.conn(&host).refresh();
            }
        });
    }

    /// The focused pane's folder, if it's on `host`.
    fn folder(&self, host: &str) -> Option<String> {
        let (h, _, s) = self.desk.lock().open.as_ref()?.front()?;
        if h == host { self.pane_of(&h, s)?.view().cwd } else { None }
    }

    fn front(&self) -> Result<(String, u64, SessionId), CoreError> {
        let d = self.desk.lock();
        let open = d.open.as_ref();
        open.and_then(Open::front).ok_or_else(|| CoreError::from("There's no open tab.".to_string()))
    }

    fn floating_place(&self, tab: u64) -> Placement {
        let (width, height) = {
            let s = self.ctx.settings.read();
            let p = &s.client().panes;
            (p.floating_width, p.floating_height)
        };
        let share = |v: f32| (v * 1000.0) as u32;
        Placement::Floating { tab, width: share(width), height: share(height) }
    }

    fn new_floating(self: &Arc<Self>) -> Result<(), CoreError> {
        let (host, tab, _) = self.front()?;
        self.new_session(&host, self.folder(&host), self.floating_place(tab))?;
        Ok(())
    }

    /// Start a program without a shell: beside the focused pane, over it, or
    /// in a tab. Blocks.
    pub fn start_program(
        self: &Arc<Self>,
        host: &str,
        cwd: Option<String>,
        argv: Vec<String>,
        side: Option<Side>,
        floating: bool,
    ) -> Result<(), CoreError> {
        let front = self.front().ok().filter(|f| f.0 == host);
        let place = match (front, side) {
            (Some((_, tab, of)), Some(side)) => Placement::Split { tab, of, dir: side.into() },
            (Some((_, tab, _)), None) if floating => self.floating_place(tab),
            (front, _) => Placement::Tab { after: front.map(|f| f.1) },
        };
        self.new_program(host, cwd, Some(argv), place)?;
        Ok(())
    }

    /// Blocks when it starts a shell.
    pub fn act(self: &Arc<Self>, action: WorkspaceAction) -> Result<(), CoreError> {
        use WorkspaceAction as A;
        let min = self.min_size();
        match action {
            A::NewTab { host } => {
                let front = self.front().ok();
                let host = match host.or_else(|| front.as_ref().map(|f| f.0.clone())) {
                    Some(h) => h,
                    None => {
                        let d = self.desk.lock();
                        let first = d.open.as_ref().and_then(|o| o.hosts.iter().find(|h| h.joined)).map(|h| h.host.clone());
                        first.ok_or(CoreError::NotConnected)?
                    }
                };
                let after = front.filter(|f| f.0 == host).map(|f| f.1);
                self.new_session(&host, self.folder(&host), Placement::Tab { after })?;
            }
            A::DuplicateTab { tab } => {
                let (host, tab, session) = {
                    let d = self.desk.lock();
                    let found = d.open.as_ref().and_then(|o| {
                        let tab = tab.or(o.active())?;
                        Some((o.tab(tab)?.0.host.clone(), tab, o.focused(tab)?))
                    });
                    found.ok_or(CoreError::Cancelled)?
                };
                let cwd = self.pane_of(&host, session).and_then(|p| p.view().cwd);
                self.new_session(&host, cwd, Placement::Tab { after: Some(tab) })?;
            }
            A::Split { side } => {
                let (host, tab, of) = self.front()?;
                self.new_session(&host, self.folder(&host), Placement::Split { tab, of, dir: side.into() })?;
            }
            A::NewFloating => self.new_floating()?,
            A::ToggleFloating => {
                if !self.change(Open::toggle_floating)? {
                    self.new_floating()?;
                }
            }

            A::SelectTab { tab } => drop(self.change(|o| o.select(tab))?),
            A::SelectIndex { index } => drop(self.change(|o| o.ids().get(index.saturating_sub(1) as usize).is_some_and(|&t| o.select(t)))?),
            A::SelectLast => drop(self.change(|o| o.ids().last().is_some_and(|&t| o.select(t)))?),
            A::StepTab { by } => drop(self.change(|o| o.step(by))?),
            A::StepHost { by } => drop(self.change(|o| o.step_host(by))?),
            A::FocusPane { tab, session } => drop(self.change(|o| o.select(tab) && o.focus(tab, session))?),
            A::FocusSide { side } => drop(self.change(|o| o.focus_towards(side.into()))?),
            A::MinimizeFloating => drop(self.change(Open::minimize)?),

            A::CloseTab { tab } => {
                let sessions = self.edit(tab, |o| {
                    let ids = gone(o, tab, false);
                    o.remove_tabs(&ids)
                })?;
                self.end(sessions);
            }
            A::CloseOthers { tab } => {
                let sessions = self.edit(tab, |o| {
                    let ids = gone(o, tab, true);
                    o.remove_tabs(&ids)
                })?;
                self.end(sessions);
            }
            A::DetachTab { tab } => self.edit(tab, |o| {
                let ids = gone(o, tab, false);
                o.detach_tabs(&ids);
            })?,
            A::DetachOthers { tab } => self.edit(tab, |o| {
                let ids = gone(o, tab, true);
                o.detach_tabs(&ids);
            })?,
            A::DetachHost { host } => {
                let host = host.map_or_else(|| self.front().map(|f| f.0), Ok)?;
                self.change(|o| {
                    let ids: Vec<u64> =
                        o.host(&host).filter(|h| h.joined).iter().flat_map(|h| h.slice.mine.tabs.iter().map(|t| t.id)).collect();
                    o.detach_tabs(&ids);
                })?;
            }
            A::Reattach { tab } => {
                if !self.change(|o| o.reattach(tab))? {
                    return Err("There's no detached tab.".to_string().into());
                }
            }
            A::EndDetached { tab } => {
                let sessions = self.change(|o| o.drop_detached(tab))?;
                self.end(sessions);
            }
            A::RenameTab { tab, name } => self.edit(tab, |o| {
                if let Some(t) = tab.or(o.active()) {
                    o.rename_tab(t, name);
                }
            })?,
            A::MoveTab { tab, by } => drop(self.edit(tab, |o| tab.or(o.active()).is_some_and(|t| o.move_tab(t, by)))?),
            A::MergeTab { from, into } => self.edit(into, |o| into.or(o.active()).map_or(Ok(()), |t| o.merge_tab(from, t)))??,

            A::ClosePane => {
                let (host, _, session) = self.front()?;
                self.edit(None, |o| o.remove_sessions(&host, &[session]))?;
                self.end(vec![(host, session)]);
            }
            A::DetachPane => drop(self.edit(None, Open::detach_pane)?),
            A::Zoom => self.change(Open::zoom)??,
            A::Equalize => self.edit(None, |o| o.equalize(None, None))?,
            A::ResizePane { side } => drop(self.edit(None, |o| o.resize(side.into(), min))?),
            A::SwapPane { side } => drop(self.edit(None, |o| o.swap(side.into()))?),
            A::RotatePanes { back } => drop(self.edit(None, |o| o.rotate(back))?),
            A::MovePane { to } => self.edit(None, |o| o.move_pane(to, min))??,
            A::FloatPane => {
                let (w, h) = {
                    let s = self.ctx.settings.read();
                    (s.client().panes.floating_width, s.client().panes.floating_height)
                };
                self.edit(None, |o| o.toggle_pane_floating(w, h, min))??;
            }

            A::SetDivider { tab, path, index, fraction, done } => {
                let path: Vec<usize> = path.into_iter().map(|p| p as usize).collect();
                self.drag(tab, done, |o| o.set_divider(tab, &path, index as usize, fraction, min))?;
            }
            A::EqualizeSplit { tab, path } => {
                let path: Vec<usize> = path.into_iter().map(|p| p as usize).collect();
                self.edit(Some(tab), |o| o.equalize(Some(tab), Some(&path)))?;
            }
            A::PlaceFloating { tab, session, area, done } => self.drag(tab, done, |o| o.place_floating(tab, session, area.into()))?,
        }
        Ok(())
    }

    /// A step of a drag. Others' changes wait until it's over.
    fn drag(self: &Arc<Self>, tab: u64, done: bool, f: impl FnOnce(&mut Open)) -> Result<(), CoreError> {
        self.edit(Some(tab), |o| {
            f(o);
            o.dragging = !done;
            if done {
                let old = o.ids();
                for h in &mut o.hosts {
                    h.slice.settle();
                }
                o.settle_active(&old);
            }
        })
    }

    // ---- whole workspaces ----

    /// Every host's part: (host, goattyd's id).
    fn parts_of(&self, uid: WorkspaceUid) -> Vec<(String, u64)> {
        let ways = self.one_way(None);
        self.ctx.catalog.lock().parts(uid).into_iter().filter(|(h, _)| ways.contains(h)).map(|(h, w)| (h.clone(), w.id)).collect()
    }

    /// Blocks.
    pub fn rename_workspace(self: &Arc<Self>, uid: WorkspaceUid, name: &str) -> Result<(), CoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err("A workspace needs a name.".to_string().into());
        }
        let now = saved::now_ms();
        let mut done = false;
        for (host, id) in self.parts_of(uid) {
            let conn = self.conn(&host);
            if let Some(link) = conn.connection().filter(|c| c.is_connected()) {
                link.rename_workspace(id, name.into(), now)?;
                conn.refresh();
                done = true;
            }
        }
        if !done {
            return Err(CoreError::NotConnected);
        }
        // Hosts that aren't connected hear it when they're joined.
        if let Some(o) = self.desk.lock().open.as_mut().filter(|o| self.is_workspace(o, uid)) {
            (o.name, o.name_updated_at) = (name.into(), now);
        }
        self.ctx.changed(crate::Topic::Workspaces);
        Ok(())
    }

    /// Forget a workspace on all its hosts. `end`: with everything that runs
    /// in it; else that runs on without one. Blocks.
    pub fn close_workspace(self: &Arc<Self>, uid: WorkspaceUid, end: bool) -> Result<(), CoreError> {
        let parts = self.parts_of(uid);
        let mut links = Vec::new();
        for (host, id) in parts {
            let conn = self.conn(&host);
            match conn.connection().filter(|c| c.is_connected()) {
                Some(link) => links.push((conn, link, id)),
                None => return Err(format!("{} isn't connected. Connect it first.", self.host_label(&host)).into()),
            }
        }
        if self.desk.lock().open.as_ref().is_some_and(|o| self.is_workspace(o, uid)) {
            self.leave();
        }
        for (conn, link, id) in links {
            let layout = link.get_workspace(id)?;
            // goattyd keeps one workspace: that one is only emptied.
            let only = link.list_workspaces()?.len() <= 1;
            if let Some(layout) = layout {
                if end {
                    for s in &layout.sessions {
                        if let Err(e) = link.kill(*s) {
                            log::info!("ending session {s}: {e:#}");
                        }
                    }
                }
                if only {
                    let empty = saved::Layout::new(vec![], vec![]);
                    link.save_workspace(saved::new_id(), id, layout.revision, 0, vec![], empty.to_json())?;
                } else if link.list_workspaces()?.iter().any(|w| w.id == id) {
                    link.close_workspace(id)?;
                }
            }
            conn.refresh();
        }
        Ok(())
    }

    /// The workspace after or before the open one, in the order they were
    /// made.
    pub fn neighbor_workspace(&self, by: i32) -> Option<WorkspaceUid> {
        let open = self.desk.lock().open.as_ref().map(|o| o.uid);
        let (open, all) = {
            let catalog = self.ctx.catalog.lock();
            (open.map(|o| catalog.canonical(o)), catalog.order())
        };
        let at = all.iter().position(|u| Some(*u) == open);
        let next = match at {
            Some(at) => (at as i32 + by).rem_euclid(all.len() as i32) as usize,
            None => 0,
        };
        all.get(next).copied().filter(|u| Some(*u) != open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goattys_names_work() {
        for name in ["split_left", "focus_pane_up", "resize_pane_down", "swap_pane_right", "select_tab_8", "rotate_panes_back", "next_host"]
        {
            assert!(workspace_action(name).is_some(), "{name}");
        }
        assert_eq!(workspace_action("select_tab_3"), Some(WorkspaceAction::SelectIndex { index: 3 }));
        assert_eq!(workspace_action("copy"), None);
    }
}
