//! The far side of the relay for the app's Kotlin tests
//! (`app/android/app/src/test/.../HubRelayTest.kt`): the fake IoT Core
//! (`hub/tests/support/fake_iot.rs`) and the hub's own relay logged in to
//! it, with an echo server where the hub's HTTPS listener would be. So the
//! app's `HubRelay` is checked against the same fake, policies and hub code
//! as the hub's tests.
//!
//! `cargo run -q -p hub --example relay_harness -- <dir> [--chaos <seed>]`
//! writes a phone's certificate and key (never seen by the fake, so its
//! first login is dropped) and the fake's CA into `<dir>`, prints
//! `key=value` lines ending with `ready`, and runs until stdin closes.

#[path = "../tests/support/fake_iot.rs"]
mod fake_iot;

use std::time::Duration;

use fake_iot::{FakeIot, Options, Policy};
use hub::events::{EventBus, HubEvent};
use hub::pairing::HubCa;
use hub::relay::{certs, mqtt, tunnel};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    // Logs on stderr (the test keeps them), only if RUST_LOG asks.
    if std::env::var_os("RUST_LOG").is_some() {
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .init();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::PathBuf::from(args.first().expect("a folder to write into"));
    let chaos = args
        .iter()
        .position(|a| a == "--chaos")
        .map(|i| args[i + 1].parse().expect("a seed"));
    std::fs::create_dir_all(&dir).unwrap();

    let ca = HubCa::load_or_create(&dir.join("hub")).unwrap();
    let hub_id = ca.id();
    let iot = FakeIot::start(&hub_id, ca.cert_der(), Options { chaos }).await;
    certs::for_aws(&dir.join("hub"), &ca, "registration-code").unwrap();
    let (chain, key) = certs::identity(&dir.join("hub"), &ca).unwrap();
    iot.register(&chain[0], &certs::client_id(&hub_id), Policy::Hub);

    // An echo server in place of the hub's HTTPS listener.
    let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = echo.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = socket.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });

    let bus = EventBus::new();
    let mut events = bus.subscribe();
    let options = mqtt::tls_options(
        "127.0.0.1",
        iot.addr.port(),
        true,
        iot.roots.clone(),
        &certs::client_id(&hub_id),
        chain,
        key,
    )
    .unwrap();
    tokio::spawn(mqtt::run(
        hub_id.clone(),
        options,
        tunnel::TunnelOptions::new(target),
        bus,
    ));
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
    .expect("the hub's relay logs in");

    // A phone: a certificate from the hub CA, as pairing gives.
    let phone_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let phone_pem = ca.sign_relay("phone", &phone_key).unwrap();
    let phone = CertificateDer::from_pem_slice(phone_pem.as_bytes()).unwrap();
    std::fs::write(dir.join("phone.der"), &phone).unwrap();
    std::fs::write(dir.join("phone.pk8"), phone_key.serialize_der()).unwrap();
    std::fs::write(dir.join("hub-ca.der"), ca.cert_der()).unwrap();
    std::fs::write(dir.join("iot-ca.pem"), &iot.server_ca_pem).unwrap();

    println!("port={}", iot.addr.port());
    println!("hub={hub_id}");
    println!("thing={}", certs::thing_name(&phone));
    println!("ready");

    // Until the test closes stdin (or exits).
    let _ = tokio::task::spawn_blocking(|| {
        let mut sink = Vec::new();
        std::io::Read::read_to_end(&mut std::io::stdin(), &mut sink)
    })
    .await;
    let _ = iot.things();
}
