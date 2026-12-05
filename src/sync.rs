//! Send clips between computers on a LAN: AES-256-GCM with a shared password.
use crate::store::{Formats, MAX_CLIP_BYTES, now};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

const MAGIC: &[u8; 4] = b"RJC1";
const MAX_FRAME: usize = MAX_CLIP_BYTES * 3 / 2;
/// Seconds; computers need roughly synced clocks.
pub const MAX_AGE: f64 = 120.0;
const TIMEOUT: Duration = Duration::from_secs(20);
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTIONS: usize = 8;
const PER_HOST: usize = 2;
/// A sniffed frame can be attacked offline, so short passwords are refused.
pub const MIN_PASSWORD: usize = 16;

pub type Key = [u8; 32];

#[derive(Serialize, Deserialize)]
struct Body {
    ts: f64,
    formats: BTreeMap<String, String>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub fn derive_key(password: &str) -> io::Result<Key> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(invalid(&format!(
            "kata sandi sinkronisasi minimal {MIN_PASSWORD} karakter"
        )));
    }
    // Fixed salt so peers derive the same key without a handshake.
    let params = scrypt::Params::new(15, 8, 1).map_err(|_| invalid("scrypt"))?;
    let mut key = [0u8; 32];
    scrypt::scrypt(
        password.as_bytes(),
        b"rj-clipboard-sync-v1",
        &params,
        &mut key,
    )
    .map_err(|_| invalid("scrypt"))?;
    Ok(key)
}

pub fn seal(key: &Key, formats: &Formats, ts: f64) -> io::Result<Vec<u8>> {
    let body = serde_json::to_vec(&Body {
        ts,
        formats: formats
            .iter()
            .map(|(t, d)| (t.clone(), B64.encode(d)))
            .collect(),
    })?;
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).map_err(|_| invalid("random"))?;
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| invalid("key"))?;
    let sealed = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: &body,
                aad: MAGIC,
            },
        )
        .map_err(|_| invalid("encrypt"))?;
    Ok([nonce.as_slice(), &sealed].concat())
}

/// Nonces already accepted, optionally persisted so a restart cannot be replayed.
#[derive(Default)]
pub struct Seen {
    nonces: HashMap<String, f64>,
    file: Option<PathBuf>,
}

impl Seen {
    pub fn load(file: PathBuf) -> Self {
        let nonces = std::fs::read(&file)
            .ok()
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default();
        Self {
            nonces,
            file: Some(file),
        }
    }

    fn insert(&mut self, nonce: &[u8], at: f64) -> bool {
        self.nonces.retain(|_, stamp| at - *stamp <= 2.0 * MAX_AGE);
        let fresh = self.nonces.insert(B64.encode(nonce), at).is_none();
        if let (true, Some(file)) = (fresh, &self.file)
            && let Ok(data) = serde_json::to_vec(&self.nonces)
            && let Err(error) = crate::config::write_private(file, &data)
        {
            eprintln!("rj-clipboard: replay cache: {error}");
        }
        fresh
    }
}

/// Decrypt a frame. Fails on wrong password, tampering, old or replayed frames.
pub fn unseal(key: &Key, frame: &[u8], seen: &mut Seen, at: f64) -> io::Result<Formats> {
    let (nonce, sealed) = frame
        .split_at_checked(12)
        .ok_or_else(|| invalid("short frame"))?;
    let array: [u8; 12] = nonce.try_into().map_err(|_| invalid("nonce"))?;
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| invalid("key"))?;
    let plain = cipher
        .decrypt(
            &Nonce::from(array),
            Payload {
                msg: sealed,
                aad: MAGIC,
            },
        )
        .map_err(|_| invalid("bad frame"))?;
    let body: Body = serde_json::from_slice(&plain)?;
    if !body.ts.is_finite() || (at - body.ts).abs() > MAX_AGE {
        return Err(invalid("stale frame"));
    }
    let formats = body
        .formats
        .into_iter()
        .map(|(t, d)| B64.decode(d).map(|d| (t, d)))
        .collect::<Result<Formats, _>>()
        .map_err(|_| invalid("bad data"))?;
    if !seen.insert(nonce, at) {
        return Err(invalid("replayed frame"));
    }
    Ok(formats)
}

fn read_before(stream: &mut TcpStream, buffer: &mut [u8], deadline: Instant) -> io::Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        let end = buffer.len().min(filled + 65536);
        match stream.read(&mut buffer[filled..end])? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => filled += n,
        }
    }
    Ok(())
}

fn receive(stream: &mut TcpStream, key: &Key, seen: &Mutex<Seen>) -> io::Result<Formats> {
    let start = Instant::now();
    let mut header = [0u8; 8];
    read_before(stream, &mut header, start + HEADER_TIMEOUT)?;
    let size = u32::from_be_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if &header[..4] != MAGIC || size > MAX_FRAME {
        return Err(invalid("bad header"));
    }
    // grow as bytes arrive so a bare header cannot reserve megabytes
    let mut frame = Vec::new();
    while frame.len() < size {
        let at = frame.len();
        frame.resize(size.min(at + 65536), 0);
        read_before(stream, &mut frame[at..], start + TIMEOUT)?;
    }
    let mut seen = seen.lock().map_err(|_| invalid("lock"))?;
    unseal(key, &frame, &mut seen, now())
}

