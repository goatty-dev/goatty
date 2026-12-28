//! What goes over the SSH channel to `goattyd proxy`, with two savings that
//! goatty's client has no setting for (`mobile/docs/architecture.md`, upstream
//! change U2):
//!
//! * In the background, a ping every 45 s instead of every 5 s: the ones
//!   between are answered here, so the radio can sleep.
//! * On metered networks, less history with every attach. The rest comes
//!   when somebody scrolls there.
//!
//! It also counts the bytes. Channels that don't start with goatty's `Hello`
//! (installing, setting up a key) pass through unchanged.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use goatty_proto::{ClientMsg, MAX_FRAME, ServerMsg, encode, read_msg};
use parking_lot::Mutex;

/// goattyd drops clients that say nothing for 60 s.
const PING_EVERY: Duration = Duration::from_secs(44);
/// An unanswered ping is covered up for this long; then goatty's client gets
/// to notice.
const PATIENCE: Duration = Duration::from_secs(15);
/// Lines of history with an attach, where data is dear.
const SHORT_HISTORY: u32 = 500;

/// What the wire asks the app.
pub trait Policy: Send + Sync {
    fn in_background(&self) -> bool;
    fn saves_data(&self) -> bool;
    fn count(&self, received: usize, sent: usize);
}

/// Counts what goes through, and changes nothing.
pub struct Counted<T>(pub T, pub Arc<dyn Policy>);

impl<T: Read> Read for Counted<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        self.1.count(n, 0);
        Ok(n)
    }
}

impl<T: Write> Write for Counted<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.0.write(buf)?;
        self.1.count(0, n);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

static PING: LazyLock<Option<u8>> = LazyLock::new(|| Some(encode(&ClientMsg::Ping { nonce: 0 }).ok()?[4]));
/// A pong from the future tells the client that the link lives, and nothing
/// about its speed.
static PONG: LazyLock<Vec<u8>> = LazyLock::new(|| encode(&ServerMsg::Pong { nonce: u64::MAX }).map(|f| f.to_vec()).unwrap_or_default());

struct Shared {
    policy: Arc<dyn Policy>,
    start: Instant,
    /// The channel carries goatty's frames.
    framed: AtomicBool,
    /// When something last came, in ms since `start`.
    heard: AtomicU64,
    inject: Mutex<Option<flume::Sender<Vec<u8>>>>,
}

impl Shared {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

pub struct Out {
    /// Taken only when it's dropped.
    inner: Box<dyn Write + Send>,
    shared: Arc<Shared>,
    /// `None` until the first bytes tell.
    framed: Option<bool>,
    buf: Vec<u8>,
    /// When the last ping really went out.
    pinged: Option<u64>,
}

pub struct In {
    inner: Option<Box<dyn Read + Send>>,
    shared: Arc<Shared>,
    frames: Option<flume::Receiver<Vec<u8>>>,
    now: io::Cursor<Vec<u8>>,
    ended: bool,
}

pub fn wrap(stdin: Box<dyn Write + Send>, stdout: Box<dyn Read + Send>, policy: Arc<dyn Policy>) -> (Out, In) {
    let shared = Arc::new(Shared {
        policy,
        start: Instant::now(),
        framed: AtomicBool::new(false),
        heard: AtomicU64::new(0),
        inject: Mutex::default(),
    });
    let out = Out { inner: stdin, shared: shared.clone(), framed: None, buf: Vec::new(), pinged: None };
    (out, In { inner: Some(stdout), shared, frames: None, now: io::Cursor::default(), ended: false })
}

/// The first frame's length and message type.
fn is_hello(start: &[u8]) -> bool {
    start[4] == 0 && u32::from_le_bytes([start[0], start[1], start[2], start[3]]) < 4096
}

fn less_history(frame: &[u8]) -> Option<Vec<u8>> {
    let ClientMsg::Attach { req, session, size, mut opts } = read_msg(&mut &frame[..]).ok()? else { return None };
    opts.history = opts.history.min(SHORT_HISTORY);
    Some(encode(&ClientMsg::Attach { req, session, size, opts }).ok()?.to_vec())
}

impl Out {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.shared.policy.count(0, bytes.len());
        self.inner.write_all(bytes)
    }

    /// Whether this ping was answered here.
    fn answer(&mut self) -> bool {
        let now = self.shared.now();
        let fresh = self.pinged.is_some_and(|t| {
            let ago = Duration::from_millis(now - t);
            ago < PING_EVERY && (ago < PATIENCE || self.shared.heard.load(Ordering::Acquire) >= t)
        });
        if !self.shared.policy.in_background() || !fresh {
            // One that was never answered isn't covered up by the next.
            let lost = self.pinged.is_some_and(|t| self.shared.heard.load(Ordering::Acquire) < t);
            if !(lost && self.shared.policy.in_background()) {
                self.pinged = Some(now);
            }
            return false;
        }
        // When frames wait to be read, the client hears enough.
        if let Some(tx) = &*self.shared.inject.lock() {
            let _ = tx.try_send(PONG.clone());
        }
        true
    }

