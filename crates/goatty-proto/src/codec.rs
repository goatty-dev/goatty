//! Framing: `u32` little-endian length prefix + postcard body.

use std::io::{self, BufRead, Read, Write};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Largest frame a peer accepts; protects against garbage length prefixes.
pub const MAX_FRAME: usize = 64 * 1024 * 1024;

/// A complete, length-prefixed frame, ready to write. Shared between
/// subscribers so a broadcast costs one encode.
pub type Frame = Arc<[u8]>;

pub fn encode<M: Serialize>(msg: &M) -> io::Result<Frame> {
    let mut buf = vec![0u8; 4];
    let mut buf = postcard::to_extend(msg, std::mem::take(&mut buf)).map_err(io::Error::other)?;
    let len = (buf.len() - 4) as u32;
    buf[..4].copy_from_slice(&len.to_le_bytes());
    Ok(buf.into())
}

/// zstd level for snapshots and history: fast enough that compressing a
/// 2000-line snapshot costs about a millisecond (see `remote-architecture.md` §7).
pub const ZSTD_LEVEL: i32 = 3;

/// Payloads smaller than this go uncompressed (they fit a few packets anyway).
const COMPRESS_MIN: usize = 1024;

/// Encode `msg`, compressed into a [`ServerMsg::Zstd`](crate::ServerMsg::Zstd)
/// when `compress` is set, it's large enough and that makes it smaller.
pub fn encode_server(msg: &crate::ServerMsg, compress: bool) -> io::Result<Frame> {
    if compress && msg.payload_len() >= COMPRESS_MIN {
        let plain = postcard::to_allocvec(msg).map_err(io::Error::other)?;
        let packed = zstd::bulk::compress(&plain, ZSTD_LEVEL)?;
        if packed.len() < plain.len() {
            return encode(&crate::ServerMsg::Zstd { data: packed });
        }
    }
    encode(msg)
}

impl crate::ServerMsg {
    /// The message inside a [`ServerMsg::Zstd`](crate::ServerMsg::Zstd)
    /// (anything else is returned as it is).
    pub fn unpack(self) -> io::Result<Self> {
        match self {
            crate::ServerMsg::Zstd { data } => {
                let plain = zstd::bulk::decompress(&data, MAX_FRAME)?;
                match postcard::from_bytes(&plain) {
                    Ok(crate::ServerMsg::Zstd { .. }) => Err(io::Error::new(io::ErrorKind::InvalidData, "nested zstd frame")),
                    Ok(m) => Ok(m),
                    Err(e) => Err(io::Error::new(io::ErrorKind::InvalidData, e)),
                }
            }
            m => Ok(m),
        }
    }
}

/// Default streaming zstd window log (`1 << 16` = 64 KiB sliding dictionary).
pub const STREAM_ZSTD_WINDOW_LOG: u8 = 16;
/// Allowed bounds for `CompressionMode::Stream { window_log }` (16 KiB .. 128 KiB).
pub const STREAM_ZSTD_MIN_WINDOW_LOG: u8 = 14;
pub const STREAM_ZSTD_MAX_WINDOW_LOG: u8 = 17;
/// Fast streaming zstd compression level (minimizes CPU latency per tick while
/// preserving 3–5× compression over repetitive VT/ScreenPatch frames).
pub const STREAM_ZSTD_LEVEL: i32 = 1;

/// Clamp a requested streaming zstd `window_log` into safe memory bounds.
pub const fn clamp_window_log(window_log: u8) -> u8 {
    if window_log < STREAM_ZSTD_MIN_WINDOW_LOG {
        STREAM_ZSTD_MIN_WINDOW_LOG
    } else if window_log > STREAM_ZSTD_MAX_WINDOW_LOG {
        STREAM_ZSTD_MAX_WINDOW_LOG
    } else {
        window_log
    }
}

/// Continuous streaming zstd encoder wrapping an arbitrary `Write` sink.
/// Shares one sliding dictionary across frames; call [`Write::flush`] on idle
/// so zstd emits a complete decompressible block immediately.
pub struct StreamEncoder<W: Write> {
    inner: zstd::stream::write::Encoder<'static, W>,
}

