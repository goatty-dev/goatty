//! Questions only the user can answer during a login. The thread that asks
//! waits; the UI shows the question whenever it's ready to.

use parking_lot::Mutex;
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuestionField {
    pub text: String,
    /// Show what's typed (a user name or one-time code).
    pub visible: bool,
}

/// What a program says it needs a key for.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum KeyUse {
    /// To log in somewhere, as this user. The request doesn't say where.
    Login {
        user: String,
    },
    /// To sign something, a commit (`git`) or a file (`file`).
    Signature {
        namespace: String,
    },
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum QuestionKind {
    /// First contact: is this really the computer?
    HostKey {
        algorithm: String,
        fingerprint: String,
        /// Confirmed before with a key of another type.
        known_before: bool,
    },
    /// A password, a one-time code, or whatever the host asks for.
    Login {
        title: String,
        instructions: String,
        fields: Vec<QuestionField>,
        /// The last answer was wrong.
        retry: bool,
        /// The saved password was wrong, and nothing was answered since.
        saved_refused: bool,
        /// The app can save it.
        can_remember: bool,
    },
    /// A program on the host wants to use one of the phone's keys.
    UseKey {
        /// The key's name in the app.
        key: String,
        fingerprint: String,
        purpose: KeyUse,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Question {
    pub id: u64,
    /// The computer being connected to.
    pub host_id: String,
    /// The name of the one that asks: `host_id`'s, or that of a jump host on
    /// the way.
    pub name: String,
    /// Who asks: `user@address`, maybe a jump host on the way.
    pub asker: String,
    pub kind: QuestionKind,
}

/// Who a question comes from: see [`Question`].
pub struct Who {
    pub host_id: String,
    pub name: String,
    pub asker: String,
}

pub struct Answer {
    pub fields: Vec<Zeroizing<String>>,
    pub remember: bool,
}

struct Pending {
    question: Question,
    reply: flume::Sender<Option<Answer>>,
}

#[derive(Default)]
pub struct Questions(Mutex<(u64, Vec<Pending>)>);

impl Questions {
    /// Show a question and wait for its answer; `None`: cancelled.
    pub fn ask(&self, who: Who, kind: QuestionKind, changed: impl Fn()) -> Option<Answer> {
        let (tx, rx) = flume::bounded(1);
        {
            let mut inner = self.0.lock();
            inner.0 += 1;
            let id = inner.0;
            inner.1.push(Pending { question: Question { id, host_id: who.host_id, name: who.name, asker: who.asker, kind }, reply: tx });
        }
        changed();
        let answer = rx.recv().ok().flatten();
        changed();
        answer
    }

    pub fn list(&self) -> Vec<Question> {
        self.0.lock().1.iter().map(|p| p.question.clone()).collect()
    }

    /// `None` cancels. An answer to a question that's gone is ignored.
    pub fn answer(&self, id: u64, answer: Option<Answer>) {
        let mut inner = self.0.lock();
        if let Some(i) = inner.1.iter().position(|p| p.question.id == id) {
            let _ = inner.1.remove(i).reply.send(answer);
        }
    }

    /// Nobody waits for this host anymore.
    pub fn cancel(&self, host_id: &str) {
        self.0.lock().1.retain(|p| p.question.host_id != host_id);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn host_key() -> QuestionKind {
        QuestionKind::HostKey { algorithm: "ssh-ed25519".into(), fingerprint: "SHA256:x".into(), known_before: false }
    }

    fn waiting(q: &Arc<Questions>, host: &'static str) -> std::thread::JoinHandle<Option<bool>> {
        let (tx, rx) = flume::unbounded();
        let q = q.clone();
        let t = std::thread::spawn(move || {
            q.ask(Who { host_id: host.into(), name: host.into(), asker: "me@host".into() }, host_key(), || {
                let _ = tx.send(());
            })
            .map(|a| a.remember)
        });
        rx.recv().unwrap();
        t
    }

    #[test]
    fn answers_reach_who_asked() {
        let q = Arc::new(Questions::default());
        let (a, b) = (waiting(&q, "a"), waiting(&q, "b"));
        let id = |h: &str| q.list().iter().find(|x| x.host_id == h).unwrap().id;
        q.answer(id("b"), Some(Answer { fields: vec![], remember: true }));
        assert_eq!(b.join().unwrap(), Some(true));
        assert_eq!(q.list().len(), 1);
        q.cancel("a");
        assert_eq!(a.join().unwrap(), None);
        q.answer(99, None);
    }
}
