//! The open workspace on the phone: its tabs from every host, and what's only
//! this phone's (the active tab, focus, zoom, hidden floating panes). No
//! network: changes go into the hosts' [`Slice`]s, which are saved later.

use std::collections::{HashMap, HashSet};

use goatty_proto::{SessionId, WorkspaceUid};

use super::floating;
use super::layout::{Direction, MinSize, Node, Rect};
use super::saved::{self, SavedFloatingPane, SavedTab};
use super::slice::Slice;

/// How far a resize action moves a divider, as a share of the tab.
const RESIZE_STEP: f32 = 0.05;

/// What the phone remembers of a tab.
#[derive(Debug, Clone, Default)]
pub struct Kept {
    focused: Option<SessionId>,
    /// The split pane that had focus last (a floating one may have it now).
    tiled: Option<SessionId>,
    pub zoomed: bool,
    /// Floating panes put away; `true`: all together.
    hidden: HashMap<SessionId, bool>,
    /// Maximized floating panes, with the place they go back to.
    maximized: HashMap<SessionId, Rect>,
}

/// One host's tabs in the open workspace.
#[derive(Debug, Clone)]
pub struct HostTabs {
    pub host: String,
    pub slice: Slice,
    /// goattyd tells about changes, and takes ours. Otherwise the tabs are
    /// what was there last time.
    pub joined: bool,
    pub joining: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Open {
    pub uid: WorkspaceUid,
    pub name: String,
    pub name_updated_at: u64,
    pub hosts: Vec<HostTabs>,
    active: Option<u64>,
    before: Option<u64>,
    kept: HashMap<u64, Kept>,
    /// A divider or a floating pane is being dragged.
    pub dragging: bool,
}

/// Where a new session goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// A tab of its own; `after`: right behind that one, else at the end.
    Tab {
        after: Option<u64>,
    },
    Split {
        tab: u64,
        of: SessionId,
        dir: Direction,
    },
    Floating {
        tab: u64,
        width: u32,
        height: u32,
    },
}

fn single(session: SessionId) -> SavedTab {
    SavedTab { id: saved::new_id(), name: None, tree: Node::Leaf(session), floating: vec![], plain: None, detached_at: None }
}

/// Take a session out of a tab. False if that leaves nothing of the tab.
fn take_out(tab: &mut SavedTab, session: SessionId) -> bool {
    if tab.floating.iter().any(|f| f.session == session) {
        tab.floating.retain(|f| f.session != session);
        return true;
    }
    if tab.tree == Node::Leaf(session) {
        return match tab.floating.pop() {
            Some(top) => {
                tab.tree = Node::Leaf(top.session);
                true
            }
            None => false,
        };
    }
    tab.tree.remove(session);
    true
}

impl Open {
    pub fn new(uid: WorkspaceUid, name: String, name_updated_at: u64, hosts: Vec<HostTabs>) -> Self {
        let mut me = Self { uid, name, name_updated_at, hosts, ..Self::default() };
        me.settle_active(&[]);
        me
    }

    // ---- looking ----

    pub fn host(&self, host: &str) -> Option<&HostTabs> {
        self.hosts.iter().find(|h| h.host == host)
    }

    pub fn host_mut(&mut self, host: &str) -> Option<&mut HostTabs> {
        self.hosts.iter_mut().find(|h| h.host == host)
    }

    /// Every tab with its host, in the order they're shown.
    pub fn tabs(&self) -> impl Iterator<Item = (&HostTabs, &SavedTab)> {
        self.hosts.iter().flat_map(|h| h.slice.mine.tabs.iter().map(move |t| (h, t)))
    }

    pub fn ids(&self) -> Vec<u64> {
        self.tabs().map(|(_, t)| t.id).collect()
    }

    pub fn tab(&self, id: u64) -> Option<(&HostTabs, &SavedTab)> {
        self.tabs().find(|(_, t)| t.id == id)
    }

