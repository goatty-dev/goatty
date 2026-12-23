//! One shell and its terminal. The terminal here is the one that counts, as
//! goattyd's is: it answers what programs ask, and a client that comes later
//! gets its contents.

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use goatty_proto::{Frame, ReqId, ServerMsg, SessionId, SessionInfo, TopLineCause, WinSize, encode};
use goatty_ssh::Size;
use goatty_term::{Palette, TermSize, Terminal, TerminalChannels, UiEvent};
use parking_lot::Mutex;

use crate::{Control, Shell, send};

struct Subscriber {
    client: u64,
    out: flume::Sender<Frame>,
}

pub(crate) struct Session {
    id: SessionId,
    term: Terminal,
    channels: TerminalChannels,
    control: Box<dyn Control>,
    /// Typed text and the terminal's answers, in order.
    input: flume::Sender<Vec<u8>>,
    /// Locked while output is fed and sent, so that a snapshot and what
    /// follows it fit together.
    sub: Mutex<Option<Subscriber>>,
    /// Taken by [`Self::run`].
    ends: Mutex<Option<Ends>>,
    /// The app ended it, not the host or the connection.
    killed: AtomicBool,
    created: u64,
}

type Ends = (Box<dyn Read + Send>, Box<dyn Write + Send>, flume::Receiver<Vec<u8>>);

pub(crate) fn ssh_size(s: WinSize) -> Size {
    let t = term_size(s);
    Size {
        cols: t.cols.into(),
        rows: t.rows.into(),
        width: u32::from(t.cols) * u32::from(t.cell_width),
        height: u32::from(t.rows) * u32::from(t.cell_height),
    }
}

fn term_size(s: WinSize) -> TermSize {
    TermSize { cols: s.cols.max(2), rows: s.rows.max(1), cell_width: s.cell_width, cell_height: s.cell_height }
}

impl Session {
    pub fn new(id: SessionId, size: WinSize, shell: Shell) -> Arc<Self> {
        let (term, channels) = Terminal::new(term_size(size), true, Arc::new(Palette::default()));
        let (input, typed) = flume::unbounded();
        Arc::new(Self {
            id,
            term,
            channels,
            control: shell.control,
            input,
            sub: Mutex::new(None),
            ends: Mutex::new(Some((shell.stdout, shell.stdin, typed))),
            killed: AtomicBool::new(false),
            created: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        })
    }