impl<W: Write> StreamEncoder<W> {
    pub fn new(writer: W, window_log: u8) -> io::Result<Self> {
        let mut enc = zstd::stream::write::Encoder::new(writer, STREAM_ZSTD_LEVEL)?;
        enc.window_log(u32::from(clamp_window_log(window_log)))?;
        Ok(Self { inner: enc })
    }

    /// Finish the zstd stream (writing its frame epilogue and flushing) and
    /// return the underlying writer.
    pub fn finish(self) -> io::Result<W> {
        let mut w = self.inner.finish()?;
        w.flush()?;
        Ok(w)
    }
}

impl<W: Write> Write for StreamEncoder<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Continuous streaming zstd decoder wrapping an existing `BufRead` reader
/// without adding a second buffer layer.
pub struct StreamDecoder<R: BufRead> {
    inner: zstd::stream::read::Decoder<'static, R>,
}

impl<R: BufRead> StreamDecoder<R> {
    pub fn with_buffer(reader: R) -> io::Result<Self> {
        let dec = zstd::stream::read::Decoder::with_buffer(reader)?;
        Ok(Self { inner: dec })
    }

    pub fn get_ref(&self) -> &R {
        self.inner.get_ref()
    }

    pub fn finish(self) -> R {
        self.inner.finish()
    }
}

impl<R: BufRead> Read for StreamDecoder<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

/// Encode and write one message (no flush; callers decide batching).
pub fn write_msg<W: Write, M: Serialize>(w: &mut W, msg: &M) -> io::Result<()> {
    w.write_all(&encode(msg)?)
}