    fn tab_mut(&mut self, id: u64) -> Option<&mut SavedTab> {
        self.hosts.iter_mut().flat_map(|h| h.slice.mine.tabs.iter_mut()).find(|t| t.id == id)
    }

    pub fn tab_of(&self, host: &str, session: SessionId) -> Option<u64> {
        self.host(host)?.slice.mine.tabs.iter().find(|t| t.contains_session(session)).map(|t| t.id)
    }

    pub fn active(&self) -> Option<u64> {
        self.active
    }

    pub fn zoomed(&self, tab: u64) -> bool {
        self.kept.get(&tab).is_some_and(|k| k.zoomed)
    }

    pub fn is_hidden(&self, tab: u64, session: SessionId) -> bool {
        self.kept.get(&tab).is_some_and(|k| k.hidden.contains_key(&session))
    }

    /// The pane that has the keyboard in a tab.
    pub fn focused(&self, tab: u64) -> Option<SessionId> {
        let (_, t) = self.tab(tab)?;
        let kept = self.kept.get(&tab);
        let focused = kept.and_then(|k| k.focused).filter(|&s| t.contains_session(s) && !self.is_hidden(tab, s));
        focused.or_else(|| self.tiled(tab))
    }

    /// The split pane that has focus, or had it last.
    fn tiled(&self, tab: u64) -> Option<SessionId> {
        let (_, t) = self.tab(tab)?;
        let kept = self.kept.get(&tab);
        let known = kept.and_then(|k| k.tiled.into_iter().chain(k.focused).find(|&s| t.tree.contains(s)));
        known.or_else(|| t.tree.leaves().first().copied())
    }

    /// The active tab, its host and its focused pane.
    pub fn front(&self) -> Option<(String, u64, SessionId)> {
        let id = self.active?;
        let (h, _) = self.tab(id)?;
        Some((h.host.clone(), id, self.focused(id)?))
    }

    // ---- moving around ----

    pub fn select(&mut self, tab: u64) -> bool {
        if self.tab(tab).is_none() {
            return false;
        }
        if self.active != Some(tab) {
            self.before = self.active;
            self.active = Some(tab);
        }
        true
    }

    /// The next tab, around the end.
    pub fn step(&mut self, by: i32) -> bool {
        let ids = self.ids();
        let Some(at) = self.active.and_then(|a| ids.iter().position(|&i| i == a)) else { return false };
        let next = (at as i32 + by).rem_euclid(ids.len() as i32) as usize;
        next != at && self.select(ids[next])
    }

    /// To the first tab of the next host.
    pub fn step_host(&mut self, by: i32) -> bool {
        let with: Vec<&HostTabs> = self.hosts.iter().filter(|h| !h.slice.mine.tabs.is_empty()).collect();
        let Some(at) = self.active.and_then(|a| with.iter().position(|h| h.slice.mine.tabs.iter().any(|t| t.id == a))) else {
            return false;
        };
        let next = with[(at as i32 + by).rem_euclid(with.len() as i32) as usize];
        let id = next.slice.mine.tabs[0].id;
        with.len() > 1 && self.select(id)
    }

    pub fn focus(&mut self, tab: u64, session: SessionId) -> bool {
        let Some(t) = self.tab_mut(tab).filter(|t| t.contains_session(session)) else { return false };
        let tiled = t.tree.contains(session);
        let kept = self.kept.entry(tab).or_default();
        kept.focused = Some(session);
        kept.hidden.remove(&session);
        if tiled {
            // Zoomed, the tab shows the pane that has focus.
            kept.tiled = Some(session);
        } else {
            self.raise(tab, session);
        }
        true
    }

    fn raise(&mut self, tab: u64, session: SessionId) {
        if let Some(t) = self.tab_mut(tab)
            && let Some(at) = t.floating.iter().position(|f| f.session == session)
            && at + 1 < t.floating.len()
        {
            let f = t.floating.remove(at);
            t.floating.push(f);
        }
    }

