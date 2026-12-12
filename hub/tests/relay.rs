//! The relay end to end on localhost: the hub's relay connected to an MQTT
//! broker (rumqttd, plain TCP, standing in for AWS IoT Core), and a phone
//! doing TLS with its paired certificate through a tunnel session to the
//! real phone API.
//!
//! Checked here: the framing, the tunnel, the hub's topics, and that pairing
//! and unpairing work through the relay as on the LAN. Not checked here,
//! only against real IoT Core: TLS to AWS with ALPN on 443, just-in-time
//! provisioning, and the IoT policies.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use hub::api::{ApiState, HubInfo, serve_tls};
use hub::events::{EventBus, HubEvent};
use hub::pairing::{self, HubCa, PairRequest, Pairing};
use hub::relay::client::{Identity, RelayClient, request};
use hub::relay::{mqtt, tunnel};
use hub::tls::TlsListener;
use rumqttc::MqttOptions;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::Value;
use tokio::net::TcpListener;

/// A broker on a free localhost port.
fn broker() -> u16 {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config: rumqttd::Config = serde_json::from_value(serde_json::json!({
        "id": 0,
        "router": {
            "id": 0,
            "max_connections": 100,
            "max_outgoing_packet_count": 200,
            "max_segment_size": 10_485_760,
            "max_segment_count": 10
        },
        "v4": {
            "1": {
                "name": "v4-1",
                "listen": format!("127.0.0.1:{port}"),
                "next_connection_delay_ms": 1,
                "connections": {
                    "connection_timeout_ms": 60000,
                    "max_payload_size": 32768,
                    "max_inflight_count": 100,
                    "dynamic_filters": true
                }
            }
        }
    }))
    .unwrap();
    std::thread::spawn(move || rumqttd::Broker::new(config).start().unwrap());
    port
}

fn options(client_id: &str, port: u16) -> MqttOptions {
    mqtt::configure(MqttOptions::new(client_id, "127.0.0.1", port))
}

struct Hub {
    dir: std::path::PathBuf,
    id: String,
    ca_der: Vec<u8>,
    pairing: Arc<Pairing>,
    broker: u16,
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The phone API on localhost, reachable only through the relay, with the
/// relay connected to a fresh broker.
async fn hub(tag: &str) -> Hub {
    let dir = std::env::temp_dir().join(format!("hub-relay-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = HubCa::load_or_create(&dir).unwrap();
    let id = ca.id();
    let ca_der = ca.cert_der().to_vec();
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = tcp.local_addr().unwrap();
    let listener = TlsListener::new(tcp, ca.server_config().unwrap()).unwrap();
    let pairing = Arc::new(Pairing::new(dir.clone(), ca));
    let state = ApiState::new(vec![], "http://127.0.0.1:9").with_hub(HubInfo {
        id: id.clone(),
        relay: Some("broker.example".into()),
    });
    let api_pairing = pairing.clone();
    tokio::spawn(async move { serve_tls(listener, state, api_pairing).await.unwrap() });

    let broker = broker();
    let bus = EventBus::new();
    let mut events = bus.subscribe();
    tokio::spawn(mqtt::run(
        id.clone(),
        options(&format!("{id}-hub"), broker),
        tunnel::TunnelOptions::new(target),
        bus,
    ));
    // Online once subscribed: from then on, phones' frames reach it.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(HubEvent::DeviceOnline { device }) = events.recv().await
                && device == mqtt::DEVICE
            {
                return;
            }
        }
    })
    .await
    .expect("the relay connects");
    Hub {
        dir,
        id,
        ca_der,
        pairing,
        broker,
    }
}

/// Pairs a new phone key as `name` and returns its TLS identity.
async fn pair(hub: &Hub, name: &str) -> Identity {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let pkcs8 = key.serialize_der();
    let waiting = pairing::start_waiting(&hub.dir, name, pairing::CODE_LIFETIME).unwrap();
    let rng = ring::rand::SystemRandom::new();
    let signer = ring::signature::EcdsaKeyPair::from_pkcs8(
        &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
        &pkcs8,
        &rng,
    )
    .unwrap();
    let signature = signer
        .sign(&rng, &pairing::signed_message(&waiting.code))
        .unwrap();
    let request: PairRequest = serde_json::from_value(serde_json::json!({
        "code": waiting.code,
        "public_key": B64.encode(rcgen::PublicKeyData::subject_public_key_info(&key)),
        "signature": B64.encode(signature.as_ref()),
    }))
    .unwrap();
    let reply = hub.pairing.pair(&request).await.unwrap();
    let cert = CertificateDer::from(B64.decode(reply.certificate).unwrap());
    (
        vec![cert, CertificateDer::from(hub.ca_der.clone())],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8)),
    )
}

async fn phone(hub: &Hub, client_id: &str) -> RelayClient {
    RelayClient::connect(options(client_id, hub.broker), &hub.id, client_id, 3)
        .await
        .unwrap()
}

/// One request through a new tunnel session.
async fn ask(
    relay: &RelayClient,
    hub: &Hub,
    identity: Option<Identity>,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
    tokio::time::timeout(
        Duration::from_secs(10),
        request(relay.open(), &hub.ca_der, identity, method, path, &[], body),
    )
    .await
    .expect("an answer through the relay")
    .unwrap()
}

#[tokio::test]
async fn a_paired_phone_reaches_the_api_and_an_unpaired_one_is_refused() {
    let hub = hub("paired").await;
    let relay = phone(&hub, "phone-1").await;

    // Before pairing, only /api/health.
    assert_eq!(
        ask(&relay, &hub, None, "GET", "/api/health", "").await.0,
        200
    );
    assert_eq!(ask(&relay, &hub, None, "GET", "/api/hub", "").await.0, 401);

    let identity = pair(&hub, "pixel").await;
    let (status, body) = ask(&relay, &hub, Some(dup(&identity)), "GET", "/api/hub", "").await;
    assert_eq!(status, 200, "{body}");
    let info: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(info["id"], hub.id.as_str());

    // Unpaired: refused from the next request, through the relay as on the
    // LAN.
    assert!(pairing::remove_phone(&hub.dir, "pixel").unwrap());
    assert_eq!(
        ask(&relay, &hub, Some(identity), "GET", "/api/hub", "")
            .await
            .0,
        403
    );
}

#[tokio::test]
async fn large_requests_cross_in_many_frames() {
    let hub = hub("large").await;
    let relay = phone(&hub, "phone-1").await;
    let identity = pair(&hub, "pixel").await;
    // 100 KB up: several frames each way of the TLS stream. The hub reads
    // it all, then says there's no such light.
    let body = format!("{{\"on\":true,\"pad\":\"{}\"}}", "x".repeat(100_000));
    let (status, reply) = ask(
        &relay,
        &hub,
        Some(identity),
        "POST",
        "/api/lights/nowhere",
        &body,
    )
    .await;
    assert_eq!(status, 404, "{reply}");
    assert!(reply.contains("no light named"), "{reply}");
}

#[tokio::test]
async fn two_phones_get_their_own_replies() {
    let hub = hub("two").await;
    let a = phone(&hub, "phone-a").await;
    let b = phone(&hub, "phone-b").await;
    let (ra, rb) = tokio::join!(
        ask(&a, &hub, None, "GET", "/api/health", ""),
        ask(&b, &hub, None, "GET", "/api/health", ""),
    );
    assert_eq!((ra.0, rb.0), (200, 200));
}

fn dup(identity: &Identity) -> Identity {
    (identity.0.clone(), identity.1.clone_key())
}
