//! One host's part of the open workspace, kept in step with goattyd.
//!
//! The phone changes its own copy ([`Slice::mine`]) at once and saves it on
//! the revision it last knew ([`Slice::next_save`]). When somebody else saved
//! first, or saves later, the two edits are merged ([`super::saved::merge`]).
//! No network in here: the caller sends what [`Slice::next_save`] says and
//! tells [`Slice::saved`] what became of it.

use std::collections::HashSet;

use goatty_proto::{SaveOutcome, SessionId, WorkspaceId, WorkspaceLayout};

use super::saved::{self, Layout};

#[derive(Debug, Clone, Default)]
pub struct Slice {
    pub id: WorkspaceId,
    pub revision: u64,
    /// The layout goattyd has as `revision`.
    base: Layout,
    /// What the phone shows.
    pub mine: Layout,
    /// What's on its way to goattyd.
    saving: Option<Layout>,
    /// Somebody's newer layout, waiting for our save to be answered.
    pending: Option<WorkspaceLayout>,
    /// goattyd refused this one: not again until it changes.
    rejected: Option<Layout>,
    /// Sessions the phone took out which goattyd still has on file. They
    /// ended, so its layouts come without them and look as if that was saved.
    /// Another window that got there first would keep them forever.
    owed: HashSet<SessionId>,
}

/// A layout to save.
#[derive(Debug, Clone, PartialEq)]
pub struct Save {
    pub id: WorkspaceId,
    pub base: u64,
    pub layout: Layout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// See [`Slice::next_save`] whether there's more to save.
    Continue,
    /// Try again in a moment.
    Retry,
    /// The link is down: it's saved after joining again.
    Wait,
    /// The workspace doesn't exist there (any more).
    Gone,
    /// goattyd said no.
    Refused,
}

/// Why a save has no outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveFailure {
    Disconnected,
    NoReply,
    Refused,
}

fn parse(layout: &WorkspaceLayout) -> Layout {
    let alive: HashSet<SessionId> = layout.sessions.iter().copied().collect();
    Layout::parse(&layout.json, &alive)
}

impl Slice {
    #[cfg(test)]
    pub fn new(layout: &WorkspaceLayout) -> Self {
        let base = parse(layout);
        Self { id: layout.id, revision: layout.revision, mine: base.clone(), base, ..Self::default() }
    }

    /// What was known of a host that isn't connected yet: only to look at.
    pub fn cached(id: WorkspaceId, mine: Layout) -> Self {
        Self { id, base: mine.clone(), mine, ..Self::default() }
    }

    /// Whether goattyd has everything the phone shows.
    pub fn is_saved(&self) -> bool {
        self.saving.is_none() && !self.differs()
    }

    fn differs(&self) -> bool {
        !self.owed.is_empty() || !self.mine.same(&self.base)
    }

    pub fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    pub fn next_save(&mut self) -> Option<Save> {
        if self.saving.is_some() || !self.differs() || self.rejected.as_ref().is_some_and(|r| r.same(&self.mine)) {
            return None;
        }
        self.saving = Some(self.mine.clone());
        Some(Save { id: self.id, base: self.revision, layout: self.mine.clone() })
    }

    pub fn saved(&mut self, result: Result<SaveOutcome, SaveFailure>) -> After {
        let Some(sent) = self.saving.take() else { return After::Continue };
        let after = match result {
            Ok(SaveOutcome::Saved { revision }) => {
                (self.revision, self.base, self.rejected) = (revision, sent, None);
                self.owed.clear();
                After::Continue
            }
            Ok(SaveOutcome::Conflict(theirs)) => {
                self.rebase(&theirs);
                After::Continue
            }
            Ok(SaveOutcome::Gone) => return After::Gone,
            Err(SaveFailure::Disconnected) => return After::Wait,
            Err(SaveFailure::NoReply) => After::Retry,
            Err(SaveFailure::Refused) => {
                self.rejected = Some(sent);
                After::Refused
            }
        };
        // What the save was built on may have been told a second time meanwhile.
        if let Some(theirs) = self.pending.take().filter(|t| t.revision > self.revision) {
            self.rebase(&theirs);
        }
        after
    }

    fn keep_newer(&mut self, theirs: WorkspaceLayout) {
        if self.pending.as_ref().is_none_or(|p| p.revision < theirs.revision) {
            self.pending = Some(theirs);
        }
    }

    /// Somebody else saved. True if the phone shows something else now.
    /// `hold`: not in the middle of a gesture; it comes with [`Self::settle`].
    pub fn remote(&mut self, theirs: WorkspaceLayout, hold: bool) -> bool {
        if theirs.id != self.id || theirs.revision <= self.revision {
            return false;
        }
        if self.saving.is_some() || hold {
            self.keep_newer(theirs);
            return false;
        }
        self.rebase(&theirs)
    }

    /// The gesture is over: take what came meanwhile.
    pub fn settle(&mut self) -> bool {
        if self.saving.is_some() {
            return false;
        }
        self.pending.take().is_some_and(|theirs| theirs.revision > self.revision && self.rebase(&theirs))
    }