    pub fn focus_towards(&mut self, dir: Direction) -> bool {
        let Some((_, tab, from)) = self.front() else { return false };
        let Some((_, t)) = self.tab(tab) else { return false };
        let next = if let Some(f) = t.floating.iter().find(|f| f.session == from) {
            let shown: Vec<_> = t.floating.iter().filter(|f| !self.is_hidden(tab, f.session)).map(|f| (f.session, f.rect())).collect();
            floating::neighbor(&shown, from, dir).or_else(|| {
                let leaves = match self.tiled(tab) {
                    Some(only) if self.zoomed(tab) => vec![(only, Rect::FULL)],
                    _ => t.tree.layout(Rect::FULL).0,
                };
                floating::tiled_beside(f.rect(), dir, &leaves)
            })
        } else {
            t.tree.neighbor(from, dir)
        };
        next.is_some_and(|s| self.focus(tab, s))
    }

    // ---- tabs ----

    /// Put a session in. Returns the tab it's in, which becomes the active one.
    pub fn insert(&mut self, host: &str, session: SessionId, place: Placement) -> Option<u64> {
        if let Some(there) = self.tab_of(host, session) {
            self.select(there);
            self.focus(there, session);
            return Some(there);
        }
        let layout = &mut self.host_mut(host)?.slice.mine;
        let tab = match place {
            Placement::Tab { after } => {
                let tab = single(session);
                let id = tab.id;
                let at = after.and_then(|a| layout.tabs.iter().position(|t| t.id == a)).map_or(layout.tabs.len(), |i| i + 1);
                layout.tabs.insert(at, tab);
                id
            }
            Placement::Split { tab, of, dir } => {
                let t = layout.tabs.iter_mut().find(|t| t.id == tab)?;
                let of = if t.tree.contains(of) { of } else { t.tree.leaves().first().copied()? };
                t.tree.split(of, session, dir);
                self.kept.entry(tab).or_default().zoomed = false;
                tab
            }
            Placement::Floating { tab, width, height } => {
                let t = layout.tabs.iter_mut().find(|t| t.id == tab)?;
                let there: Vec<Rect> = t.floating.iter().map(SavedFloatingPane::rect).collect();
                let rect = floating::cascaded_rect(width as f32 / 1000.0, height as f32 / 1000.0, &there);
                t.floating.push(SavedFloatingPane::from_rect(session, rect));
                tab
            }
        };
        self.select(tab);
        self.focus(tab, session);
        Some(tab)
    }

    /// Take tabs out of the workspace. Their sessions: (host, session).
    pub fn remove_tabs(&mut self, ids: &[u64]) -> Vec<(String, SessionId)> {
        let old = self.ids();
        let mut gone = Vec::new();
        for h in &mut self.hosts {
            h.slice.mine.tabs.retain(|t| {
                let goes = ids.contains(&t.id);
                if goes {
                    gone.extend(t.sessions().into_iter().map(|s| (h.host.clone(), s)));
                }
                !goes
            });
        }
        self.settle_active(&old);
        gone
    }

    /// Put tabs away; their sessions keep running.
    pub fn detach_tabs(&mut self, ids: &[u64]) {
        let (old, now) = (self.ids(), saved::now_ms());
        for h in &mut self.hosts {
            let (go, stay) = std::mem::take(&mut h.slice.mine.tabs).into_iter().partition(|t| ids.contains(&t.id));
            h.slice.mine.tabs = stay;
            let go: Vec<SavedTab> = go;
            h.slice.mine.detached.extend(go.into_iter().map(|t| SavedTab { detached_at: Some(now), ..t }));
        }
        self.settle_active(&old);
    }

    /// Bring a detached tab back, or what was detached last on the active
    /// tab's host.
    pub fn reattach(&mut self, tab: Option<u64>) -> bool {
        let here = self.active.and_then(|a| self.tab(a)).map(|(h, _)| h.host.clone());
        let found = self.hosts.iter_mut().find_map(|h| {
            let ids = match tab {
                Some(id) => h.slice.mine.detached.iter().filter(|t| t.id == id).map(|t| t.id).collect(),
                None if here.is_none() || here.as_ref() == Some(&h.host) => h.slice.mine.last_detached(),
                None => vec![],
            };
            h.slice.mine.undetach(&ids);
            ids.first().copied()
        });
        found.is_some_and(|id| self.select(id))
    }

