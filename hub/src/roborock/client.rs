//! TCP client for a Roborock's local protocol (port 58867), version `1.0`.
//!
//! On the wire, all big-endian: length (u32), then `1.0`, seq, random,
//! timestamp (u32 each), type (u16), payload length (u16), payload, and the
//! CRC32 of everything after the length. Payloads are AES-128-ECB, with a key
//! made from the local key and the message's own timestamp.
//!
//! Checked on a real `roborock.vacuum.a210`, 2026-12-25:
//! - The codec reproduces its reply bytes exactly.
//! - Messages without a payload have no payload length either, and the
//!   vacuum's have no CRC.
//! - A request gets an empty type 5, then the answer as type 4 with the
//!   vacuum's own `seq`. Only the `id` inside ties it to the request.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes::Aes128;
use aes::cipher::{Block, BlockDecrypt, BlockEncrypt, KeyInit};
use anyhow::Result;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::debug;

use super::status::{Status, parse_status};
use crate::config::RoborockVacuum;

#[derive(Debug, thiserror::Error)]
pub enum RoborockError {
    #[error("could not reach the vacuum: {0}")]
    Io(#[from] std::io::Error),
    #[error("the vacuum didn't answer within {0:?}")]
    Timeout(Duration),
    #[error("the vacuum said hello but not its status within {0:?}: is its key right?")]
    NoStatus(Duration),
    #[error("the vacuum returned an error: {0}")]
    Device(String),
    #[error("unexpected reply from the vacuum: {0}")]
    Reply(String),
}

/// For a whole read. The real vacuum answers in under 0.2 s.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// No status is anywhere near this big (about 1.3 KiB).
const MAX_MESSAGE: usize = 64 * 1024;

const VERSION: &[u8; 3] = b"1.0";
/// Version, seq, random, timestamp and type.
const HEADER: usize = 17;
const BLOCK: usize = 16;
/// The same for every Roborock (from python-roborock).
const SALT: &[u8] = b"TXdfu$jyZ#TZHsg4";

pub const HELLO: u16 = 0;
pub const HELLO_REPLY: u16 = 1;
pub const PING: u16 = 2;
pub const PING_REPLY: u16 = 3;
/// A request, and also the answer to one.
pub const RPC: u16 = 4;
/// Acknowledges a request. Empty: the answer comes separately.
pub const ACK: u16 = 5;

fn bad(why: impl Into<String>) -> RoborockError {
    RoborockError::Reply(why.into())
}

fn cipher(key: &str, timestamp: u32) -> Aes128 {
    let hex = format!("{timestamp:08x}").into_bytes();
    let mut input: Vec<u8> = [5, 6, 3, 7, 1, 2, 0, 4].map(|i: usize| hex[i]).to_vec();
    input.extend(key.as_bytes());
    input.extend(SALT);
    Aes128::new(&md5::compute(input).0.into())
}

fn encrypt(plain: &[u8], key: &str, timestamp: u32) -> Vec<u8> {
    let cipher = cipher(key, timestamp);
    // PKCS#7: always padded, by as many bytes as the padding's value.
    let pad = BLOCK - plain.len() % BLOCK;
    let mut out = plain.to_vec();
    out.resize(plain.len() + pad, pad as u8);
    for block in out.chunks_exact_mut(BLOCK) {
        cipher.encrypt_block(Block::<Aes128>::from_mut_slice(block));
    }
    out
}

fn decrypt(encrypted: &[u8], key: &str, timestamp: u32) -> Result<Vec<u8>, RoborockError> {
    if encrypted.is_empty() || !encrypted.len().is_multiple_of(BLOCK) {
        return Err(bad(format!("{} encrypted bytes", encrypted.len())));
    }
    let cipher = cipher(key, timestamp);
    let mut out = encrypted.to_vec();
    for block in out.chunks_exact_mut(BLOCK) {
        cipher.decrypt_block(Block::<Aes128>::from_mut_slice(block));
    }
    let pad = out[out.len() - 1];
    let start = out.len().saturating_sub(pad as usize);
    if !(1..=BLOCK).contains(&(pad as usize)) || out[start..].iter().any(|&b| b != pad) {
        return Err(bad("it doesn't decrypt: is the vacuum's key right?"));
    }
    out.truncate(start);
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub seq: u32,
    pub random: u32,
    pub timestamp: u32,
    pub kind: u16,
    /// Decrypted. Empty for a message without one.
    pub payload: Vec<u8>,
}

impl Message {
    /// The whole message as sent, length prefix included.
    pub fn encode(&self, key: &str) -> Vec<u8> {
        let mut body = VERSION.to_vec();
        for n in [self.seq, self.random, self.timestamp] {
            body.extend(n.to_be_bytes());
        }
        body.extend(self.kind.to_be_bytes());
        if !self.payload.is_empty() {
            let encrypted = encrypt(&self.payload, key, self.timestamp);
            let len = u16::try_from(encrypted.len()).expect("messages are small");
            body.extend(len.to_be_bytes());
            body.extend(encrypted);
        }
        body.extend(crc32fast::hash(&body).to_be_bytes());
        let len = u32::try_from(body.len()).expect("messages are small");
        let mut out = len.to_be_bytes().to_vec();
        out.extend(body);
        out
    }

