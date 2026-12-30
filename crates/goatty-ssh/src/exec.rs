//! A command on the host, with blocking stdin, stdout and stderr.

use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use russh::client::Msg;
use russh::{Channel, ChannelMsg};
use tokio::sync::{mpsc, watch};

use crate::login::Live;
use crate::runtime;
use crate::shell::{Forwarding, Size};

/// Messages (at most [`CHUNK`] each) waiting for a reader. A reader that stops
/// reading stops the host, through SSH's flow control.
const QUEUE: usize = 64;
const CHUNK: usize = 32 << 10;

/// A running command.
pub struct Exec {
    /// Dropping it sends EOF.
    pub stdin: Stdin,
    pub stdout: Stdout,
    pub stderr: Stdout,
    pub control: Control,
}

pub struct Stdin(mpsc::Sender<Vec<u8>>);

impl Write for Stdin {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(CHUNK);
        self.0.blocking_send(buf[..n].to_vec()).map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The command's stdout or stderr.
pub struct Stdout {
    rx: mpsc::Receiver<Vec<u8>>,
    now: io::Cursor<Vec<u8>>,
}

impl Read for Stdout {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let n = self.now.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            match self.rx.blocking_recv() {
                Some(next) => self.now = io::Cursor::new(next),
                None => return Ok(0),
            }
        }
    }
}

#[derive(Default)]
struct End {
    ended: bool,
    code: Option<i32>,
}

/// Waits for a command, or ends it. Clones control the same one.
#[derive(Clone)]
pub struct Control {
    end: Arc<(Mutex<End>, Condvar)>,
    kill: watch::Sender<bool>,
    /// Only the newest size matters.
    size: watch::Sender<Option<Size>>,
}

impl Control {
    /// Tell the host the terminal's new size. Nothing happens for a command
    /// without a terminal.
    pub fn resize(&self, size: Size) {
        self.size.send_if_modified(|s| s.replace(size) != Some(size));
    }

    /// Wait up to `timeout` for the end. `None`: still running, or it ended
    /// without a code (killed, or the connection was lost).
    pub fn wait(&self, timeout: Duration) -> Option<i32> {
        let deadline = Instant::now() + timeout;
        let mut end = self.end.0.lock();
        while !end.ended {
            if self.end.1.wait_until(&mut end, deadline).timed_out() {
                break;
            }
        }
        end.code
    }

    pub fn ended(&self) -> bool {
        self.end.0.lock().ended
    }

    /// Close the channel. Readers see the end, writers an error.
    pub fn kill(&self) {
        self.kill.send_replace(true);
    }
}

/// Hand output to its reader. russh joins what waited into messages of up to a
/// whole receive window (2 MiB): in pieces, [`QUEUE`] still limits the memory.
async fn pass(to: &mpsc::Sender<Vec<u8>>, data: &[u8]) {
    for piece in data.chunks(CHUNK) {
        if to.send(piece.to_vec()).await.is_err() {
            return;
        }
    }
}

/// Drive `channel`, on which `exec` was requested. `live` keeps the login
/// (and its jump hosts) up as long as the command runs.
pub(crate) fn start(channel: Channel<Msg>, live: Arc<Live>, forwarding: Option<Forwarding>) -> Exec {
    let (in_tx, mut in_rx) = mpsc::channel::<Vec<u8>>(QUEUE);
    let (out_tx, out_rx) = mpsc::channel(QUEUE);
    let (err_tx, err_rx) = mpsc::channel(QUEUE);
    let (kill, mut killed) = watch::channel(false);
    let (size, mut sizes) = watch::channel(None);
    let control = Control { end: Arc::default(), kill, size };
    let (mut reader, writer) = channel.split();
    let writer = Arc::new(writer);

    let w = writer.clone();
    let feed = runtime().spawn(async move {
        while let Some(data) = in_rx.recv().await {
            if w.data_bytes(data).await.is_err() {
                return;
            }
        }
        let _ = w.eof().await;
    });

    let w = writer.clone();
    let resize = runtime().spawn(async move {
        while sizes.changed().await.is_ok() {
            let Some(Size { cols, rows, width, height }) = *sizes.borrow_and_update() else { continue };
            if w.window_change(cols, rows, width, height).await.is_err() {
                return;
            }
        }
    });

    let end = control.end.clone();
    runtime().spawn(async move {
        let mut code = None;
        let pump = async {
            while let Some(msg) = reader.wait().await {
                match msg {
                    // A reader that is gone doesn't end the command.
                    ChannelMsg::Data { data } => pass(&out_tx, &data).await,
                    ChannelMsg::ExtendedData { data, ext: 1 } => pass(&err_tx, &data).await,
                    ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status as i32),
                    ChannelMsg::ExitSignal { signal_name, error_message, .. } => {
                        let _ = err_tx.send(format!("killed by {signal_name:?} {error_message}\n").into_bytes()).await;
                    }
                    ChannelMsg::Failure => {
                        let _ = err_tx.send(b"the host doesn't allow running commands\n".to_vec()).await;
                        return;
                    }
                    ChannelMsg::Close => return,
                    _ => {}
                }
            }
        };
        tokio::select! {
            () = pump => {}
            _ = killed.wait_for(|k| *k) => {}
        }
        feed.abort();
        resize.abort();
        drop(forwarding);
        {
            let mut e = end.0.lock();
            e.ended = true;
            e.code = code;
        }
        end.1.notify_all();
        // Readers see the end only after the code is known.
        drop((out_tx, err_tx));
        let _ = tokio::time::timeout(Duration::from_secs(2), writer.close()).await;
        drop(live);
    });

    let stdout = |rx| Stdout { rx, now: io::Cursor::default() };
    Exec { stdin: Stdin(in_tx), stdout: stdout(out_rx), stderr: stdout(err_rx), control }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_output_waits_in_small_pieces() {
        runtime().block_on(async {
            let (tx, mut rx) = mpsc::channel(QUEUE);
            let window: Vec<u8> = (0..2_000_001u32).map(|n| n as u8).collect();
            pass(&tx, &window).await;
            drop(tx);
            let mut all = Vec::new();
            while let Some(piece) = rx.recv().await {
                assert!(piece.len() <= CHUNK);
                all.extend(piece);
            }
            assert!(all == window);
            // A reader that is gone holds nothing up.
            let (tx, rx) = mpsc::channel(1);
            drop(rx);
            pass(&tx, &window).await;
        });
    }
}