    /// Forget a detached tab. Its sessions.
    pub fn drop_detached(&mut self, tab: u64) -> Vec<(String, SessionId)> {
        let mut gone = Vec::new();
        for h in &mut self.hosts {
            h.slice.mine.detached.retain(|t| {
                if t.id == tab {
                    gone.extend(t.sessions().into_iter().map(|s| (h.host.clone(), s)));
                }
                t.id != tab
            });
        }
        gone
    }

    pub fn rename_tab(&mut self, tab: u64, name: Option<String>) {
        if let Some(t) = self.tab_mut(tab) {
            t.name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        }
    }

    /// Move a tab among its host's tabs.
    pub fn move_tab(&mut self, tab: u64, by: i32) -> bool {
        let Some(tabs) = self.hosts.iter_mut().map(|h| &mut h.slice.mine.tabs).find(|t| t.iter().any(|t| t.id == tab)) else {
            return false;
        };
        let Some(at) = tabs.iter().position(|t| t.id == tab) else { return false };
        let to = (at as i32 + by).clamp(0, tabs.len() as i32 - 1) as usize;
        let t = tabs.remove(at);
        tabs.insert(to, t);
        to != at
    }

    /// Bring every pane of tab `from` into tab `into`, to the right.
    pub fn merge_tab(&mut self, from: u64, into: u64) -> Result<(), String> {
        let host = |id| self.tab(id).map(|(h, _)| h.host.clone());
        let (Some(a), Some(b)) = (host(from), host(into)) else { return Ok(()) };
        if a != b {
            return Err("Only tabs on the same host can share a tab.".into());
        }
        if from == into {
            return Ok(());
        }
        let focused = self.focused(from);
        let Some(tabs) = self.host_mut(&a).map(|h| &mut h.slice.mine.tabs) else { return Ok(()) };
        let Some(at) = tabs.iter().position(|t| t.id == from) else { return Ok(()) };
        let source = tabs.remove(at);
        if let Some(t) = tabs.iter_mut().find(|t| t.id == into) {
            t.tree.join(source.tree, Direction::Right);
            t.floating.extend(source.floating);
        }
        self.kept.remove(&from);
        self.kept.entry(into).or_default().zoomed = false;
        self.active = Some(into);
        if let Some(s) = focused {
            self.focus(into, s);
        }
        Ok(())
    }

    // ---- panes ----

    /// Sessions that ended, or are to be closed.
    pub fn remove_sessions(&mut self, host: &str, sessions: &[SessionId]) -> bool {
        let old = self.ids();
        let mut changed = false;
        for &s in sessions {
            let next = self.tab_of(host, s).and_then(|tab| Some((tab, self.after_removing(tab, s)?)));
            let Some(h) = self.host_mut(host) else { return false };
            let layout = &mut h.slice.mine;
            for list in [&mut layout.tabs, &mut layout.detached] {
                list.retain_mut(|t| {
                    if !t.contains_session(s) {
                        return true;
                    }
                    changed = true;
                    take_out(t, s)
                });
            }
            if let Some((tab, next)) = next {
                self.focus(tab, next);
            }
        }
        self.settle_active(&old);
        changed
    }

    /// Who gets the focus when `session` leaves `tab`, if it has it now.
    fn after_removing(&self, tab: u64, session: SessionId) -> Option<SessionId> {
        if self.focused(tab) != Some(session) {
            return None;
        }
        let (_, t) = self.tab(tab)?;
        if t.tree.contains(session) {
            let order = t.tree.leaves();
            let at = order.iter().position(|&s| s == session)?;
            let left: Vec<_> = order.into_iter().filter(|&s| s != session).collect();
            return left.get(at.saturating_sub(1)).or(left.first()).copied().or_else(|| t.floating.last().map(|f| f.session));
        }
        let shown = t.floating.iter().rev().find(|f| f.session != session && !self.is_hidden(tab, f.session));
        shown.map(|f| f.session).or_else(|| self.tiled(tab))
    }

