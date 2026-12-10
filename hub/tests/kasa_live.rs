//! The Kasa client, switching and the watcher against the fake plug
//! (`support/fake_kasa.rs`).
//!
//! Checked on the real HS110: the codec, the sysinfo replies (off and on),
//! the `set_relay_state` reply, that the relay reads back switched straight
//! away, and that the plug keeps the connection open after replying.
//! Assumed (from a sample): the error reply.

#[path = "support/fake_kasa.rs"]
mod fake_kasa;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use fake_kasa::{Behaviour, nowhere, start};
use hub::events::{EventBus, HubEvent};
use hub::kasa::plug;
use hub::kasa::watch::{LightStatus, WatchOptions, watch};
use hub::kasa::{KasaClient, KasaError};
use serde_json::json;

fn client(addr: &str) -> KasaClient {
    KasaClient::new(addr, Duration::from_millis(500))
}

#[tokio::test]
async fn reads_the_plug() {
    let fake = start(false, Behaviour::Switches).await;
    let info = plug::sysinfo(&client(&fake.addr)).await.unwrap();
    assert_eq!(info.model.as_deref(), Some("HS110(AU)"));
    assert!(!info.on);
}

#[tokio::test]
async fn switching_sends_one_command_and_reads_it_back() {
    let fake = start(false, Behaviour::Switches).await;
    let c = client(&fake.addr);
    assert!(plug::set(&c, true).await.unwrap().on);
    assert!(fake.on.load(Ordering::SeqCst));
    assert!(!plug::set(&c, false).await.unwrap().on);
    assert_eq!(fake.sets.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_relay_that_doesnt_switch_is_an_error() {
    let fake = start(false, Behaviour::Stuck).await;
    let err = plug::set(&client(&fake.addr), true).await.unwrap_err();
    assert!(err.to_string().contains("still off"), "{err}");
}

#[tokio::test]
async fn an_unknown_method_is_a_device_error() {
    let fake = start(false, Behaviour::Switches).await;
    let err = client(&fake.addr)
        .call("system", "get_foo", json!({}))
        .await
        .unwrap_err();
    assert!(matches!(err, KasaError::Device { code: -2, .. }), "{err}");
}

#[tokio::test]
async fn unreachable_and_silent() {
    // Refused, or (on Windows, which retries refused connects for ~2 s)
    // out of time first.
    let err = plug::sysinfo(&client(&nowhere().await)).await.unwrap_err();
    assert!(
        matches!(err, KasaError::Io(_) | KasaError::Timeout(_)),
        "{err}"
    );

    let fake = start(false, Behaviour::Switches).await;
    fake.silent.store(true, Ordering::SeqCst);
    let err = plug::sysinfo(&client(&fake.addr)).await.unwrap_err();
    assert!(matches!(err, KasaError::Timeout(_)), "{err}");
}

#[tokio::test]
async fn watcher_reports_changes_then_offline_then_back() {
    let fake = start(false, Behaviour::Switches).await;
    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let status = Arc::new(tokio::sync::watch::Sender::new(LightStatus::default()));
    tokio::spawn(watch(
        "driveway_lights".into(),
        Arc::new(client(&fake.addr)),
        bus.clone(),
        status.clone(),
        WatchOptions {
            poll_every: Duration::from_millis(30),
            failures: 2,
        },
    ));
    let mut next = async || {
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("an event")
            .unwrap()
    };
    let light = || "driveway_lights".to_string();
    assert_eq!(next().await, HubEvent::DeviceOnline { device: light() });
    assert_eq!(
        next().await,
        HubEvent::Light {
            light: light(),
            on: false
        }
    );

    // Switched from the Kasa app, or by the plug's own schedule.
    fake.on.store(true, Ordering::SeqCst);
    assert_eq!(
        next().await,
        HubEvent::Light {
            light: light(),
            on: true
        }
    );
    assert_eq!(
        *status.borrow(),
        LightStatus {
            online: true,
            on: Some(true)
        }
    );

    fake.silent.store(true, Ordering::SeqCst);
    assert!(matches!(next().await, HubEvent::DeviceOffline { .. }));
    assert!(!status.borrow().online);

    fake.silent.store(false, Ordering::SeqCst);
    assert_eq!(next().await, HubEvent::DeviceOnline { device: light() });
}