    /// Joined again after the link was down. What was on its way is unknown
    /// and simply counts as not saved: merging it with itself changes nothing.
    pub fn rejoined(&mut self, theirs: &WorkspaceLayout) -> bool {
        self.saving = None;
        self.pending = None;
        self.id = theirs.id;
        self.rebase(theirs)
    }

    fn rebase(&mut self, theirs: &WorkspaceLayout) -> bool {
        let layout = parse(theirs);
        let merged = saved::merge(&self.base, &self.mine, &layout);
        let changed = !merged.same(&self.mine);
        let had: HashSet<SessionId> = self.base.sessions().into_iter().collect();
        let have: HashSet<SessionId> = self.mine.sessions().into_iter().collect();
        let still = saved::ended(&theirs.json, &theirs.sessions);
        self.owed = still.into_iter().filter(|s| !have.contains(s) && (had.contains(s) || self.owed.contains(s))).collect();
        (self.base, self.revision, self.mine) = (layout, theirs.revision, merged);
        changed
    }

    /// Nothing left in it, on either side.
    pub fn is_over(&self) -> bool {
        self.is_saved() && self.mine.tabs.is_empty() && self.mine.detached.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::layout::{Direction, Node};
    use crate::workspace::saved::SavedTab;

    /// goattyd's side, as `goatty-daemon/src/workspaces.rs` does it.
    struct Daemon {
        now: WorkspaceLayout,
    }

    impl Daemon {
        fn new(layout: &Layout) -> Self {
            Self { now: WorkspaceLayout { id: 7, revision: 1, json: layout.to_json(), sessions: layout.sessions() } }
        }

        fn save(&mut self, save: &Save) -> SaveOutcome {
            if save.base != self.now.revision {
                return SaveOutcome::Conflict(self.now.clone());
            }
            self.now.revision += 1;
            self.now.json = save.layout.to_json();
            self.now.sessions = save.layout.sessions();
            SaveOutcome::Saved { revision: self.now.revision }
        }

        fn layout(&self) -> Layout {
            parse(&self.now)
        }
    }

    fn tab(id: u64, session: u64) -> SavedTab {
        SavedTab { id, name: None, tree: Node::Leaf(session), floating: vec![], plain: None, detached_at: None }
    }

    fn layout(tabs: &[(u64, u64)]) -> Layout {
        Layout::new(tabs.iter().map(|&(id, s)| tab(id, s)).collect(), vec![])
    }

    fn ids(l: &Layout) -> Vec<u64> {
        l.tabs.iter().map(|t| t.id).collect()
    }

    fn push(slice: &mut Slice, daemon: &mut Daemon) {
        for _ in 0..5 {
            let Some(save) = slice.next_save() else { return };
            let outcome = daemon.save(&save);
            assert_eq!(slice.saved(Ok(outcome)), After::Continue);
        }
        panic!("it never settles");
    }

    #[test]
    fn a_change_is_saved_once() {
        let mut daemon = Daemon::new(&layout(&[(1, 1)]));
        let mut s = Slice::new(&daemon.now);
        assert!(s.next_save().is_none(), "nothing changed");
        s.mine.tabs.push(tab(2, 2));
        let save = s.next_save().unwrap();
        assert!(s.next_save().is_none(), "one at a time");
        // Another edit while the first is on its way.
        s.mine.tabs[0].name = Some("logs".into());
        assert_eq!(s.saved(Ok(daemon.save(&save))), After::Continue);
        assert!(!s.is_saved());
        push(&mut s, &mut daemon);
        assert!(s.is_saved() && daemon.layout().same(&s.mine));
    }

    #[test]
    fn two_clients_edit_at_the_same_time_and_lose_nothing() {
        let mut daemon = Daemon::new(&layout(&[(1, 1), (2, 2)]));
        let (mut phone, mut desktop) = (Slice::new(&daemon.now), Slice::new(&daemon.now));
        phone.mine.tabs.push(tab(3, 3));
        desktop.mine.tabs[0].tree.split(1, 10, Direction::Right);
        desktop.mine.tabs.insert(1, tab(4, 4));
        let (a, b) = (phone.next_save().unwrap(), desktop.next_save().unwrap());
        // The desktop is faster, and the phone hears of it before its own
        // answer arrives.
        desktop.saved(Ok(daemon.save(&b)));
        let news = daemon.now.clone();
        assert!(!phone.remote(news, false), "not while a save is on its way");
        phone.saved(Ok(daemon.save(&a)));
        assert_eq!(ids(&phone.mine), [1, 4, 2, 3]);
        push(&mut phone, &mut daemon);
        assert!(desktop.remote(daemon.now.clone(), false));
        assert!(desktop.mine.same(&phone.mine) && daemon.layout().same(&phone.mine));
        assert_eq!(phone.mine.tabs[0].tree.leaves(), [1, 10]);
    }

    #[test]
    fn old_news_undo_nothing() {
        let mut daemon = Daemon::new(&layout(&[(1, 1)]));
        let mut s = Slice::new(&daemon.now);
        s.mine.tabs.push(tab(2, 2));
        // Somebody else was faster: the answer brings what they saved, and
        // then goattyd tells everybody about it too.
        let theirs = daemon.save(&Save { id: 7, base: 1, layout: layout(&[(1, 1), (3, 3)]) });
        assert_eq!(theirs, SaveOutcome::Saved { revision: 2 });
        let news = daemon.now.clone();
        let save = s.next_save().unwrap();
        s.saved(Ok(daemon.save(&save)));
        let save = s.next_save().unwrap();
        assert!(!s.remote(news.clone(), false));
        s.saved(Ok(daemon.save(&save)));
        assert_eq!((ids(&s.mine), s.is_saved(), s.revision), (vec![1, 2, 3], true, 3));
        assert!(!s.remote(news, false));
        assert_eq!(ids(&s.mine), [1, 2, 3]);
    }

    #[test]
    fn a_closed_tab_stays_closed_for_everybody() {
        let mut daemon = Daemon::new(&layout(&[(1, 1), (2, 2)]));
        let (mut phone, mut desktop) = (Slice::new(&daemon.now), Slice::new(&daemon.now));
        // The phone ends a tab's shell and takes the tab out. Before it can
        // save that, the desktop saves a new tab, still with the old one.
        phone.mine.tabs.remove(1);
        desktop.mine.tabs.push(tab(3, 3));
        push(&mut desktop, &mut daemon);
        // goattyd leaves out what ended.
        daemon.now.sessions.retain(|&s| s != 2);
        let save = phone.next_save().unwrap();
        phone.saved(Ok(daemon.save(&save)));
        assert_eq!((ids(&phone.mine), phone.is_saved()), (vec![1, 3], false));
        push(&mut phone, &mut daemon);
        assert!(phone.is_saved());
        assert!(desktop.remote(daemon.now.clone(), false));
        assert_eq!(ids(&desktop.mine), [1, 3]);
        // What ended by itself elsewhere is nobody's to take out.
        daemon.now.sessions.retain(|&s| s != 3);
        daemon.now.revision += 1;
        phone.remote(daemon.now.clone(), false);
        assert_eq!((ids(&phone.mine), phone.is_saved()), (vec![1], true));
    }

    #[test]
    fn a_lost_answer_doubles_nothing() {
        let mut daemon = Daemon::new(&layout(&[(1, 1)]));
        let mut s = Slice::new(&daemon.now);
        s.mine.tabs.push(tab(2, 2));
        let save = s.next_save().unwrap();
        daemon.save(&save);
        assert_eq!(s.saved(Err(SaveFailure::NoReply)), After::Retry);
        push(&mut s, &mut daemon);
        assert_eq!(ids(&daemon.layout()), [1, 2]);
        // The same with the link gone in between.
        s.mine.tabs.push(tab(3, 3));
        let save = s.next_save().unwrap();
        daemon.save(&save);
        assert_eq!(s.saved(Err(SaveFailure::Disconnected)), After::Wait);
        assert!(!s.rejoined(&daemon.now), "it shows that already");
        assert!(s.is_saved());
        assert_eq!(ids(&s.mine), [1, 2, 3]);
    }

    #[test]
    fn edits_made_offline_survive_joining_again() {
        let mut daemon = Daemon::new(&layout(&[(1, 1), (2, 2)]));
        let mut s = Slice::new(&daemon.now);
        s.mine.tabs[1].name = Some("mine".into());
        let mut desktop = Slice::new(&daemon.now);
        desktop.mine.tabs.remove(0);
        push(&mut desktop, &mut daemon);
        s.rejoined(&daemon.now);
        push(&mut s, &mut daemon);
        assert_eq!((ids(&daemon.layout()), daemon.layout().tabs[0].name.as_deref()), (vec![2], Some("mine")));
    }

    #[test]
    fn a_refused_layout_waits_for_a_change() {
        let daemon = Daemon::new(&layout(&[(1, 1)]));
        let mut s = Slice::new(&daemon.now);
        s.mine.tabs.push(tab(2, 2));
        s.next_save().unwrap();
        assert_eq!(s.saved(Err(SaveFailure::Refused)), After::Refused);
        assert!(s.next_save().is_none());
        s.mine.tabs[0].name = Some("x".into());
        assert!(s.next_save().is_some());
    }

    #[test]
    fn a_gesture_is_not_disturbed() {
        let mut daemon = Daemon::new(&layout(&[(1, 1)]));
        let mut s = Slice::new(&daemon.now);
        let mut desktop = Slice::new(&daemon.now);
        desktop.mine.tabs.push(tab(2, 2));
        push(&mut desktop, &mut daemon);
        assert!(!s.remote(daemon.now.clone(), true));
        assert_eq!(ids(&s.mine), [1]);
        assert!(s.settle());
        assert_eq!(ids(&s.mine), [1, 2]);
        assert!(!s.is_over());
        // Old news changes nothing.
        let old = WorkspaceLayout { revision: 1, ..daemon.now.clone() };
        assert!(!s.remote(old, false));
    }
}