    /// Reads one message, without its length prefix.
    pub fn decode(body: &[u8], key: &str) -> Result<Self, RoborockError> {
        if body.len() < HEADER {
            return Err(bad(format!("a {}-byte message", body.len())));
        }
        let (header, rest) = body.split_at(HEADER);
        if !header.starts_with(VERSION) {
            return Err(bad(format!(
                "protocol {:?}, not 1.0",
                String::from_utf8_lossy(&header[..3])
            )));
        }
        let u32_at = |b: &[u8], i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let timestamp = u32_at(header, 11);
        let crc_ok = || {
            let (covered, crc) = body.split_at(body.len() - 4);
            crc32fast::hash(covered) == u32_at(crc, 0)
        };
        let payload = match rest.len() {
            // The vacuum's empty messages end here, or in four zero bytes.
            0 => Vec::new(),
            4 if rest == [0; 4] || crc_ok() => Vec::new(),
            n if n > 6 => {
                if !crc_ok() {
                    return Err(bad("wrong checksum"));
                }
                let encrypted = &rest[2..n - 4];
                if usize::from(u16::from_be_bytes([rest[0], rest[1]])) != encrypted.len() {
                    return Err(bad("wrong payload length"));
                }
                decrypt(encrypted, key, timestamp)?
            }
            n => return Err(bad(format!("{n} bytes after the header"))),
        };
        Ok(Self {
            seq: u32_at(header, 3),
            random: u32_at(header, 7),
            timestamp,
            kind: u16::from_be_bytes([header[15], header[16]]),
            payload,
        })
    }
}

/// The payload that asks for the status: the only request the hub makes.
pub fn status_request(id: u32, timestamp: u32) -> Vec<u8> {
    let inner = json!({ "id": id, "method": "get_status", "params": [] }).to_string();
    json!({ "dps": { "101": inner }, "t": timestamp })
        .to_string()
        .into_bytes()
}

/// The answer to request `id`, or `None` if the payload is something else.
pub fn answer(payload: &[u8], id: u32) -> Result<Option<Value>, RoborockError> {
    let not_json = |e| bad(format!("not JSON: {e}"));
    let outer: Value = serde_json::from_slice(payload).map_err(not_json)?;
    let Some(inner) = outer["dps"]["102"].as_str() else {
        return Ok(None);
    };
    let inner: Value = serde_json::from_str(inner).map_err(not_json)?;
    if inner["id"] != id {
        return Ok(None);
    }
    if !inner["error"].is_null() {
        return Err(RoborockError::Device(inner["error"].to_string()));
    }
    Ok(Some(inner["result"].clone()))
}

fn random_u32() -> u32 {
    let mut bytes = [0; 4];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system's random numbers");
    u32::from_be_bytes(bytes)
}

fn now() -> u32 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs() as u32)
}

async fn read_message(sock: &mut TcpStream, key: &str) -> Result<Message, RoborockError> {
    let len = sock.read_u32().await? as usize;
    if len > MAX_MESSAGE {
        return Err(bad(format!("a message claims {len} bytes")));
    }
    let mut body = vec![0; len];
    sock.read_exact(&mut body).await?;
    Message::decode(&body, key)
}

pub struct RoborockClient {
    addr: String,
    key: String,
    timeout: Duration,
}

impl RoborockClient {
    /// `addr` is `host:port`.
    pub fn new(addr: impl Into<String>, key: impl Into<String>, timeout: Duration) -> Self {
        Self {
            addr: addr.into(),
            key: key.into(),
            timeout,
        }
    }

    pub fn from_config(vacuum: &RoborockVacuum) -> Result<Self> {
        Ok(Self::new(
            vacuum.addr(),
            vacuum.resolve_key()?,
            CALL_TIMEOUT,
        ))
    }

    /// Reads the vacuum's status, on a connection of its own.
    pub async fn status(&self) -> Result<Status, RoborockError> {
        let mut greeted = false;
        match tokio::time::timeout(self.timeout, self.read_status(&mut greeted)).await {
            Ok(result) => result,
            Err(_) if greeted => Err(RoborockError::NoStatus(self.timeout)),
            Err(_) => Err(RoborockError::Timeout(self.timeout)),
        }
    }

    async fn read_status(&self, greeted: &mut bool) -> Result<Status, RoborockError> {
        let mut sock = TcpStream::connect(&self.addr).await?;
        let hello = Message {
            seq: 1,
            random: random_u32(),
            timestamp: now(),
            kind: HELLO,
            payload: Vec::new(),
        };
        sock.write_all(&hello.encode(&self.key)).await?;
        while read_message(&mut sock, &self.key).await?.kind != HELLO_REPLY {}
        *greeted = true;

        let (id, timestamp) = (10_000 + random_u32() % 20_000, now());
        let request = Message {
            seq: 2,
            random: random_u32(),
            timestamp,
            kind: RPC,
            payload: status_request(id, timestamp),
        };
        sock.write_all(&request.encode(&self.key)).await?;
        loop {
            let message = read_message(&mut sock, &self.key).await?;
            if message.payload.is_empty() {
                continue;
            }
            if let Some(result) = answer(&message.payload, id)? {
                debug!(%result, "roborock status");
                return parse_status(&result);
            }
        }
    }
}