    /// Move bytes both ways until the shell ends, then call `ended`. It
    /// hears whether the connection may be gone.
    pub fn run(self: &Arc<Self>, ended: impl FnOnce(SessionId, bool) + Send + 'static) -> Result<()> {
        let Some((mut stdout, mut stdin, typed)) = self.ends.lock().take() else { return Ok(()) };
        // On its own thread: a program that doesn't read holds up only this.
        std::thread::Builder::new().name("plain-input".into()).spawn(move || {
            while let Ok(data) = typed.recv() {
                if data.is_empty() || stdin.write_all(&data).is_err() {
                    return;
                }
            }
        })?;
        let me = self.clone();
        std::thread::Builder::new().name("plain-output".into()).spawn(move || {
            let mut buf = vec![0; 64 << 10];
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => me.output(&buf[..n]),
                }
            }
            let code = me.control.code().map(|c| c as u32);
            // The input thread holds the way to the shell open.
            me.input(vec![]);
            if let Some(sub) = me.sub.lock().take() {
                send(&sub.out, &ServerMsg::Exited { session: me.id, code });
            }
            ended(me.id, code.is_none() && !me.killed.load(Ordering::Acquire));
        })?;
        Ok(())
    }

    fn output(&self, bytes: &[u8]) {
        let mut cwd = false;
        {
            let mut sub = self.sub.lock();
            self.term.feed(bytes);
            if let Some(s) = &*sub {
                let frame = encode(&ServerMsg::Output { session: self.id, data: bytes.to_vec() });
                if frame.is_ok_and(|f| s.out.send(f).is_err()) {
                    *sub = None;
                }
            }
        }
        for answer in self.channels.replies.try_iter() {
            self.input(answer);
        }
        for e in self.channels.ui.try_iter() {
            cwd |= matches!(e, UiEvent::CwdChanged);
        }
        if cwd {
            self.tell_cwd();
        }
    }

    fn cwd(&self) -> Option<String> {
        self.term.current_directory().map(|d| d.to_string_lossy().into_owned())
    }

    fn tell_cwd(&self) {
        if let Some(s) = &*self.sub.lock() {
            send(&s.out, &ServerMsg::Cwd { session: self.id, cwd: self.cwd() });
        }
    }

    /// Show it to a client, from here on.
    pub fn subscribe(&self, client: u64, out: &flume::Sender<Frame>, req: ReqId, size: WinSize, history: u32) {
        let mut sub = self.sub.lock();
        self.apply(size);
        let (cols, rows) = self.term.size();
        let now = WinSize { cols, rows, cell_width: 0, cell_height: 0 };
        send(out, &ServerMsg::SizeControl { session: self.id, size: now, controlling: true });
        let snapshot = self.term.reattach_snapshot_with_history(history as usize);
        send(out, &ServerMsg::Attached { req, session: self.id, snapshot });
        self.tell_top_line(out, TopLineCause::Attach);
        if let Some(cwd) = self.cwd() {
            send(out, &ServerMsg::Cwd { session: self.id, cwd: Some(cwd) });
        }
        *sub = Some(Subscriber { client, out: out.clone() });
    }

    pub fn unsubscribe(&self, client: u64) {
        let mut sub = self.sub.lock();
        if sub.as_ref().is_some_and(|s| s.client == client) {
            *sub = None;
        }
    }

    fn tell_top_line(&self, out: &flume::Sender<Frame>, cause: TopLineCause) {
        if let Some(line) = self.term.top_line() {
            send(out, &ServerMsg::TopLine { session: self.id, line, cause });
        }
    }

    /// An empty one ends the input thread.
    pub fn input(&self, data: Vec<u8>) {
        let _ = self.input.send(data);
    }

    /// Caller holds `sub`.
    fn apply(&self, size: WinSize) -> bool {
        let size = term_size(size);
        let grid = self.term.size() != (size.cols, size.rows);
        if grid || self.term.cell_size() != (size.cell_width, size.cell_height) {
            self.term.resize(size);
        }
        self.control.resize(Size {
            cols: size.cols.into(),
            rows: size.rows.into(),
            width: u32::from(size.cols) * u32::from(size.cell_width),
            height: u32::from(size.rows) * u32::from(size.cell_height),
        });
        grid
    }

    pub fn resize(&self, size: WinSize) {
        let sub = self.sub.lock();
        let changed = self.apply(size);
        if let Some(s) = &*sub {
            if changed {
                let (cols, rows) = self.term.size();
                let now = WinSize { cols, rows, cell_width: 0, cell_height: 0 };
                send(&s.out, &ServerMsg::SizeControl { session: self.id, size: now, controlling: true });
            }
            self.tell_top_line(&s.out, TopLineCause::Resize);
        }
    }

    /// The client's colors, for programs that ask.
    pub fn set_palette(&self, colors: &[u32]) {
        match Palette::from_rgb_list(colors, true) {
            Some(p) => self.term.set_palette(Arc::new(p)),
            None => log::debug!("bad palette ({} colors)", colors.len()),
        }
    }

    pub fn history(&self, req: ReqId, before: u64, count: u32) -> ServerMsg {
        let rows = self.term.history_rows(before, count as usize);
        ServerMsg::History { req, session: self.id, before, first: rows.first, oldest: rows.oldest, data: rows.data }
    }

    pub fn kill(&self) {
        self.killed.store(true, Ordering::Release);
        self.control.kill();
    }

    pub fn info(&self) -> SessionInfo {
        let (cols, rows) = self.term.size();
        SessionInfo {
            id: self.id,
            pid: None,
            title: self.term.title(),
            cwd: self.cwd(),
            cols,
            rows,
            attached: self.sub.lock().is_some().into(),
            created_unix: self.created,
            process: None,
        }
    }
}