    /// Take the focused pane out of its tab and let it run on.
    pub fn detach_pane(&mut self) -> bool {
        let Some((host, tab, session)) = self.front() else { return false };
        if self.tab(tab).is_some_and(|(_, t)| t.sessions().len() == 1) {
            self.detach_tabs(&[tab]);
            return true;
        }
        self.remove_sessions(&host, &[session]);
        let Some(h) = self.host_mut(&host) else { return false };
        h.slice.mine.detached.push(SavedTab { detached_at: Some(saved::now_ms()), ..single(session) });
        true
    }

    /// Move the focused pane into tab `to`, or into a tab of its own.
    pub fn move_pane(&mut self, to: Option<u64>, min: MinSize) -> Result<(), String> {
        let Some((host, from, session)) = self.front() else { return Ok(()) };
        let only = self.tab(from).is_some_and(|(_, t)| t.sessions().len() == 1);
        let place = match to {
            None if only => return Err("It has a tab of its own already.".into()),
            None => Placement::Tab { after: Some(from) },
            Some(to) => {
                let Some((h, t)) = self.tab(to).filter(|(_, t)| t.id != from) else { return Ok(()) };
                if h.host != host {
                    return Err("Panes can only join a tab on the same host.".into());
                }
                let of = self.tiled(to).unwrap_or_default();
                let fits = [Direction::Right, Direction::Down].into_iter().find(|&d| t.tree.can_split(of, d, min));
                Placement::Split { tab: to, of, dir: fits.unwrap_or(Direction::Right) }
            }
        };
        // The new tab's place counts from the old one: put it there first.
        if let Placement::Tab { .. } = place
            && let Some(h) = self.host_mut(&host)
        {
            let tab = single(session);
            let id = tab.id;
            let at = h.slice.mine.tabs.iter().position(|t| t.id == from).map_or(0, |i| i + 1);
            if let Some(t) = h.slice.mine.tabs.iter_mut().find(|t| t.id == from) {
                take_out(t, session);
            }
            h.slice.mine.tabs.insert(at, tab);
            self.kept.entry(from).or_default().zoomed = false;
            self.select(id);
            return Ok(());
        }
        self.remove_sessions(&host, &[session]);
        self.insert(&host, session, place);
        Ok(())
    }

    fn front_tab(&mut self) -> Option<(u64, SessionId, &mut SavedTab)> {
        let (_, tab, session) = self.front()?;
        Some((tab, session, self.tab_mut(tab)?))
    }

    pub fn resize(&mut self, dir: Direction, min: MinSize) -> bool {
        let zoomed = self.active.is_some_and(|a| self.zoomed(a));
        let Some((_, session, t)) = self.front_tab() else { return false };
        if let Some(f) = t.floating.iter_mut().find(|f| f.session == session) {
            *f = SavedFloatingPane::from_rect(session, floating::resize(f.rect(), dir, RESIZE_STEP));
            return true;
        }
        !zoomed && t.tree.resize(session, dir, RESIZE_STEP, min)
    }

    pub fn set_divider(&mut self, tab: u64, path: &[usize], index: usize, fraction: f32, min: MinSize) {
        if let Some(t) = self.tab_mut(tab) {
            t.tree.set_divider(path, index, fraction, min);
        }
    }

    pub fn equalize(&mut self, tab: Option<u64>, path: Option<&[usize]>) {
        if let Some(t) = tab.or(self.active).and_then(|id| self.tab_mut(id)) {
            match path {
                Some(path) => t.tree.equalize_split(path),
                None => t.tree.equalize(),
            }
        }
    }