pub struct Server {
    pub port: u16,
    stop: Arc<AtomicBool>,
}

impl Server {
    pub fn start(
        key: Key,
        host: &str,
        port: u16,
        seen: Arc<Mutex<Seen>>,
        on_clip: impl Fn(Formats) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((host, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let on_clip = Arc::new(on_clip);
        let active: Arc<Mutex<Vec<IpAddr>>> = Arc::default();
        std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                let Ok((mut stream, address)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let host = address.ip();
                {
                    let Ok(mut hosts) = active.lock() else { break };
                    if hosts.len() >= MAX_CONNECTIONS
                        || hosts.iter().filter(|h| **h == host).count() >= PER_HOST
                    {
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    hosts.push(host);
                }
                let (active, seen, on_clip) = (active.clone(), seen.clone(), on_clip.clone());
                std::thread::spawn(move || {
                    let _ = stream.set_nonblocking(false);
                    if let Ok(formats) = receive(&mut stream, &key, &seen) {
                        on_clip(formats);
                    }
                    if let Ok(mut hosts) = active.lock()
                        && let Some(i) = hosts.iter().position(|h| *h == host)
                    {
                        hosts.swap_remove(i);
                    }
                });
            }
        });
        Ok(Self { port, stop })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // wait until the listener is closed so the port can be reused
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// "host", "host:port", "::1" or "[::1]:port".
pub fn parse_peer(peer: &str, default_port: u16) -> (String, u16) {
    let peer = peer.trim();
    if let Some((host, port)) = peer.rsplit_once(':')
        && let Ok(port) = port.parse()
        && (!host.contains(':') || host.starts_with('['))
    {
        return (host.trim_matches(['[', ']']).to_string(), port);
    }
    (peer.trim_matches(['[', ']']).to_string(), default_port)
}

pub fn send(key: &Key, peer: &str, default_port: u16, formats: &Formats) -> io::Result<()> {
    let frame = seal(key, formats, now())?;
    if frame.len() > MAX_FRAME {
        return Err(invalid("clip too large"));
    }
    let (host, port) = parse_peer(peer, default_port);
    // a name may resolve to IPv6 first while the peer listens on IPv4
    let mut failure = invalid("unknown host");
    let mut stream = (host.as_str(), port)
        .to_socket_addrs()?
        .find_map(|address| {
            TcpStream::connect_timeout(&address, TIMEOUT)
                .map_err(|e| failure = e)
                .ok()
        })
        .ok_or(failure)?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.write_all(MAGIC)?;
    stream.write_all(&(frame.len() as u32).to_be_bytes())?;
    stream.write_all(&frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::text_formats;

    const PASSWORD: &str = "sandi-uji-yang-panjang";

    #[test]
    fn rejects_wrong_key_tamper_replay_stale() {
        let key = derive_key(PASSWORD).unwrap();
        let other = derive_key("sandi-lain-yang-panjang").unwrap();
        let frame = seal(&key, &text_formats("x"), 1000.0).unwrap();
        let mut seen = Seen::default();
        let mut tampered = frame.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(unseal(&other, &frame, &mut seen, 1000.0).is_err());
        assert!(unseal(&key, &tampered, &mut seen, 1000.0).is_err());
        assert!(unseal(&key, &frame[..5], &mut seen, 1000.0).is_err());
        assert!(unseal(&key, &frame, &mut Seen::default(), 1000.0 + MAX_AGE + 1.0).is_err());
        assert_eq!(
            unseal(&key, &frame, &mut seen, 1000.0).unwrap(),
            text_formats("x")
        );
        assert!(unseal(&key, &frame, &mut seen, 1001.0).is_err());
        assert!(derive_key("pendek").is_err());
    }

    #[test]
    fn replay_cache_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("seen");
        let key = derive_key(PASSWORD).unwrap();
        let frame = seal(&key, &text_formats("x"), 1000.0).unwrap();
        assert!(unseal(&key, &frame, &mut Seen::load(file.clone()), 1000.0).is_ok());
        assert!(unseal(&key, &frame, &mut Seen::load(file), 1001.0).is_err());
    }

    #[test]
    fn over_loopback() {
        let key = derive_key(PASSWORD).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let server = Server::start(key, "127.0.0.1", 0, Arc::default(), move |f| {
            tx.send(f).unwrap();
        })
        .unwrap();
        // garbage first must not break the server
        TcpStream::connect(("127.0.0.1", server.port))
            .unwrap()
            .write_all(b"GET / HTTP")
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        send(
            &key,
            &format!("127.0.0.1:{}", server.port),
            0,
            &text_formats("halo"),
        )
        .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            text_formats("halo")
        );
    }

    #[test]
    fn peers() {
        assert_eq!(parse_peer("pc", 5), ("pc".into(), 5));
        assert_eq!(parse_peer("pc:9", 5), ("pc".into(), 9));
        assert_eq!(parse_peer("fe80::1", 5), ("fe80::1".into(), 5));
        assert_eq!(parse_peer("[::1]:9", 5), ("::1".into(), 9));
    }
}