pub fn read_msg<R: Read, M: for<'de> Deserialize<'de>>(r: &mut R) -> io::Result<M> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    postcard::from_bytes(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientMsg, ServerMsg};

    #[test]
    fn roundtrip() {
        let mut buf = Vec::new();
        write_msg(&mut buf, &ClientMsg::Input { session: 7, data: b"ls\r".to_vec() }).unwrap();
        write_msg(&mut buf, &ServerMsg::Exited { session: 3, code: Some(0) }).unwrap();
        let mut r = &buf[..];
        assert!(matches!(read_msg::<_, ClientMsg>(&mut r).unwrap(), ClientMsg::Input { session: 7, data } if data == b"ls\r"));
        assert!(matches!(read_msg::<_, ServerMsg>(&mut r).unwrap(), ServerMsg::Exited { session: 3, code: Some(0) }));
        assert!(r.is_empty());
    }

    #[test]
    fn snapshots_compress_when_asked() {
        let snapshot: Vec<u8> = (0..2000).flat_map(|i| format!("\x1b[32mline {i}\x1b[0m some output\r\n").into_bytes()).collect();
        let msg = ServerMsg::Attached { req: 3, session: 1, snapshot: snapshot.clone() };
        let plain = encode_server(&msg, false).unwrap();
        let packed = encode_server(&msg, true).unwrap();
        assert!(packed.len() * 4 < plain.len(), "{} vs {}", packed.len(), plain.len());
        let read = read_msg::<_, ServerMsg>(&mut &packed[..]).unwrap();
        assert!(matches!(read, ServerMsg::Zstd { .. }));
        assert!(matches!(read.unpack().unwrap(), ServerMsg::Attached { req: 3, session: 1, snapshot: s } if s == snapshot));
        // Small or incompressible payloads go as they are.
        let small = ServerMsg::Resync { session: 1, skipped: 0, snapshot: b"x".to_vec() };
        assert!(matches!(read_msg::<_, ServerMsg>(&mut &encode_server(&small, true).unwrap()[..]).unwrap(), ServerMsg::Resync { .. }));
    }

    #[test]
    fn bytes_are_compact() {
        // serde_bytes: a 64 KiB chunk costs only a few bytes of header.
        let f = encode(&ServerMsg::Output { session: 1, data: vec![b'x'; 65536] }).unwrap();
        assert!(f.len() < 65536 + 12, "{}", f.len());
    }

    #[test]
    fn streaming_zstd_compresses_repeated_small_frames_and_flushes_immediately() {
        let mut wire = Vec::new();
        {
            let mut enc = StreamEncoder::new(&mut wire, STREAM_ZSTD_WINDOW_LOG).unwrap();
            for i in 0..40 {
                let msg = ServerMsg::Output {
                    session: 1,
                    data: format!("\x1b[32mspinner frame {i:02} — shared status line text\x1b[0m").into_bytes(),
                };
                enc.write_all(&encode(&msg).unwrap()).unwrap();
                enc.flush().unwrap();
            }
            let _ = enc.finish().unwrap();
        }
        // Raw size is ~2600 bytes; streaming zstd with shared dictionary should
        // crush it well below 600 bytes.
        assert!(wire.len() < 700, "expected strong dictionary compression, got {} bytes", wire.len());

        let mut dec = StreamDecoder::with_buffer(io::BufReader::new(&wire[..])).unwrap();
        for i in 0..40 {
            let msg: ServerMsg = read_msg(&mut dec).unwrap();
            let expected = format!("\x1b[32mspinner frame {i:02} — shared status line text\x1b[0m").into_bytes();
            assert!(matches!(msg, ServerMsg::Output { session: 1, data } if data == expected));
        }
    }

    #[test]
    fn streaming_zstd_transitions_stream_to_stream_and_stream_to_plain_preserve_bytes() {
        use crate::CompressionMode;
        // Pin exact in-band transition semantics: Plain -> Stream(16) -> Stream(15) -> Snapshots (plain),
        // even when all bytes are concatenated in a single buffer read ahead by `BufReader`.
        let mut wire = Vec::new();
        wire.extend_from_slice(&encode(&ServerMsg::StreamPolicy { compression: CompressionMode::Stream { window_log: 16 } }).unwrap());
        {
            let mut enc1 = StreamEncoder::new(&mut wire, 16).unwrap();
            enc1.write_all(&encode(&ServerMsg::Output { session: 1, data: b"inside-stream-1".to_vec() }).unwrap()).unwrap();
            enc1.write_all(&encode(&ServerMsg::StreamPolicy { compression: CompressionMode::Stream { window_log: 15 } }).unwrap()).unwrap();
            let _ = enc1.finish().unwrap();
        }
        {
            let mut enc2 = StreamEncoder::new(&mut wire, 15).unwrap();
            enc2.write_all(&encode(&ServerMsg::Output { session: 1, data: b"inside-stream-2".to_vec() }).unwrap()).unwrap();
            enc2.write_all(&encode(&ServerMsg::StreamPolicy { compression: CompressionMode::Snapshots }).unwrap()).unwrap();
            let _ = enc2.finish().unwrap();
        }
        wire.extend_from_slice(&encode(&ServerMsg::Output { session: 1, data: b"back-to-plain".to_vec() }).unwrap());

        let mut raw = io::BufReader::with_capacity(64 << 10, &wire[..]);
        assert!(matches!(
            read_msg::<_, ServerMsg>(&mut raw).unwrap(),
            ServerMsg::StreamPolicy { compression: CompressionMode::Stream { window_log: 16 } }
        ));
        let mut dec1 = StreamDecoder::with_buffer(raw).unwrap();
        assert!(matches!(read_msg::<_, ServerMsg>(&mut dec1).unwrap(), ServerMsg::Output { data, .. } if data == b"inside-stream-1"));
        assert!(matches!(
            read_msg::<_, ServerMsg>(&mut dec1).unwrap(),
            ServerMsg::StreamPolicy { compression: CompressionMode::Stream { window_log: 15 } }
        ));
        let raw = dec1.finish();
        let mut dec2 = StreamDecoder::with_buffer(raw).unwrap();
        assert!(matches!(read_msg::<_, ServerMsg>(&mut dec2).unwrap(), ServerMsg::Output { data, .. } if data == b"inside-stream-2"));
        assert!(matches!(
            read_msg::<_, ServerMsg>(&mut dec2).unwrap(),
            ServerMsg::StreamPolicy { compression: CompressionMode::Snapshots }
        ));
        let mut raw = dec2.finish();
        assert!(matches!(read_msg::<_, ServerMsg>(&mut raw).unwrap(), ServerMsg::Output { data, .. } if data == b"back-to-plain"));
    }
}
