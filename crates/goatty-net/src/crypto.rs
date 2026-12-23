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
use curve25519_dalek::ristretto::{CompressedRistretto, RistrettoPoint};
use curve25519_dalek::scalar::Scalar;
use curve25519_dalek::traits::IsIdentity;
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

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
        self.secret.zeroize();
    }
}

/// Balanced PAKE (CPace over Ristretto255) for mutually authenticated
/// short-code pairing. Neither a passive observer nor an active rogue host
/// learns anything about the short code without solving CDH, and neither side
/// pins or authorizes the other until mutual key confirmation succeeds.
pub struct CpacePeer {
    scalar: Scalar,
    pub public: [u8; 32],
}

impl Drop for CpacePeer {
    fn drop(&mut self) {
        self.scalar.zeroize();
    }
}

fn cpace_generator(code: &str, sid: &[u8; 32]) -> RistrettoPoint {
    let mut uniform = [0u8; 64];
    for (idx, domain) in [b"goatty-cpace-gen0-v1".as_slice(), b"goatty-cpace-gen1-v1".as_slice()].into_iter().enumerate() {
        let mut h = Sha256::new();
        h.update(domain);
        h.update((code.len() as u32).to_le_bytes());
        h.update(code.as_bytes());
        h.update(sid);
        uniform[idx * 32..(idx + 1) * 32].copy_from_slice(&h.finalize());
    }
    let pt = RistrettoPoint::from_uniform_bytes(&uniform);
    uniform.zeroize();
    pt
}

impl CpacePeer {
    /// Start a CPace exchange using normalized short `code` and session ID
    /// `sid` (which must bind both Ed25519 keys and both fresh nonces).
    pub fn start(code: &str, sid: &[u8; 32]) -> Result<Self> {
        let g = cpace_generator(code, sid);
        let scalar = loop {
            let mut raw = crate::random::<64>()?;
            let s = Scalar::from_bytes_mod_order_wide(&raw);
            raw.zeroize();
            if s != Scalar::ZERO {
                break s;
            }
        };
        let public = (scalar * g).compress().to_bytes();
        Ok(Self { scalar, public })
    }

    pub fn public_hex(&self) -> String {
        hex(&self.public)
    }

    /// Finish CPace with the peer's compressed Ristretto255 point (hex),
    /// deriving independent `(host_confirm, client_confirm)` 32-byte MACs
    /// bound to `sid`, `client_pub`, and `host_pub`.
    pub fn finish(self, peer_public_hex: &str, sid: &[u8; 32], client_pub: &[u8; 32], host_pub: &[u8; 32]) -> Result<([u8; 32], [u8; 32])> {
        let peer_bytes = unhex::<32>(peer_public_hex).context("invalid CPace public element")?;
        let peer_point = CompressedRistretto(peer_bytes).decompress().context("invalid CPace Ristretto point")?;
        if peer_point.is_identity() {
            bail!("rejected identity CPace point");
        }
        let shared_point = self.scalar * peer_point;
        if shared_point.is_identity() {
            bail!("rejected identity CPace shared element");
        }
        let mut shared = shared_point.compress().to_bytes();
        let mut info = Vec::with_capacity(24 + 64);
        info.extend_from_slice(b"goatty-cpace-confirm-v1");
        info.extend_from_slice(client_pub);
        info.extend_from_slice(host_pub);
        let tags = hkdf_derive_pair(&shared, sid, &info);
        shared.zeroize();
        Ok(tags)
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
    let mut inner_digest: [u8; 32] = inner.finalize().into();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let out = outer.finalize();
    let mut res = [0u8; 32];
    res.copy_from_slice(&out);
    k.zeroize();
    ipad.zeroize();
    opad.zeroize();
    inner_digest.zeroize();
    res
}

/// HKDF-SHA256 (RFC 5869) extract-and-expand producing two 32-byte keys.
fn hkdf_derive_pair(ikm: &[u8], salt: &[u8], info: &[u8]) -> ([u8; 32], [u8; 32]) {
    let mut prk = hmac_sha256(salt, ikm);
    let mut t1_input = Vec::with_capacity(info.len() + 1);
    t1_input.extend_from_slice(info);
    t1_input.push(1);
    let t1 = hmac_sha256(&prk, &t1_input);
    t1_input.zeroize();

    let mut t2_input = Vec::with_capacity(32 + info.len() + 1);
    t2_input.extend_from_slice(&t1);
    t2_input.extend_from_slice(info);
    t2_input.push(2);
    let t2 = hmac_sha256(&prk, &t2_input);
    t2_input.zeroize();
    prk.zeroize();
    (t1, t2)
}

/// Directional symmetric session keys derived from a gateway handshake.
/// Consumed by [`Self::wrap`] so directional keys can never be wrapped twice
/// with restarted sequence nonces.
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
        self.send_key.zeroize();
        self.recv_key.zeroize();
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

