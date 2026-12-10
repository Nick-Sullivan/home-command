//! TCP client for a Kasa plug's local protocol (port 9999).
//!
//! Each message is a 4-byte big-endian length, then the JSON XOR-encrypted
//! with an autokey: the key starts at 171 and becomes each ciphertext byte.
//! There is no login.
//!
//! Checked on the real HS110(AU) (hw 2.0, fw 1.5.7):
//! - The codec reproduces the plug's reply bytes exactly.
//! - The plug keeps the connection open after replying, so a reply ends
//!   where its length prefix says, not at EOF.
//! - Replies are `{"<module>":{"<method>":{..., "err_code":0}}}`.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::debug;

use crate::config::KasaPlug;

#[derive(Debug, thiserror::Error)]
pub enum KasaError {
    #[error("could not reach the plug: {0}")]
    Io(#[from] std::io::Error),
    #[error("the plug didn't answer within {0:?}")]
    Timeout(Duration),
    #[error("the plug returned error {code}: {message}")]
    Device { code: i64, message: String },
    #[error("unexpected reply from the plug: {0}")]
    Reply(String),
}

/// The real plug answers in well under a second.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// No reply from a plug is anywhere near this big (sysinfo is under 1 KiB).
const MAX_REPLY: usize = 64 * 1024;

pub fn encrypt(plain: &[u8]) -> Vec<u8> {
    let mut key = 171u8;
    plain
        .iter()
        .map(|&b| {
            key ^= b;
            key
        })
        .collect()
}

pub fn decrypt(cipher: &[u8]) -> Vec<u8> {
    let mut key = 171u8;
    cipher
        .iter()
        .map(|&b| {
            let plain = b ^ key;
            key = b;
            plain
        })
        .collect()
}

/// A whole message on the wire: length prefix, then the encrypted JSON.
pub fn frame(plain: &[u8]) -> Vec<u8> {
    let len = u32::try_from(plain.len()).expect("messages are small");
    let mut out = len.to_be_bytes().to_vec();
    out.extend(encrypt(plain));
    out
}

pub struct KasaClient {
    addr: String,
    timeout: Duration,
}

impl KasaClient {
    /// `addr` is `host:port`.
    pub fn new(addr: impl Into<String>, timeout: Duration) -> Self {
        Self {
            addr: addr.into(),
            timeout,
        }
    }

    pub fn from_config(plug: &KasaPlug) -> Self {
        Self::new(plug.addr(), CALL_TIMEOUT)
    }

    /// Sends one message on a fresh connection and returns the whole reply.
    pub async fn request(&self, body: &Value) -> Result<Value, KasaError> {
        let text = body.to_string();
        debug!(request = %text, "kasa request");
        let reply = tokio::time::timeout(self.timeout, self.exchange(text.as_bytes()))
            .await
            .map_err(|_| KasaError::Timeout(self.timeout))??;
        let reply = String::from_utf8(reply)
            .map_err(|_| KasaError::Reply("not UTF-8 after decrypting".into()))?;
        debug!(reply = %reply, "kasa reply");
        serde_json::from_str(&reply).map_err(|e| KasaError::Reply(format!("not JSON: {e}")))
    }

    async fn exchange(&self, plain: &[u8]) -> Result<Vec<u8>, KasaError> {
        let mut sock = TcpStream::connect(&self.addr).await?;
        sock.write_all(&frame(plain)).await?;
        let len = sock.read_u32().await? as usize;
        if len > MAX_REPLY {
            return Err(KasaError::Reply(format!("reply claims {len} bytes")));
        }
        let mut cipher = vec![0; len];
        sock.read_exact(&mut cipher).await?;
        // Dropping the socket closes it; the plug would otherwise keep it.
        Ok(decrypt(&cipher))
    }

    /// Calls `module.method(args)` and returns that method's reply, failing
    /// on a non-zero `err_code`.
    pub async fn call(&self, module: &str, method: &str, args: Value) -> Result<Value, KasaError> {
        let reply = self.request(&json!({ module: { method: args } })).await?;
        method_reply(&reply, module, method)
    }
}

/// Picks `reply[module][method]` and checks its `err_code`.
pub fn method_reply(reply: &Value, module: &str, method: &str) -> Result<Value, KasaError> {
    let inner = &reply[module][method];
    if !inner.is_object() {
        return Err(KasaError::Reply(format!("no {module}.{method} in {reply}")));
    }
    match inner["err_code"].as_i64() {
        Some(0) | None => Ok(inner.clone()),
        Some(code) => Err(KasaError::Device {
            code,
            message: inner["err_msg"].as_str().unwrap_or_default().to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_round_trips_and_chains_the_key() {
        let plain = br#"{"system":{"get_sysinfo":{}}}"#;
        let cipher = encrypt(plain);
        // First byte: '{' (0x7b) ^ 171 (0xab) = 0xd0; then each byte keys the next.
        assert_eq!(cipher[0], 0xd0);
        assert_eq!(cipher[1], cipher[0] ^ b'"');
        assert_eq!(decrypt(&cipher), plain);
    }

    #[test]
    fn frame_prefixes_the_length() {
        let f = frame(b"{}");
        assert_eq!(&f[..4], &[0, 0, 0, 2]);
        assert_eq!(decrypt(&f[4..]), b"{}");
    }

    #[test]
    fn err_code_is_checked() {
        let ok = json!({"system":{"set_relay_state":{"err_code":0}}});
        assert!(method_reply(&ok, "system", "set_relay_state").is_ok());
        let bad = json!({"system":{"get_foo":{"err_code":-2,"err_msg":"member not support"}}});
        assert!(matches!(
            method_reply(&bad, "system", "get_foo"),
            Err(KasaError::Device { code: -2, .. })
        ));
        assert!(matches!(
            method_reply(&json!({}), "system", "get_sysinfo"),
            Err(KasaError::Reply(_))
        ));
    }
}
