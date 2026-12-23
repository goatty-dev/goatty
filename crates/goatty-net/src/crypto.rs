//! End-to-end authenticated encryption for gateway connections (mandatory on
//! LAN TCP, and automatically negotiated over Tailscale between builds that
//! support it).
//!
//! Protocol:
//! * Ephemeral X25519 key exchange (`curve25519-dalek` Montgomery scalar
//!   multiplication), rejecting all-zero low-order shared secrets.
//! * Both ephemeral public keys are bound into the Ed25519 gateway
//!   authentication signatures, preventing active MITM key substitution and
//!   providing forward secrecy.
//! * Directional session keys are derived via HKDF-SHA256 from the X25519
//!   shared secret and the handshake transcript hash.
//! * After `Answer::Welcome`, all bytes travel in length-prefixed
//!   ChaCha20-Poly1305 records (`[u32 LE ciphertext_len][ciphertext + 16-byte tag]`)
//!   with monotonic per-direction 64-bit sequence nonces and the frame length
//!   bound as AAD.

use std::io::{self, Read, Write};

use anyhow::{Context, Result, bail};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use curve25519_dalek::montgomery::MontgomeryPoint;
use sha2::{Digest, Sha256};

use crate::{hex, unhex};

/// Maximum plaintext bytes carried in a single encrypted record.
const MAX_RECORD_PLAINTEXT: usize = 64 << 10;
/// Poly1305 authentication tag length in bytes.
const TAG_LEN: usize = 16;
/// Maximum accepted ciphertext length (plaintext + Poly1305 tag).
const MAX_RECORD_CIPHERTEXT: usize = MAX_RECORD_PLAINTEXT + TAG_LEN;

/// An ephemeral X25519 keypair used for one connection.
pub struct EphemeralKey {
    secret: [u8; 32],
    public: [u8; 32],
}

impl EphemeralKey {
    pub fn generate() -> Result<Self> {
        let secret = crate::random::<32>()?;
        let public = MontgomeryPoint::mul_base_clamped(secret).to_bytes();
        Ok(Self { secret, public })
    }

    /// The 32-byte ephemeral public key, hex-encoded.
    pub fn public_hex(&self) -> String {
        hex(&self.public)
    }

    /// Perform X25519 with the peer's hex-encoded 32-byte public key.
    /// Rejects all-zero low-order shared secrets in constant time.
    pub fn agree(&self, peer_public_hex: &str) -> Result<[u8; 32]> {
        let peer_bytes = unhex::<32>(peer_public_hex).context("invalid ephemeral public key")?;
        let shared = MontgomeryPoint(peer_bytes).mul_clamped(self.secret).to_bytes();
        let mut acc = 0u8;
        for b in shared {
            acc |= b;
        }
        if acc == 0 {
            bail!("rejected low-order ephemeral public key");
        }
        Ok(shared)
    }
}

impl Drop for EphemeralKey {
    fn drop(&mut self) {
        // Best-effort zeroing of ephemeral secret material on drop.
        for b in &mut self.secret {
            // SAFETY: writing to our own mutable byte through a volatile pointer.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

/// Pure-Rust HMAC-SHA256 (RFC 2104) using `sha2::Sha256`.
pub(crate) fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        let hashed = Sha256::digest(key);
        k[..32].copy_from_slice(&hashed);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let out = outer.finalize();
    let mut res = [0u8; 32];
    res.copy_from_slice(&out);
    res
}

/// HKDF-SHA256 (RFC 5869) extract-and-expand producing two 32-byte keys.
fn hkdf_derive_pair(ikm: &[u8; 32], salt: &[u8], info: &[u8]) -> ([u8; 32], [u8; 32]) {
    let prk = hmac_sha256(salt, ikm);
    let mut t1_input = Vec::with_capacity(info.len() + 1);
    t1_input.extend_from_slice(info);
    t1_input.push(1);
    let t1 = hmac_sha256(&prk, &t1_input);

    let mut t2_input = Vec::with_capacity(32 + info.len() + 1);
    t2_input.extend_from_slice(&t1);
    t2_input.extend_from_slice(info);
    t2_input.push(2);
    let t2 = hmac_sha256(&prk, &t2_input);
    (t1, t2)
}

/// Directional symmetric session keys derived from a gateway handshake.
#[derive(Clone)]
pub struct SessionCipher {
    send_key: [u8; 32],
    recv_key: [u8; 32],
}

impl std::fmt::Debug for SessionCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionCipher(..)")
    }
}

