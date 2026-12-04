//! HTTP client for a Meross device's local API: `POST /config` with a JSON
//! message whose header is signed with the device key.
//!
//! Checked on the real MSG100 (firmware 7.1.2):
//! - `sign = md5(messageId + key + timestamp)`; a bad sign gets
//!   `method: "ERROR"` with `{"error":{"code":5001,"detail":"sign error"}}`.
//! - A repeated `messageId` gets no reply at all: the device closes the
//!   connection. So every request needs a fresh one.
//! - Replies are `HTTP/1.1 200 OK` with `Connection: close` and no
//!   Content-Length, even for errors.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tracing::debug;

use crate::config::MerossDoor;

#[derive(Debug, thiserror::Error)]
pub enum MerossError {
    #[error("the device rejected the key (sign error)")]
    Sign,
    #[error("the device returned error {code}: {detail}")]
    Device { code: i64, detail: String },
    #[error("unexpected reply from the device: {0}")]
    Reply(String),
    #[error("could not reach the device: {0}")]
    Request(#[from] reqwest::Error),
}

/// The real device answers in well under a second.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(5);

pub struct MerossClient {
    http: reqwest::Client,
    url: String,
    from: String,
    key: String,
    counter: AtomicU64,
}

/// `md5(messageId + key + timestamp)`, as lowercase hex.
pub fn sign(message_id: &str, key: &str, timestamp: u64) -> String {
    format!(
        "{:x}",
        md5::compute(format!("{message_id}{key}{timestamp}"))
    )
}

impl MerossClient {
    pub fn new(base_url: impl Into<String>, key: impl Into<String>, timeout: Duration) -> Self {
        let base = base_url.into().trim_end_matches('/').to_string();
        let http = reqwest::Client::builder()
            .connect_timeout(timeout)
            .timeout(timeout)
            .build()
            .expect("reqwest client builds with static config");
        Self {
            http,
            url: format!("{base}/config"),
            from: format!("{base}/config"),
            key: key.into(),
            counter: AtomicU64::new(0),
        }
    }

    pub fn from_config(door: &MerossDoor) -> anyhow::Result<Self> {
        Ok(Self::new(
            door.base_url(),
            door.resolve_key()?,
            CALL_TIMEOUT,
        ))
    }

    /// A messageId never used before: md5 of the time, a counter and this
    /// client's address, so it stays unique across restarts and clients.
    fn message_id(&self) -> String {
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        format!("{:x}", md5::compute(format!("{nanos}-{n}-{:p}", self)))
    }

    /// Sends one message and returns the reply's `payload`. `GET` expects
    /// `GETACK`, `SET` expects `SETACK`.
    pub async fn request(
        &self,
        namespace: &str,
        method: &str,
        payload: Value,
    ) -> Result<Value, MerossError> {
        let message_id = self.message_id();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let body = json!({
            "header": {
                "messageId": message_id,
                "namespace": namespace,
                "method": method,
                "payloadVersion": 1,
                "from": self.from,
                "timestamp": timestamp,
                "timestampMs": 0,
                "sign": sign(&message_id, &self.key, timestamp),
            },
            "payload": payload,
        });
        debug!(request = %body, "meross request");
        let text = self
            .http
            .post(&self.url)
            .json(&body)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        debug!(reply = %text, "meross reply");
        parse_reply(&text, namespace, method)
    }
}

/// Checks a reply's header and returns its payload.
pub fn parse_reply(text: &str, namespace: &str, method: &str) -> Result<Value, MerossError> {
    let reply: Value =
        serde_json::from_str(text).map_err(|e| MerossError::Reply(format!("not JSON: {e}")))?;
    let header = &reply["header"];
    let got = header["method"].as_str().unwrap_or_default();
    let payload = reply["payload"].clone();
    if got == "ERROR" {
        let code = payload["error"]["code"].as_i64().unwrap_or_default();
        let detail = payload["error"]["detail"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        return Err(if code == 5001 {
            MerossError::Sign
        } else {
            MerossError::Device { code, detail }
        });
    }
    if got != format!("{method}ACK") || header["namespace"] != namespace {
        return Err(MerossError::Reply(format!(
            "expected {namespace} {method}ACK, got {} {got}",
            header["namespace"]
        )));
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_is_md5_of_message_id_key_timestamp() {
        // md5("abc" + "key" + "123") = md5("abckey123"), worked out separately
        // with `printf abckey123 | md5sum`.
        assert_eq!(sign("abc", "key", 123), "8dbf0c2e92c2087c6029e903c3d5a001");
    }

    #[test]
    fn message_ids_are_fresh() {
        let client = MerossClient::new("http://127.0.0.1:1", "k", CALL_TIMEOUT);
        let a = client.message_id();
        let b = client.message_id();
        assert_ne!(a, b);
        assert_eq!(a.len(), 32);
    }
}