    pub fn zoom(&mut self) -> Result<(), String> {
        let Some((tab, session, t)) = self.front_tab() else { return Ok(()) };
        if let Some(rect) = t.floating.iter().find(|f| f.session == session).map(SavedFloatingPane::rect) {
            let kept = self.kept.entry(tab).or_default();
            let to = match kept.maximized.remove(&session) {
                Some(before) => before,
                None => {
                    kept.maximized.insert(session, rect);
                    floating::MAXIMIZED
                }
            };
            self.place_floating(tab, session, to);
            return Ok(());
        }
        if matches!(t.tree, Node::Leaf(_)) {
            return Err("There's only one pane in this tab.".into());
        }
        let kept = self.kept.entry(tab).or_default();
        kept.zoomed = !kept.zoomed;
        Ok(())
    }

    pub fn swap(&mut self, dir: Direction) -> bool {
        let Some((_, session, t)) = self.front_tab() else { return false };
        t.tree.neighbor(session, dir).is_some_and(|other| t.tree.swap(session, other))
    }

    pub fn rotate(&mut self, back: bool) -> bool {
        let Some((tab, _, t)) = self.front_tab() else { return false };
        let done = t.tree.rotate(!back);
        self.kept.entry(tab).or_default().zoomed = false;
        done
    }

    // ---- floating panes ----

    /// Show, focus or hide them. False: there's none, so make one.
    pub fn toggle_floating(&mut self) -> bool {
        let Some((tab, focused, t)) = self.front_tab() else { return true };
        let all: Vec<SessionId> = t.floating.iter().map(|f| f.session).collect();
        if all.is_empty() {
            return false;
        }
        let shown: Vec<SessionId> = all.iter().copied().filter(|&s| !self.is_hidden(tab, s)).collect();
        if let Some(&top) = shown.last() {
            if !all.contains(&focused) {
                self.focus(tab, top);
            } else {
                let kept = self.kept.entry(tab).or_default();
                kept.hidden.extend(shown.into_iter().map(|s| (s, true)));
                kept.focused = kept.tiled;
            }
            return true;
        }
        let kept = self.kept.entry(tab).or_default();
        let together: HashSet<SessionId> = kept.hidden.iter().filter(|(_, t)| **t).map(|(s, _)| *s).collect();
        kept.hidden.retain(|s, _| !together.contains(s));
        let top = all.iter().rev().find(|s| together.contains(s)).or(all.last()).copied();
        if let Some(top) = top {
            self.focus(tab, top);
        }
        true
    }

    /// Put the focused floating pane away.
    pub fn minimize(&mut self) -> bool {
        let Some((tab, session, t)) = self.front_tab() else { return false };
        if t.tree.contains(session) {
            return false;
        }
        let next = self.after_removing(tab, session);
        let kept = self.kept.entry(tab).or_default();
        kept.hidden.insert(session, false);
        kept.focused = next;
        true
    }

    /// Float the focused pane, or put a floating one back into the split.
    pub fn toggle_pane_floating(&mut self, width: f32, height: f32, min: MinSize) -> Result<(), String> {
        let Some((tab, session, _)) = self.front_tab() else { return Ok(()) };
        let anchor = self.tiled(tab).unwrap_or_default();
        let Some(t) = self.tab_mut(tab) else { return Ok(()) };
        if let Some(at) = t.floating.iter().position(|f| f.session == session) {
            t.floating.remove(at);
            let fits = [Direction::Right, Direction::Down].into_iter().find(|&d| t.tree.can_split(anchor, d, min));
            t.tree.split(anchor, session, fits.unwrap_or(Direction::Right));
        } else {
            if t.tree == Node::Leaf(session) {
                return Err("The tab's only pane can't float.".into());
            }
            t.tree.remove(session);
            let there: Vec<Rect> = t.floating.iter().map(SavedFloatingPane::rect).collect();
            t.floating.push(SavedFloatingPane::from_rect(session, floating::cascaded_rect(width, height, &there)));
            self.kept.entry(tab).or_default().tiled = None;
        }
        self.kept.entry(tab).or_default().zoomed = false;
        self.focus(tab, session);
        Ok(())
    }

