//! HTTP client for the Dahua CGI API, which uses Digest auth.
//!
//! The first request gets a 401 with a challenge; we answer it and keep the
//! challenge so later requests authenticate up front (digest_auth bumps the
//! nonce count each time). If the camera rotates its nonce we just get another
//! 401 and answer that.

use std::time::Duration;

use digest_auth::{AuthContext, WwwAuthenticateHeader};
use reqwest::{Response, StatusCode, header};
use tokio::sync::Mutex;

use crate::config::DahuaDevice;

#[derive(Debug, thiserror::Error)]
pub enum DahuaError {
    #[error("camera rejected the username or password (HTTP 401)")]
    Auth,
    #[error("camera returned HTTP {status} for {path}: {body}")]
    Status {
        status: StatusCode,
        path: String,
        body: String,
    },
    #[error("bad Digest challenge from camera: {0}")]
    Challenge(String),
    #[error("could not reach camera: {0}")]
    Request(#[from] reqwest::Error),
}

/// Timeout for ordinary request/response calls. Long-lived streams use
/// [`DahuaClient::get_stream`], which has none.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

pub struct DahuaClient {
    http: reqwest::Client,
    base_url: String,
    user: String,
    password: String,
    challenge: Mutex<Option<WwwAuthenticateHeader>>,
}

impl DahuaClient {
    pub fn new(
        base_url: impl Into<String>,
        user: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .expect("reqwest client builds with static config");
        Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            user: user.into(),
            password: password.into(),
            challenge: Mutex::new(None),
        }
    }

    pub fn from_config(cam: &DahuaDevice) -> anyhow::Result<Self> {
        Ok(Self::new(
            cam.base_url(),
            &cam.user,
            cam.resolve_password()?,
        ))
    }

    /// GET `path` (path plus query, e.g. `/cgi-bin/magicBox.cgi?action=...`)
    /// and return the body as text.
    pub async fn get_text(&self, path: &str) -> Result<String, DahuaError> {
        Ok(self.get(path, Some(CALL_TIMEOUT)).await?.text().await?)
    }

    pub async fn get_bytes(
        &self,
        path: &str,
    ) -> Result<(Option<String>, bytes::Bytes), DahuaError> {
        let resp = self.get(path, Some(CALL_TIMEOUT)).await?;
        let content_type = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        Ok((content_type, resp.bytes().await?))
    }

    /// GET a long-lived response (e.g. the event stream). The caller reads
    /// the body incrementally and is responsible for staleness detection.
    pub async fn get_stream(&self, path: &str) -> Result<Response, DahuaError> {
        self.get(path, None).await
    }

    async fn get(&self, path: &str, timeout: Option<Duration>) -> Result<Response, DahuaError> {
        // Try with the cached challenge (if any), then once more with a fresh
        // one if the camera says no.
        for attempt in 0..2 {
            let auth = self.authorization(path).await?;
            let mut req = self.http.get(format!("{}{}", self.base_url, path));
            if let Some(t) = timeout {
                req = req.timeout(t);
            }
            if let Some(auth) = auth {
                req = req.header(header::AUTHORIZATION, auth);
            }
            let resp = req.send().await?;

            if resp.status() == StatusCode::UNAUTHORIZED {
                // A 401 straight after answering a fresh challenge means the
                // credentials are wrong. Otherwise (no challenge yet, or a
                // stale nonce) answer the new challenge and go again.
                if attempt == 1 {
                    return Err(DahuaError::Auth);
                }
                *self.challenge.lock().await = Some(parse_challenge(&resp)?);
                continue;
            }
            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                return Err(DahuaError::Status {
                    status,
                    path: path.to_string(),
                    body: body.trim().chars().take(200).collect(),
                });
            }
            return Ok(resp);
        }
        Err(DahuaError::Auth)
    }

    async fn authorization(&self, path: &str) -> Result<Option<String>, DahuaError> {
        let mut guard = self.challenge.lock().await;
        let Some(challenge) = guard.as_mut() else {
            return Ok(None);
        };
        let ctx = AuthContext::new(self.user.as_str(), self.password.as_str(), path);
        let answer = challenge
            .respond(&ctx)
            .map_err(|e| DahuaError::Challenge(e.to_string()))?;
        Ok(Some(answer.to_header_string()))
    }
}

fn parse_challenge(resp: &Response) -> Result<WwwAuthenticateHeader, DahuaError> {
    let header = resp
        .headers()
        .get_all(header::WWW_AUTHENTICATE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.trim_start().to_ascii_lowercase().starts_with("digest"))
        .ok_or_else(|| {
            DahuaError::Challenge("401 without a Digest WWW-Authenticate header".into())
        })?;
    digest_auth::parse(header).map_err(|e| DahuaError::Challenge(e.to_string()))
}
