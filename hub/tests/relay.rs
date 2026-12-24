//! The relay end to end on localhost: the hub's relay logged in to the fake
//! IoT Core (`support/fake_iot.rs`: TLS with client certificates, ALPN,
//! just-in-time provisioning and Terraform's own policies), and phones
//! logging in with their paired certificates and doing TLS through a
//! tunnel session to the real phone API.
//!
//! The fake is held to what real IoT Core was seen doing
//! (`fixtures/iot/observed.json`, from `hub remote observe`) by
//! `the_fake_answers_as_iot_core_did`.

#[path = "support/fake_iot.rs"]
mod fake_iot;
#[path = "support/fake_meross.rs"]
mod fake_meross;

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use fake_iot::{FakeIot, Options, Policy};
use hub::api::{ApiState, HubInfo, serve_tls};
use hub::events::{EventBus, HubEvent};
use hub::pairing::{self, HubCa, PairRequest, Pairing};
use hub::relay::client::{Identity, RelayClient, request};
use hub::relay::observe::{self, Observation};
use hub::relay::{certs, mqtt, tunnel};
use hub::tls::TlsListener;
use rumqttc::MqttOptions;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::Value;
use tokio::net::TcpListener;

struct Hub {
    dir: std::path::PathBuf,
    id: String,
    ca_der: Vec<u8>,
    pairing: Arc<Pairing>,
    iot: FakeIot,
    /// Its address at home.
    lan: std::net::SocketAddr,
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The phone API on localhost, reachable only through the relay, with the
/// relay logged in to a fresh fake IoT Core.
async fn hub(tag: &str, options: Options) -> Hub {
    hub_with(tag, options, |state| state).await
}

/// The same, with more set up in its API.
async fn hub_with(tag: &str, options: Options, set_up: impl FnOnce(ApiState) -> ApiState) -> Hub {
    let dir = std::env::temp_dir().join(format!("hub-relay-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = HubCa::load_or_create(&dir).unwrap();
    let id = ca.id();
    let ca_der = ca.cert_der().to_vec();
    let iot = FakeIot::start(&id, &ca_der, options).await;

    // What terraform/remote does: register the hub's relay certificate.
    certs::for_aws(&dir, &ca, "registration-code").unwrap();
    let (chain, key) = certs::identity(&dir, &ca).unwrap();
    iot.register(&chain[0], &certs::client_id(&id), Policy::Hub);

    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = tcp.local_addr().unwrap();
    let listener = TlsListener::new(tcp, ca.server_config().unwrap()).unwrap();
    let pairing = Arc::new(Pairing::new(dir.clone(), ca));
    let state = ApiState::new(vec![], "http://127.0.0.1:9").with_hub(HubInfo {
        id: id.clone(),
        relay: Some("iot.example".into()),
    });
    let state = set_up(state);
    let api_pairing = pairing.clone();
    tokio::spawn(async move { serve_tls(listener, state, api_pairing).await.unwrap() });

    let bus = EventBus::new();
    let mut events = bus.subscribe();
    tokio::spawn(mqtt::run(
        id.clone(),
        options_for(&iot, &certs::client_id(&id), (chain, key)),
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
        iot,
        lan: target,
    }
}

fn options_for(iot: &FakeIot, client_id: &str, identity: Identity) -> MqttOptions {
    mqtt::tls_options(
        "127.0.0.1",
        iot.addr.port(),
        true,
        iot.roots.clone(),
        client_id,
        identity.0,
        identity.1,
    )
    .unwrap()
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

/// A certificate from the hub CA that isn't a paired phone's, like the
/// probe's: it can log in to IoT Core, but the API lets it reach only
/// /api/health.
fn stranger(hub: &Hub) -> Identity {
    let ca = HubCa::load(&hub.dir).unwrap();
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let pem = ca.sign_relay("stranger", &key).unwrap();
    (
        vec![
            CertificateDer::from_pem_slice(pem.as_bytes()).unwrap(),
            CertificateDer::from(hub.ca_der.clone()),
        ],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
    )
}

/// Logs in to IoT Core as the phone with `identity`, under its thing name,
/// as the app does: the first time, IoT Core drops its connections while it
/// registers the certificate, and a later try gets in.
async fn phone(hub: &Hub, identity: &Identity) -> RelayClient {
    let client_id = certs::thing_name(&identity.0[0]);
    RelayClient::connect(
        options_for(&hub.iot, &client_id, dup(identity)),
        &hub.id,
        &client_id,
        5,
    )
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
    let hub = hub("paired", Options::default()).await;

    // Not paired: IoT Core lets it in (it's from the hub CA), the API only
    // gives it /api/health.
    let probe = stranger(&hub);
    let relay = phone(&hub, &probe).await;
    assert_eq!(
        ask(&relay, &hub, None, "GET", "/api/health", "").await.0,
        200
    );
    assert_eq!(ask(&relay, &hub, None, "GET", "/api/hub", "").await.0, 401);

    let identity = pair(&hub, "pixel").await;
    let relay = phone(&hub, &identity).await;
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

/// The phone leaves mobile data as the button is pressed: the press went
/// through the relay, no answer came, and the same press is sent again at
/// home.
#[tokio::test]
async fn a_press_cut_off_on_the_relay_and_sent_again_at_home_is_one_command() {
    use std::sync::atomic::Ordering;
    let fake = fake_meross::start(false, fake_meross::Behaviour::Moves).await;
    let client = Arc::new(hub::meross::MerossClient::new(
        &fake.url,
        fake_meross::TEST_KEY,
        Duration::from_secs(2),
    ));
    let hub = hub_with("press", Options::default(), |state| {
        state.with_garage_door(hub::api::GarageDoor {
            name: "garage_door".into(),
            channel: 0,
            camera: None,
            more_cameras: Vec::new(),
            client,
            status: Arc::new(tokio::sync::watch::Sender::new(Default::default())),
            vision: None,
            operate: hub::meross::door::OperateOptions {
                poll_every: Duration::from_millis(30),
                margin: Duration::from_secs(2),
                default_travel: Duration::from_secs(5),
            },
            moves: Default::default(),
        })
    })
    .await;
    let identity = pair(&hub, "pixel").await;
    let relay = phone(&hub, &identity).await;

    let sent_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    let headers = [
        (hub::api::SENT_AT, sent_at.as_str()),
        (hub::api::COMMAND_ID, "press0001"),
    ];
    let body = r#"{"action":"open"}"#;
    {
        let through_relay = request(
            relay.open(),
            &hub.ca_der,
            Some(dup(&identity)),
            "POST",
            "/api/garage-door",
            &headers,
            body,
        );
        let sent = async {
            while fake.sets.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        // Cut off as soon as the opener has the command.
        tokio::select! {
            biased;
            _ = sent => {}
            _ = through_relay => {}
        }
    }
    drop(relay);

    let home = tokio::net::TcpStream::connect(hub.lan).await.unwrap();
    let (status, reply) = request(
        home,
        &hub.ca_der,
        Some(identity),
        "POST",
        "/api/garage-door",
        &headers,
        body,
    )
    .await
    .unwrap();
    assert_eq!(status, 200, "{reply}");
    let reply: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["move"]["id"], "press0001");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(fake.open.load(Ordering::SeqCst));
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_new_phone_is_registered_as_its_own_thing_on_first_login() {
    let hub = hub("jitp", Options::default()).await;
    let identity = pair(&hub, "pixel").await;
    let thing = certs::thing_name(&identity.0[0]);
    assert!(!hub.iot.things().contains(&thing));

    // One try isn't enough: the first connection is dropped.
    let once = RelayClient::connect(
        options_for(&hub.iot, &thing, dup(&identity)),
        &hub.id,
        &thing,
        1,
    )
    .await;
    assert!(once.is_err());
    assert!(hub.iot.things().contains(&thing));

    let relay = phone(&hub, &identity).await;
    assert_eq!(
        ask(&relay, &hub, Some(identity), "GET", "/api/hub", "")
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn a_phone_cant_log_in_as_the_hub() {
    let hub = hub("as-hub", Options::default()).await;
    let identity = pair(&hub, "pixel").await;
    // Registered first, so only the policy stands in the way.
    drop(phone(&hub, &identity).await);

    let hub_client = certs::client_id(&hub.id);
    let attempt = RelayClient::connect(
        options_for(&hub.iot, &hub_client, dup(&identity)),
        &hub.id,
        &hub_client,
        2,
    )
    .await;
    assert!(attempt.is_err(), "the phone got in as the hub");

    // And the hub wasn't knocked off.
    assert!(hub.iot.connected(&hub_client));
    let relay = phone(&hub, &identity).await;
    assert_eq!(
        ask(&relay, &hub, Some(identity), "GET", "/api/hub", "")
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn large_requests_cross_in_many_frames() {
    let hub = hub("large", Options::default()).await;
    let identity = pair(&hub, "pixel").await;
    let relay = phone(&hub, &identity).await;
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
async fn messages_repeated_and_out_of_order_still_make_a_working_session() {
    let hub = hub("chaos", Options { chaos: Some(7) }).await;
    let identity = pair(&hub, "pixel").await;
    let relay = phone(&hub, &identity).await;
    for _ in 0..3 {
        let body = format!("{{\"on\":true,\"pad\":\"{}\"}}", "x".repeat(60_000));
        let (status, reply) = ask(
            &relay,
            &hub,
            Some(dup(&identity)),
            "POST",
            "/api/lights/nowhere",
            &body,
        )
        .await;
        assert_eq!(status, 404, "{reply}");
    }
}

#[tokio::test]
async fn two_phones_get_their_own_replies() {
    let hub = hub("two", Options::default()).await;
    let (pa, pb) = (pair(&hub, "a").await, pair(&hub, "b").await);
    let a = phone(&hub, &pa).await;
    let b = phone(&hub, &pb).await;
    let (ra, rb) = tokio::join!(
        ask(&a, &hub, Some(pa), "GET", "/api/hub", ""),
        ask(&b, &hub, Some(pb), "GET", "/api/hub", ""),
    );
    assert_eq!((ra.0, rb.0), (200, 200));
}

#[tokio::test]
async fn the_hub_logs_in_again_when_iot_core_drops_it() {
    let hub = hub("dropped", Options::default()).await;
    let identity = pair(&hub, "pixel").await;
    let relay = phone(&hub, &identity).await;
    let hub_client = certs::client_id(&hub.id);
    let (before, _) = hub.iot.session(&hub_client).unwrap();
    hub.iot.drop_client(&hub_client);
    // Back within its first backoff (1 s), and subscribed again: a clean
    // session forgets subscriptions.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some((now, filters)) = hub.iot.session(&hub_client)
                && now != before
                && filters.contains(&mqtt::up_filter(&hub.id))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the hub logs in again");
    assert_eq!(
        ask(&relay, &hub, Some(identity), "GET", "/api/hub", "")
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn the_fake_answers_as_iot_core_did() {
    let path = format!(
        "{}/tests/fixtures/iot/observed.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let recorded: Vec<Observation> =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();

    let hub = hub("observe", Options::default()).await;
    // As on the Pi: the probe's certificate, already registered by a first
    // login, and a new one.
    let probe = stranger(&hub);
    drop(phone(&hub, &probe).await);
    let new = stranger(&hub);
    let new_name = certs::thing_name(&new.0[0]);
    let setup = observe::Setup {
        target: observe::Target {
            host: "127.0.0.1".into(),
            port: hub.iot.addr.port(),
            roots: hub.iot.roots.clone(),
        },
        hub_id: hub.id.clone(),
        thing_name: certs::thing_name(&probe.0[0]),
        thing: probe,
        new_certificate: Some((new, new_name)),
    };
    let seen = observe::observe(&setup).await;
    let show = |o: &[Observation]| {
        o.iter()
            .map(|o| format!("{}: {}", o.step, o.outcome))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(
        observe::same(&seen, &recorded),
        "the fake:\n{}\n\nIoT Core:\n{}",
        show(&seen),
        show(&recorded)
    );
}

fn dup(identity: &Identity) -> Identity {
    (identity.0.clone(), identity.1.clone_key())
}
