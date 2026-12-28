//! What the user gets to hear about: agents that wait or finished, and
//! programs that ask for a notification. As goatty's desktop client does it
//! (`goatty-app/src/agent/notify.rs`).

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::Ordering;

use goatty_config::NotifyWhen;
use goatty_proto::SessionId;
use goatty_term::{StatusRecord, StatusState};

use crate::agent::{self, clean};
use crate::now_unix;
use crate::pane::{Pane, ProgramState};
use crate::platform::{Notice, NoticeKind};
use crate::workspace::catalog::uid_text;
use crate::workspace::desk::Shared;

/// Notices to look at again.
const KEEP: usize = 50;
const MAX_TITLE: usize = 80;
const MAX_BODY: usize = 300;

#[derive(Default)]
pub(crate) struct Notices {
    /// Newest first.
    recent: VecDeque<Notice>,
    /// Shown now, by key.
    out: HashSet<String>,
}

/// Whether one goes out, with the app in front or not and the pane on screen
/// or not.
fn applies(when: NotifyWhen, in_front: bool, visible: bool) -> bool {
    match when {
        NotifyWhen::Never => false,
        NotifyWhen::Unfocused => !in_front,
        NotifyWhen::Background => !(in_front && visible),
        NotifyWhen::Always => true,
    }
}

fn key(host: &str, session: SessionId) -> String {
    format!("{host}/{session}")
}

impl Shared {
    pub(crate) fn status(&self, pane: u64, news: Option<&StatusRecord>) {
        let Some(p) = self.panes.lock().iter().find(|p| p.id() == pane).cloned() else { return };
        let waits = p.view().report.is_some_and(|r| r.state == ProgramState::Blocked);
        if !waits {
            self.answered(&p.host.id, p.session());
        }
        let Some(news) = news else { return };
        let on = {
            let s = self.ctx.settings.read();
            let n = &s.client().notifications;
            (n.agent_waiting, n.agent_done)
        };
        let kind = match news.state {
            StatusState::Blocked if on.0 => NoticeKind::Waiting,
            StatusState::Done if on.1 => NoticeKind::Done,
            StatusState::Error if on.1 => NoticeKind::Failed,
            _ => return,
        };
        let title = agent::headline(p.identity(news).as_ref(), news.state, news.kind);
        self.notify(&p, kind, title, agent::details(news, MAX_BODY).unwrap_or_default());
    }

    pub(crate) fn asked(&self, pane: u64, title: &str, body: &str) {
        let Some(p) = self.panes.lock().iter().find(|p| p.id() == pane).cloned() else { return };
        if !self.ctx.settings.read().client().notifications.programs {
            return;
        }
        let (title, body) = (clean(title, MAX_TITLE), clean(body, MAX_BODY));
        // One text only: it's the headline.
        let (title, body) = if title.is_empty() { (body, String::new()) } else { (title, body) };
        if !title.is_empty() {
            self.notify(&p, NoticeKind::Program, title, body);
        }
    }

    fn notify(&self, pane: &Pane, kind: NoticeKind, title: String, body: String) {
        let (host, session) = (pane.host.id.clone(), pane.session());
        let in_front = self.ctx.foreground.load(Ordering::Acquire);
        let (visible, workspace, tab) = {
            let d = self.desk.lock();
            let tab = d.open.as_ref().and_then(|o| o.tab_of(&host, session));
            (
                d.is_visible(&host, session),
                d.open.as_ref().filter(|_| tab.is_some()).map(|o| uid_text(self.ctx.catalog.lock().canonical(o.uid))),
                tab,
            )
        };
        let (in_app, system) = {
            let s = self.ctx.settings.read();
            let n = &s.client().notifications;
            (n.in_app, n.system)
        };
        let notice = Notice {
            key: key(&host, session),
            kind,
            title,
            body,
            host_id: host,
            session,
            workspace,
            tab,
            at: now_unix(),
            in_app: in_front && applies(in_app, in_front, visible),
            system: !in_front && applies(system, in_front, visible),
        };
        {
            let mut n = self.notices.lock();
            n.recent.push_front(notice.clone());
            n.recent.truncate(KEEP);
            if notice.in_app || notice.system {
                n.out.insert(notice.key.clone());
            }
        }
        if notice.in_app || notice.system {
            self.ctx.platform.notice(notice);
        }
    }

    /// The user looks at the pane, or it ended.
    pub(crate) fn notice_seen(&self, host: &str, session: SessionId) {
        let key = key(host, session);
        if self.notices.lock().out.remove(&key) {
            self.ctx.platform.notice_over(key);
        }
    }

    /// What it waited for came, maybe from another device.
    fn answered(&self, host: &str, session: SessionId) {
        let key = key(host, session);
        let over = {
            let mut n = self.notices.lock();
            let waiting = n.recent.iter().find(|n| n.key == key).is_some_and(|n| n.kind == NoticeKind::Waiting);
            waiting && n.out.remove(&key)
        };
        if over {
            self.ctx.platform.notice_over(key);
        }
    }

    pub(crate) fn recent_notices(&self) -> Vec<Notice> {
        self.notices.lock().recent.iter().cloned().collect()
    }

    pub(crate) fn dismiss_notices(&self) {
        let out: Vec<String> = self.notices.lock().out.drain().collect();
        for key in out {
            self.ctx.platform.notice_over(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_as_on_the_desktop() {
        let of = |w| [applies(w, true, true), applies(w, true, false), applies(w, false, false), applies(w, false, true)];
        assert_eq!(of(NotifyWhen::Never), [false; 4]);
        assert_eq!(of(NotifyWhen::Unfocused), [false, false, true, true]);
        assert_eq!(of(NotifyWhen::Background), [false, true, true, true]);
        assert_eq!(of(NotifyWhen::Always), [true; 4]);
    }
}
