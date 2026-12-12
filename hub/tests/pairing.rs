//! Pairing and the phone API over real TLS on localhost: a client stands in
//! for the phone, with a P-256 key like the Android Keystore's and the same
//! signature format (ASN.1 DER ECDSA, as Java's `SHA256withECDSA` makes).
//! The phone side itself is checked on the phone.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use hub::api::{ApiState, serve_tls};
use hub::pairing::{self, HubCa, PairReply, Pairing};
use hub::tls::TlsListener;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::net::TcpListener;

struct Hub {
    url: String,
    dir: PathBuf,
    ca_der: Vec<u8>,
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The phone API on a free localhost port, with its own state folder.
async fn hub(tag: &str) -> Hub {
    let dir = std::env::temp_dir().join(format!("hub-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = HubCa::load_or_create(&dir).unwrap();
    let ca_der = ca.cert_der().to_vec();
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://localhost:{}", tcp.local_addr().unwrap().port());
    let listener = TlsListener::new(tcp, ca.server_config().unwrap()).unwrap();
    let pairing = Arc::new(Pairing::new(dir.clone(), ca));
    // No go2rtc: the routes used here don't need it.
    let state = ApiState::new(vec![], "http://127.0.0.1:9");
    tokio::spawn(async move { serve_tls(listener, state, pairing).await.unwrap() });
    Hub { url, dir, ca_der }
}

/// A phone's key: P-256, as the Keystore makes.
struct PhoneKey {
    pkcs8: Vec<u8>,
    spki: Vec<u8>,
}

impl PhoneKey {
    fn new() -> Self {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        Self {
            pkcs8: key.serialize_der(),
            spki: rcgen::PublicKeyData::subject_public_key_info(&key),
        }
    }

    fn sign(&self, message: &[u8]) -> Vec<u8> {
        let rng = ring::rand::SystemRandom::new();
        let key = ring::signature::EcdsaKeyPair::from_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
            &self.pkcs8,
            &rng,
        )
        .unwrap();
        key.sign(&rng, message).unwrap().as_ref().to_vec()
    }

    fn pair_body(&self, code: &str) -> Value {
        json!({
            "code": code,
            "public_key": B64.encode(&self.spki),
            "signature": B64.encode(self.sign(&pairing::signed_message(code))),
        })
    }

    /// The phone's TLS identity once it has its certificate.
    fn identity(&self, cert_der: &[u8]) -> reqwest::Identity {
        let pem = format!(
            "{}{}",
            pem("CERTIFICATE", cert_der),
            pem("PRIVATE KEY", &self.pkcs8)
        );
        reqwest::Identity::from_pem(pem.as_bytes()).unwrap()
    }
}

fn pem(label: &str, der: &[u8]) -> String {
    let b64 = B64.encode(der);
    let lines: Vec<&str> = b64
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        lines.join("\n")
    )
}

/// A client that trusts only the hub's CA, showing `identity` if given.
fn client(hub: &Hub, identity: Option<reqwest::Identity>) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .use_rustls_tls()
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_der(&hub.ca_der).unwrap())
        .timeout(Duration::from_secs(5));
    if let Some(identity) = identity {
        builder = builder.identity(identity);
    }
    builder.build().unwrap()
}

async fn status(client: &reqwest::Client, url: String) -> StatusCode {
    client.get(url).send().await.unwrap().status()
}

async fn pair(hub: &Hub, body: &Value) -> reqwest::Response {
    client(hub, None)
        .post(format!("{}/api/pair", hub.url))
        .json(body)
        .send()
        .await
        .unwrap()
}