impl Drop for SessionCipher {
    fn drop(&mut self) {
        for b in self.send_key.iter_mut().chain(self.recv_key.iter_mut()) {
            // SAFETY: writing to our own mutable byte through a volatile pointer.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

impl SessionCipher {
    /// Derive session keys from the X25519 `shared_secret` and handshake
    /// `transcript_hash`. `is_client` selects which directional key is used
    /// for sending vs receiving.
    pub fn derive(shared_secret: &[u8; 32], transcript_hash: &[u8; 32], is_client: bool) -> Self {
        let (c2s, s2c) = hkdf_derive_pair(shared_secret, transcript_hash, b"goatty-gateway-e2e-v1");
        if is_client { Self { send_key: c2s, recv_key: s2c } } else { Self { send_key: s2c, recv_key: c2s } }
    }

    /// Wrap a reader/writer pair in authenticated ChaCha20-Poly1305 streams.
    pub fn wrap<R: Read, W: Write>(&self, reader: R, writer: W) -> (EncryptedReader<R>, EncryptedWriter<W>) {
        (EncryptedReader::new(reader, self.recv_key), EncryptedWriter::new(writer, self.send_key))
    }
}

fn make_nonce(seq: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[4..12].copy_from_slice(&seq.to_le_bytes());
    Nonce::from(n)
}

/// Reads and decrypts length-prefixed ChaCha20-Poly1305 records.
pub struct EncryptedReader<R> {
    inner: R,
    cipher: ChaCha20Poly1305,
    seq: u64,
    buf: Vec<u8>,
    pos: usize,
}

impl<R: Read> EncryptedReader<R> {
    fn new(inner: R, key: [u8; 32]) -> Self {
        Self { inner, cipher: ChaCha20Poly1305::new(Key::from_slice(&key)), seq: 0, buf: Vec::new(), pos: 0 }
    }

    fn read_record(&mut self) -> io::Result<bool> {
        let mut len_buf = [0u8; 4];
        // Clean EOF only at a record boundary.
        let mut read = 0;
        while read < 4 {
            match self.inner.read(&mut len_buf[read..]) {
                Ok(0) if read == 0 => return Ok(false),
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated encrypted frame header")),
                Ok(n) => read += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        let ct_len = u32::from_le_bytes(len_buf) as usize;
        if !(TAG_LEN..=MAX_RECORD_CIPHERTEXT).contains(&ct_len) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid encrypted record length"));
        }
        let mut ct = vec![0u8; ct_len];
        self.inner.read_exact(&mut ct)?;
        let seq = self.seq;
        self.seq = self.seq.checked_add(1).ok_or_else(|| io::Error::other("encrypted stream sequence overflow"))?;
        let nonce = make_nonce(seq);
        let pt = self
            .cipher
            .decrypt(&nonce, Payload { msg: &ct, aad: &len_buf })
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "encrypted record authentication failed"))?;
        self.buf = pt;
        self.pos = 0;
        Ok(true)
    }
}

impl<R: Read> Read for EncryptedReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.pos >= self.buf.len() {
            if !self.read_record()? {
                return Ok(0);
            }
        }
        let n = (self.buf.len() - self.pos).min(out.len());
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Encrypts and writes length-prefixed ChaCha20-Poly1305 records.
pub struct EncryptedWriter<W> {
    inner: W,
    cipher: ChaCha20Poly1305,
    seq: u64,
}

impl<W: Write> EncryptedWriter<W> {
    fn new(inner: W, key: [u8; 32]) -> Self {
        Self { inner, cipher: ChaCha20Poly1305::new(Key::from_slice(&key)), seq: 0 }
    }

    fn write_record(&mut self, chunk: &[u8]) -> io::Result<()> {
        let seq = self.seq;
        self.seq = self.seq.checked_add(1).ok_or_else(|| io::Error::other("encrypted stream sequence overflow"))?;
        let ct_len = u32::try_from(chunk.len() + TAG_LEN).map_err(|_| io::Error::other("record too large"))?;
        let len_buf = ct_len.to_le_bytes();
        let nonce = make_nonce(seq);
        let ct =
            self.cipher.encrypt(&nonce, Payload { msg: chunk, aad: &len_buf }).map_err(|_| io::Error::other("record encryption failed"))?;
        let mut frame = Vec::with_capacity(4 + ct.len());
        frame.extend_from_slice(&len_buf);
        frame.extend_from_slice(&ct);
        self.inner.write_all(&frame)
    }
}

impl<W: Write> Write for EncryptedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(MAX_RECORD_PLAINTEXT);
        self.write_record(&buf[..n])?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x25519_agreement_and_encrypted_stream_round_trip() {
        let a = EphemeralKey::generate().unwrap();
        let b = EphemeralKey::generate().unwrap();
        let sa = a.agree(&b.public_hex()).unwrap();
        let sb = b.agree(&a.public_hex()).unwrap();
        assert_eq!(sa, sb);

        // Low-order all-zero public key is rejected.
        assert!(a.agree(&"00".repeat(32)).is_err());

        let transcript = [0x42u8; 32];
        let client_cipher = SessionCipher::derive(&sa, &transcript, true);
        let server_cipher = SessionCipher::derive(&sb, &transcript, false);

        // Client -> Server across small and multi-record (>64 KiB) payloads.
        let mut wire = Vec::new();
        let (_, mut cw) = client_cipher.wrap(io::empty(), &mut wire);
        let big: Vec<u8> = (0..(MAX_RECORD_PLAINTEXT * 2 + 1234)).map(|i| (i % 251) as u8).collect();
        cw.write_all(b"hello").unwrap();
        cw.write_all(&big).unwrap();
        cw.flush().unwrap();
        assert!(!wire.windows(5).any(|w| w == b"hello"), "plaintext must not appear on the wire");

        let (mut sr, _) = server_cipher.wrap(wire.as_slice(), io::sink());
        let mut got = Vec::new();
        sr.read_to_end(&mut got).unwrap();
        assert_eq!(&got[..5], b"hello");
        assert_eq!(&got[5..], big.as_slice());

        // Flipping any ciphertext byte causes decryption failure.
        let mut tampered = wire.clone();
        tampered[10] ^= 0x01;
        let (mut sr, _) = server_cipher.wrap(tampered.as_slice(), io::sink());
        let mut out = Vec::new();
        assert!(sr.read_to_end(&mut out).is_err());

        // Truncated wire causes unexpected EOF.
        let (mut sr, _) = server_cipher.wrap(&wire[..wire.len() - 3], io::sink());
        let mut out = Vec::new();
        assert!(sr.read_to_end(&mut out).is_err());

        // Wrong direction key fails to authenticate.
        let (mut wrong_r, _) = client_cipher.wrap(wire.as_slice(), io::sink());
        let mut out = Vec::new();
        assert!(wrong_r.read_to_end(&mut out).is_err());
    }
}