    fn frames(&mut self) -> io::Result<()> {
        let buf = std::mem::take(&mut self.buf);
        let mut at = 0;
        while let Some(head) = buf.get(at..at + 5) {
            let end = at + 4 + u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
            let Some(frame) = buf.get(at..end) else { break };
            at = end;
            if Some(head[4]) == *PING && self.answer() {
                continue;
            }
            // Input is by far the most common: don't even look at it.
            let short = if frame.len() < 64 && self.shared.policy.saves_data() { less_history(frame) } else { None };
            self.send(short.as_deref().unwrap_or(frame))?;
        }
        self.buf = buf[at..].to_vec();
        Ok(())
    }
}

impl Write for Out {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.framed == Some(false) {
            let n = self.inner.write(data)?;
            self.shared.policy.count(0, n);
            return Ok(n);
        }
        self.buf.extend_from_slice(data);
        if self.framed.is_none() && self.buf.len() >= 5 {
            let framed = is_hello(&self.buf);
            self.framed = Some(framed);
            self.shared.framed.store(framed, Ordering::Release);
        }
        match self.framed {
            Some(true) => self.frames()?,
            Some(false) => {
                let buf = std::mem::take(&mut self.buf);
                self.send(&buf)?;
            }
            None => {}
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.framed.is_none() && !self.buf.is_empty() {
            self.framed = Some(false);
            let buf = std::mem::take(&mut self.buf);
            self.send(&buf)?;
        }
        self.inner.flush()
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

/// Reads whole frames, so that a pong fits between them. An empty one is the
/// end.
fn pump(mut inner: Box<dyn Read + Send>, tx: &flume::Sender<Vec<u8>>, shared: &Shared) {
    let mut next = || -> io::Result<Vec<u8>> {
        let mut len = [0; 4];
        inner.read_exact(&mut len)?;
        let size = u32::from_le_bytes(len) as usize;
        let mut frame = len.to_vec();
        if size > MAX_FRAME {
            // Not goattyd talking. The client says so when it sees this.
            return Ok(frame);
        }
        let got = inner.by_ref().take(size as u64).read_to_end(&mut frame)?;
        if got < size { Err(io::ErrorKind::UnexpectedEof.into()) } else { Ok(frame) }
    };
    while let Ok(frame) = next() {
        shared.heard.store(shared.now(), Ordering::Release);
        shared.policy.count(frame.len(), 0);
        if tx.send(frame).is_err() {
            return;
        }
    }
    let _ = tx.send(Vec::new());
}

impl Read for In {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.ended {
            return Ok(0);
        }
        if self.frames.is_none()
            && self.shared.framed.load(Ordering::Acquire)
            && let Some(inner) = self.inner.take()
        {
            let (tx, rx) = flume::bounded(8);
            *self.shared.inject.lock() = Some(tx.clone());
            let shared = self.shared.clone();
            std::thread::Builder::new().name("goatty-wire".into()).spawn(move || pump(inner, &tx, &shared))?;
            self.frames = Some(rx);
        }
        if let Some(inner) = &mut self.inner {
            let n = inner.read(buf)?;
            self.shared.policy.count(n, 0);
            return Ok(n);
        }
        loop {
            let n = self.now.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            match self.frames.as_ref().and_then(|f| f.recv().ok()) {
                Some(f) if !f.is_empty() => self.now = io::Cursor::new(f),
                _ => {
                    self.ended = true;
                    return Ok(0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use goatty_proto::{StreamOpts, WinSize};

    use super::*;

    #[derive(Default)]
    struct App {
        background: AtomicBool,
        saves: AtomicBool,
        counted: Mutex<(usize, usize)>,
    }

    impl Policy for App {
        fn in_background(&self) -> bool {
            self.background.load(Ordering::Acquire)
        }

        fn saves_data(&self) -> bool {
            self.saves.load(Ordering::Acquire)
        }

        fn count(&self, received: usize, sent: usize) {
            let mut c = self.counted.lock();
            *c = (c.0 + received, c.1 + sent);
        }
    }

    /// What the host's side of a channel has got, and says.
    #[derive(Clone, Default)]
    struct Got(Arc<Mutex<Vec<u8>>>);

    impl Write for Got {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct Says(flume::Receiver<Vec<u8>>, io::Cursor<Vec<u8>>);

    impl Read for Says {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            loop {
                let n = self.1.read(buf)?;
                if n > 0 {
                    return Ok(n);
                }
                match self.0.recv() {
                    Ok(next) => self.1 = io::Cursor::new(next),
                    Err(_) => return Ok(0),
                }
            }
        }
    }

    fn wire() -> (Arc<App>, Out, In, Got, flume::Sender<Vec<u8>>) {
        let (app, got, (tx, rx)) = (Arc::new(App::default()), Got::default(), flume::unbounded());
        let (out, input) = wrap(Box::new(got.clone()), Box::new(Says(rx, io::Cursor::default())), app.clone());
        (app, out, input, got, tx)
    }

    fn took(got: &Got) -> Vec<ClientMsg> {
        let bytes = std::mem::take(&mut *got.0.lock());
        let mut rest = &bytes[..];
        std::iter::from_fn(|| if rest.is_empty() { None } else { read_msg(&mut rest).ok() }).collect()
    }

    #[test]
    fn pings_are_answered_here_in_the_background() {
        let (app, mut out, mut input, got, host) = wire();
        out.write_all(&encode(&ClientMsg::Hello { version: 20, client: "me".into() }).unwrap()).unwrap();
        let ping = encode(&ClientMsg::Ping { nonce: 5 }).unwrap();
        host.send(encode(&ServerMsg::Pong { nonce: 1 }).unwrap().to_vec()).unwrap();
        assert!(matches!(read_msg(&mut input).unwrap(), ServerMsg::Pong { nonce: 1 }));
        out.write_all(&ping).unwrap();
        assert_eq!(took(&got).len(), 2, "in front, every ping goes out");
        app.background.store(true, Ordering::Release);
        // In pieces, as writers do.
        out.write_all(&ping[..3]).unwrap();
        out.write_all(&ping[3..]).unwrap();
        assert!(took(&got).is_empty());
        assert!(matches!(read_msg(&mut input).unwrap(), ServerMsg::Pong { nonce: u64::MAX }));
        // The rest still goes both ways, in order.
        let typed = ClientMsg::Input { session: 1, data: b"ls".to_vec() };
        out.write_all(&encode(&typed).unwrap()).unwrap();
        assert!(matches!(&took(&got)[..], [ClientMsg::Input { session: 1, .. }]));
        let output = ServerMsg::Output { session: 1, data: vec![b'x'; 100_000] };
        host.send(encode(&output).unwrap().to_vec()).unwrap();
        assert!(matches!(read_msg(&mut input).unwrap(), ServerMsg::Output { data, .. } if data.len() == 100_000));
        drop(host);
        assert_eq!(input.read(&mut [0; 9]).unwrap(), 0);
        assert!(app.counted.lock().0 > 100_000);
    }

    #[test]
    fn a_silent_host_is_not_covered_up() {
        let (app, mut out, _input, got, _host) = wire();
        out.write_all(&encode(&ClientMsg::Hello { version: 20, client: "me".into() }).unwrap()).unwrap();
        app.background.store(true, Ordering::Release);
        out.pinged = Some(1);
        out.shared.heard.store(0, Ordering::Release);
        out.shared = Arc::new(Shared {
            policy: app.clone(),
            start: Instant::now() - Duration::from_secs(30),
            framed: AtomicBool::new(true),
            heard: AtomicU64::new(0),
            inject: Mutex::default(),
        });
        took(&got);
        let ping = encode(&ClientMsg::Ping { nonce: 5 }).unwrap();
        out.write_all(&ping).unwrap();
        out.write_all(&ping).unwrap();
        assert_eq!(took(&got).len(), 2, "they go out, and nobody answers");
    }

    #[test]
    fn attaching_asks_for_less_where_data_is_dear() {
        let (app, mut out, _input, got, _host) = wire();
        out.write_all(&encode(&ClientMsg::Hello { version: 20, client: "me".into() }).unwrap()).unwrap();
        took(&got);
        let size = WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 };
        let attach = ClientMsg::Attach { req: 1, session: 2, size, opts: StreamOpts { window: 1 << 18, history: 2000 } };
        let history = |got: &Got| match &took(got)[..] {
            [ClientMsg::Attach { req: 1, session: 2, opts, .. }] => (opts.window, opts.history),
            other => panic!("{other:?}"),
        };
        out.write_all(&encode(&attach).unwrap()).unwrap();
        assert_eq!(history(&got), (1 << 18, 2000));
        app.saves.store(true, Ordering::Release);
        out.write_all(&encode(&attach).unwrap()).unwrap();
        assert_eq!(history(&got), (1 << 18, 500));
    }

    #[test]
    fn other_commands_pass_unchanged() {
        let (app, mut out, mut input, got, host) = wire();
        app.saves.store(true, Ordering::Release);
        out.write_all(b"\x7fELF and a lot more").unwrap();
        out.flush().unwrap();
        assert_eq!(&*got.0.lock(), b"\x7fELF and a lot more");
        host.send(b"ok\n".to_vec()).unwrap();
        drop(host);
        let mut text = String::new();
        input.read_to_string(&mut text).unwrap();
        assert_eq!(text, "ok\n");
        // Not even enough to tell.
        let (_, mut out, _, got, _) = wire();
        out.write_all(b"y\n").unwrap();
        drop(out);
        assert_eq!(&*got.0.lock(), b"y\n");
    }
}