    /// Consume the session keys and wrap a reader/writer pair in authenticated
    /// ChaCha20-Poly1305 streams.
    pub fn wrap<R: Read, W: Write>(self, reader: R, writer: W) -> (EncryptedReader<R>, EncryptedWriter<W>) {
        (EncryptedReader::new(reader, self.recv_key), EncryptedWriter::new(writer, self.send_key))
    }
}

fn make_nonce(seq: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[4..12].copy_from_slice(&seq.to_le_bytes());
    Nonce::from(n)
}

/// Reads and decrypts length-prefixed ChaCha20-Poly1305 records.
///
/// Designed for blocking streams without per-read timeouts (goatty protocol
/// streams clear timeouts after the handshake). If an I/O error or
/// authentication failure occurs mid-record, the reader is permanently
/// poisoned so callers cannot accidentally resume reading desynchronized bytes.
/// Note: a transport cut cleanly on a record boundary surfaces as EOF (`Ok(0)`).
pub struct EncryptedReader<R> {
    inner: R,
    cipher: ChaCha20Poly1305,
    seq: u64,
    buf: Vec<u8>,
    pos: usize,
    poisoned: bool,
}

impl<R: Read> EncryptedReader<R> {
    fn new(inner: R, mut key: [u8; 32]) -> Self {
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&key));
        key.zeroize();
        Self { inner, cipher, seq: 0, buf: Vec::new(), pos: 0, poisoned: false }
    }

    fn read_record(&mut self) -> io::Result<bool> {
        if self.poisoned {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "encrypted stream was poisoned by an earlier error"));
        }
        let mut len_buf = [0u8; 4];
        // Clean EOF only at a record boundary.
        let mut read = 0;
        while read < 4 {
            match self.inner.read(&mut len_buf[read..]) {
                Ok(0) if read == 0 => return Ok(false),
                Ok(0) => {
                    self.poisoned = true;
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated encrypted frame header"));
                }
                Ok(n) => read += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    if read > 0 {
                        self.poisoned = true;
                    }
                    return Err(e);
                }
            }
        }
        let ct_len = u32::from_le_bytes(len_buf) as usize;
        if !(TAG_LEN..=MAX_RECORD_CIPHERTEXT).contains(&ct_len) {
            self.poisoned = true;
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid encrypted record length"));
        }
        let mut ct = vec![0u8; ct_len];
        if let Err(e) = self.inner.read_exact(&mut ct) {
            self.poisoned = true;
            return Err(e);
        }
        let seq = self.seq;
        let Some(next_seq) = self.seq.checked_add(1) else {
            self.poisoned = true;
            return Err(io::Error::other("encrypted stream sequence overflow"));
        };
        self.seq = next_seq;
        let nonce = make_nonce(seq);
        let pt = match self.cipher.decrypt(&nonce, Payload { msg: &ct, aad: &len_buf }) {
            Ok(pt) => pt,
            Err(_) => {
                self.poisoned = true;
                return Err(io::Error::new(io::ErrorKind::InvalidData, "encrypted record authentication failed"));
            }
        };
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
    fn new(inner: W, mut key: [u8; 32]) -> Self {
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&key));
        key.zeroize();
        Self { inner, cipher, seq: 0 }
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

        // Flipping any ciphertext byte causes decryption failure and poisons the reader.
        let mut tampered = wire.clone();
        tampered[10] ^= 0x01;
        let (mut sr, _) = SessionCipher::derive(&sb, &transcript, false).wrap(tampered.as_slice(), io::sink());
        let mut out = Vec::new();
        assert!(sr.read_to_end(&mut out).is_err());
        assert!(sr.read(&mut [0u8; 4]).is_err(), "poisoned reader refuses subsequent reads");

        // Truncated wire causes unexpected EOF.
        let (mut sr, _) = SessionCipher::derive(&sb, &transcript, false).wrap(&wire[..wire.len() - 3], io::sink());
        let mut out = Vec::new();
        assert!(sr.read_to_end(&mut out).is_err());

        // Wrong direction key fails to authenticate.
        let (mut wrong_r, _) = SessionCipher::derive(&sa, &transcript, true).wrap(wire.as_slice(), io::sink());
        let mut out = Vec::new();
        assert!(wrong_r.read_to_end(&mut out).is_err());
    }

    #[test]
    fn rfc7748_x25519_and_rfc5869_hkdf_vectors() {
        // RFC 7748 §6.1 X25519 test vector.
        let alice_priv = unhex::<32>("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a").unwrap();
        let bob_pub = unhex::<32>("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f").unwrap();
        let expected_shared = "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742";
        let shared = MontgomeryPoint(bob_pub).mul_clamped(alice_priv).to_bytes();
        assert_eq!(hex(&shared), expected_shared);

        // RFC 5869 Appendix A.1 HKDF-SHA256 test case 1.
        let ikm = unhex::<22>("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b").unwrap();
        let salt = unhex::<13>("000102030405060708090a0b0c").unwrap();
        let info = unhex::<10>("f0f1f2f3f4f5f6f7f8f9").unwrap();
        let (t1, t2) = hkdf_derive_pair(&ikm, &salt, &info);
        let mut okm = [0u8; 42];
        okm[..32].copy_from_slice(&t1);
        okm[32..42].copy_from_slice(&t2[..10]);
        assert_eq!(hex(&okm), "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865");
    }

    #[test]
    fn cpace_mutual_authentication_and_mismatch() {
        let sid = [0x11u8; 32];
        // Same code + same sid -> identical confirmation tags.
        let client = CpacePeer::start("H7K9M2PR", &sid).unwrap();
        let host = CpacePeer::start("H7K9M2PR", &sid).unwrap();
        let (cpub, hpub) = (client.public, host.public);
        let (cpub_hex, hpub_hex) = (client.public_hex(), host.public_hex());
        let (hc1, cc1) = client.finish(&hpub_hex, &sid, &cpub, &hpub).unwrap();
        let (hc2, cc2) = host.finish(&cpub_hex, &sid, &cpub, &hpub).unwrap();
        assert_eq!(hc1, hc2);
        assert_eq!(cc1, cc2);
        assert_ne!(hc1, cc1, "host and client confirmation tags must be distinct");

        // Wrong code -> confirmation tags do not match.
        let client = CpacePeer::start("H7K9M2PR", &sid).unwrap();
        let rogue = CpacePeer::start("ZZZZZZZZ", &sid).unwrap();
        let (cpub, hpub) = (client.public, rogue.public);
        let (cpub_hex, hpub_hex) = (client.public_hex(), rogue.public_hex());
        let (hc_c, cc_c) = client.finish(&hpub_hex, &sid, &cpub, &hpub).unwrap();
        let (hc_r, cc_r) = rogue.finish(&cpub_hex, &sid, &cpub, &hpub).unwrap();
        assert_ne!(hc_c, hc_r);
        assert_ne!(cc_c, cc_r);

        // Different sid (MITM swapping a key) -> confirmation tags do not match.
        let other_sid = [0x22u8; 32];
        let client = CpacePeer::start("H7K9M2PR", &sid).unwrap();
        let host = CpacePeer::start("H7K9M2PR", &other_sid).unwrap();
        let (cpub, hpub) = (client.public, host.public);
        let (cpub_hex, hpub_hex) = (client.public_hex(), host.public_hex());
        let (hc_c, _) = client.finish(&hpub_hex, &sid, &cpub, &hpub).unwrap();
        let (hc_h, _) = host.finish(&cpub_hex, &other_sid, &cpub, &hpub).unwrap();
        assert_ne!(hc_c, hc_h);
    }
}