/// Pairs `key` as `name`, returning its certificate.
async fn paired(hub: &Hub, name: &str, key: &PhoneKey) -> Vec<u8> {
    let waiting = pairing::start_waiting(&hub.dir, name, pairing::CODE_LIFETIME).unwrap();
    let resp = pair(hub, &key.pair_body(&waiting.code)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let reply: PairReply = resp.json().await.unwrap();
    assert_eq!(reply.name, name);
    assert_eq!(B64.decode(&reply.ca).unwrap(), hub.ca_der);
    B64.decode(&reply.certificate).unwrap()
}

#[tokio::test]
async fn without_a_certificate_only_health_answers() {
    let hub = hub("nocert").await;
    let anyone = client(&hub, None);
    assert_eq!(
        status(&anyone, format!("{}/api/health", hub.url)).await,
        StatusCode::OK
    );
    let resp = anyone
        .post(format!("{}/api/garage-door", hub.url))
        .json(&json!({"action": "open"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"], "This phone isn't paired with the hub.");
    assert_eq!(
        status(&anyone, format!("{}/api/lights", hub.url)).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_paired_phone_gets_in_until_it_is_unpaired() {
    let hub = hub("paired").await;
    let key = PhoneKey::new();
    let cert = paired(&hub, "nick-pixel", &key).await;
    assert_eq!(
        pairing::waiting(&hub.dir).unwrap(),
        None,
        "the code is used up"
    );

    let phone = client(&hub, Some(key.identity(&cert)));
    let lights = format!("{}/api/lights", hub.url);
    assert_eq!(status(&phone, lights.clone()).await, StatusCode::OK);
    let listed = pairing::phones(&hub.dir).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].fingerprint, pairing::fingerprint(&cert));

    assert!(pairing::remove_phone(&hub.dir, "nick-pixel").unwrap());
    // The same connection or a new one: refused from the next request.
    assert_eq!(status(&phone, lights.clone()).await, StatusCode::FORBIDDEN);
    let fresh = client(&hub, Some(key.identity(&cert)));
    assert_eq!(status(&fresh, lights).await, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn pairing_a_name_again_replaces_the_old_phone() {
    let hub = hub("repair").await;
    let old_key = PhoneKey::new();
    let old = paired(&hub, "nick-pixel", &old_key).await;
    let new_key = PhoneKey::new();
    let new = paired(&hub, "nick-pixel", &new_key).await;
    let lights = format!("{}/api/lights", hub.url);
    let old_phone = client(&hub, Some(old_key.identity(&old)));
    assert_eq!(
        status(&old_phone, lights.clone()).await,
        StatusCode::FORBIDDEN
    );
    let new_phone = client(&hub, Some(new_key.identity(&new)));
    assert_eq!(status(&new_phone, lights).await, StatusCode::OK);
}

#[tokio::test]
async fn a_code_works_once() {
    let hub = hub("once").await;
    let waiting = pairing::start_waiting(&hub.dir, "a", pairing::CODE_LIFETIME).unwrap();
    let key = PhoneKey::new();
    assert_eq!(
        pair(&hub, &key.pair_body(&waiting.code)).await.status(),
        StatusCode::OK
    );
    let again = pair(&hub, &PhoneKey::new().pair_body(&waiting.code)).await;
    assert_eq!(again.status(), StatusCode::FORBIDDEN);
    let body: Value = again.json().await.unwrap();
    assert_eq!(
        body["error"],
        "The hub isn't expecting a phone. Make a new pairing code."
    );
}

#[tokio::test]
async fn an_expired_code_is_refused() {
    let hub = hub("expired").await;
    let waiting = pairing::start_waiting(&hub.dir, "a", Duration::ZERO).unwrap();
    let resp = pair(&hub, &PhoneKey::new().pair_body(&waiting.code)).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(
        body["error"],
        "The pairing code has expired. Make a new one."
    );
    assert!(pairing::phones(&hub.dir).unwrap().is_empty());
}

#[tokio::test]
async fn five_wrong_codes_throw_the_code_away() {
    let hub = hub("wrong").await;
    let waiting = pairing::start_waiting(&hub.dir, "a", pairing::CODE_LIFETIME).unwrap();
    let key = PhoneKey::new();
    for _ in 0..5 {
        let resp = pair(&hub, &key.pair_body("guess")).await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["error"], "Wrong pairing code.");
    }
    assert_eq!(pairing::waiting(&hub.dir).unwrap(), None);
    // Even the right code is too late now.
    let resp = pair(&hub, &key.pair_body(&waiting.code)).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_key_must_sign_the_code() {
    let hub = hub("pop").await;
    let waiting = pairing::start_waiting(&hub.dir, "a", pairing::CODE_LIFETIME).unwrap();
    let key = PhoneKey::new();
    let other = PhoneKey::new();
    // Signed by a different key than the one sent.
    let mut body = key.pair_body(&waiting.code);
    body["signature"] = json!(B64.encode(other.sign(&pairing::signed_message(&waiting.code))));
    let resp = pair(&hub, &body).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    // Not a P-256 key at all.
    let mut body = key.pair_body(&waiting.code);
    body["public_key"] = json!(B64.encode(b"not a key"));
    assert_eq!(pair(&hub, &body).await.status(), StatusCode::BAD_REQUEST);
    assert!(pairing::phones(&hub.dir).unwrap().is_empty());
    // The code still works for the real phone.
    assert_eq!(
        pair(&hub, &key.pair_body(&waiting.code)).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_certificate_from_another_ca_fails_the_handshake() {
    let hub = hub("otherca").await;
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::default();
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth];
    let cert = params.self_signed(&key).unwrap();
    let identity =
        reqwest::Identity::from_pem(format!("{}{}", cert.pem(), key.serialize_pem()).as_bytes())
            .unwrap();
    let stranger = client(&hub, Some(identity));
    assert!(
        stranger
            .get(format!("{}/api/health", hub.url))
            .send()
            .await
            .is_err()
    );
}

#[tokio::test]
async fn the_hub_is_checked_against_its_ca() {
    let hub = hub("pin").await;
    // A client pinning a different hub's CA refuses this one.
    let other_dir = hub.dir.with_extension("other");
    let other = HubCa::load_or_create(&other_dir).unwrap();
    let wrong = reqwest::Client::builder()
        .use_rustls_tls()
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_der(other.cert_der()).unwrap())
        .build()
        .unwrap();
    assert!(
        wrong
            .get(format!("{}/api/health", hub.url))
            .send()
            .await
            .is_err()
    );
    std::fs::remove_dir_all(&other_dir).unwrap();
}