    pub fn place_floating(&mut self, tab: u64, session: SessionId, rect: Rect) {
        if let Some(f) = self.tab_mut(tab).and_then(|t| t.floating.iter_mut().find(|f| f.session == session)) {
            *f = SavedFloatingPane::from_rect(session, floating::sanitize_rect(rect));
        }
    }

    // ---- after changes ----

    /// Keep the active tab valid; `old`: the tabs before the change.
    pub fn settle_active(&mut self, old: &[u64]) {
        let now = self.ids();
        self.kept.retain(|id, _| now.contains(id));
        if self.active.is_some_and(|a| now.contains(&a)) {
            return;
        }
        let near = self.active.and_then(|a| old.iter().position(|&i| i == a)).and_then(|at| {
            let before = old[..at].iter().rev().find(|i| now.contains(i));
            before.or_else(|| old[at..].iter().find(|i| now.contains(i))).copied()
        });
        self.active = self.before.take().filter(|b| now.contains(b)).or(near).or_else(|| now.first().copied());
    }

    /// The sessions every tab shows, by host.
    pub fn sessions(&self) -> Vec<(String, SessionId)> {
        self.tabs().flat_map(|(h, t)| t.sessions().into_iter().map(|s| (h.host.clone(), s))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::saved::Layout;

    fn open(hosts: &[(&str, &[SessionId])]) -> Open {
        let hosts = hosts.iter().map(|(host, sessions)| HostTabs {
            host: (*host).into(),
            slice: Slice::cached(1, Layout::new(sessions.iter().map(|&s| single(s)).collect(), vec![])),
            joined: true,
            joining: false,
        });
        let mut o = Open { uid: WorkspaceUid::MAIN, name: "Main".into(), hosts: hosts.collect(), ..Open::default() };
        o.settle_active(&[]);
        o
    }

    fn shown(o: &Open) -> Vec<Vec<SessionId>> {
        o.tabs().map(|(_, t)| t.sessions()).collect()
    }

    #[test]
    fn tabs_open_close_and_move() {
        let mut o = open(&[("a", &[1, 2]), ("b", &[9])]);
        let ids = o.ids();
        assert_eq!(o.front(), Some(("a".into(), ids[0], 1)));
        o.insert("a", 3, Placement::Tab { after: Some(ids[0]) });
        assert_eq!(shown(&o), [vec![1], vec![3], vec![2], vec![9]]);
        assert_eq!(o.front().unwrap().2, 3);
        assert!(o.step(-1) && o.step(-1));
        assert_eq!(o.front().unwrap().2, 9, "around the end");
        assert!(o.step_host(1));
        assert_eq!(o.front().unwrap().2, 1);
        assert!(o.move_tab(ids[0], 9) && !o.move_tab(ids[0], 1));
        assert_eq!(shown(&o), [vec![3], vec![2], vec![1], vec![9]], "among its host's tabs");
        o.select(ids[2]);
        o.select(ids[0]);
        assert_eq!(o.remove_tabs(&[ids[0]]), [("a".to_string(), 1)]);
        assert_eq!(o.active(), Some(ids[2]), "back to where one was before");
        // The same session again: go there.
        o.insert("a", 2, Placement::Tab { after: None });
        assert_eq!((o.ids().len(), o.front().unwrap().2), (3, 2));
    }

    #[test]
    fn detached_tabs_come_back() {
        let mut o = open(&[("a", &[1, 2])]);
        let ids = o.ids();
        o.detach_tabs(&[ids[0]]);
        assert_eq!((shown(&o), o.front().unwrap().2), (vec![vec![2]], 2));
        assert!(o.reattach(None));
        assert_eq!(o.front().unwrap().2, 1);
        assert!(!o.reattach(None));
        o.detach_tabs(&ids);
        assert_eq!(o.front(), None);
        assert!(o.reattach(Some(ids[1])));
        assert_eq!(shown(&o), [[2]]);
        assert_eq!(o.drop_detached(ids[0]), [("a".to_string(), 1)]);
    }

    #[test]
    fn splits_focus_zoom_and_close() {
        let mut o = open(&[("a", &[1])]);
        let tab = o.ids()[0];
        assert!(o.zoom().is_err());
        o.insert("a", 2, Placement::Split { tab, of: 1, dir: Direction::Right });
        o.insert("a", 3, Placement::Split { tab, of: 2, dir: Direction::Down });
        assert_eq!((shown(&o), o.focused(tab)), (vec![vec![1, 2, 3]], Some(3)));
        assert!(o.focus_towards(Direction::Up) && o.focused(tab) == Some(2));
        assert!(o.focus_towards(Direction::Left) && !o.focus_towards(Direction::Left));
        o.zoom().unwrap();
        assert!(o.zoomed(tab));
        assert!(o.swap(Direction::Right));
        assert_eq!(shown(&o), [[2, 1, 3]]);
        assert!(o.remove_sessions("a", &[1]));
        assert_eq!((shown(&o), o.focused(tab)), (vec![vec![2, 3]], Some(2)));
        o.move_pane(None, MinSize::NONE).unwrap();
        assert_eq!((shown(&o), o.front().unwrap().2), (vec![vec![3], vec![2]], 2));
        assert!(o.move_pane(None, MinSize::NONE).is_err());
        o.move_pane(Some(tab), MinSize::NONE).unwrap();
        assert_eq!((shown(&o), o.active()), (vec![vec![3, 2]], Some(tab)));
        assert!(o.detach_pane());
        assert_eq!((shown(&o), o.hosts[0].slice.mine.detached.len()), (vec![vec![3]], 1));
        assert!(o.remove_sessions("a", &[3]));
        assert_eq!((o.ids().len(), o.active()), (0, None));
    }

    #[test]
    fn tabs_merge_on_one_host_only() {
        let mut o = open(&[("a", &[1, 2]), ("b", &[9])]);
        let ids = o.ids();
        assert!(o.merge_tab(ids[2], ids[0]).is_err());
        o.merge_tab(ids[1], ids[0]).unwrap();
        assert_eq!((shown(&o), o.front().unwrap().2), (vec![vec![1, 2], vec![9]], 2));
    }

    #[test]
    fn floating_panes_toggle_like_the_desktops() {
        let mut o = open(&[("a", &[1])]);
        let tab = o.ids()[0];
        assert!(!o.toggle_floating(), "none yet");
        o.insert("a", 2, Placement::Floating { tab, width: 720, height: 700 });
        o.insert("a", 3, Placement::Floating { tab, width: 720, height: 700 });
        assert_eq!(o.focused(tab), Some(3));
        assert!(o.toggle_floating());
        assert!(o.is_hidden(tab, 2) && o.is_hidden(tab, 3));
        assert_eq!(o.focused(tab), Some(1));
        assert!(o.toggle_floating());
        assert_eq!((o.is_hidden(tab, 2), o.focused(tab)), (false, Some(3)));
        assert!(o.minimize());
        assert_eq!((o.is_hidden(tab, 3), o.focused(tab)), (true, Some(2)));
        o.focus(tab, 1);
        assert!(o.toggle_floating() && o.focused(tab) == Some(2), "it takes the focus first");
        o.toggle_pane_floating(0.7, 0.7, MinSize::NONE).unwrap();
        assert_eq!(o.tab(tab).unwrap().1.tree.leaves(), [1, 2]);
        o.toggle_pane_floating(0.7, 0.7, MinSize::NONE).unwrap();
        assert_eq!((o.tab(tab).unwrap().1.tree.leaves(), o.focused(tab)), (vec![1], Some(2)));
        assert!(o.focus(tab, 1) && o.toggle_pane_floating(0.7, 0.7, MinSize::NONE).is_err());
        // The last split pane goes: a floating one takes its place.
        o.remove_sessions("a", &[1]);
        assert_eq!(o.tab(tab).unwrap().1.tree.leaves().len(), 1);
        assert!(o.focused(tab).is_some());
    }
}
