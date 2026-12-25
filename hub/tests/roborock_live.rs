//! The Roborock client and watcher against the fake vacuum
//! (`support/fake_roborock.rs`).
//!
//! Checked on the real vacuum: hello, the empty acknowledgement before the
//! answer, the answer's own `seq`, and the four statuses. Assumed: that a
//! wrong key gets no answer. Made up: the network faults.

#[path = "support/fake_roborock.rs"]
mod fake_roborock;

use std::sync::Arc;
use std::time::Duration;

use fake_roborock::{Behaviour, KEY, nowhere, start};
use hub::events::{EventBus, HubEvent};
use hub::roborock::watch::{VacuumStatus, WatchOptions, watch};
use hub::roborock::{RoborockClient, RoborockError};

fn client(addr: &str) -> RoborockClient {
    RoborockClient::new(addr, KEY, Duration::from_secs(2))
}

fn hasty(addr: &str, key: &str) -> RoborockClient {
    RoborockClient::new(addr, key, Duration::from_millis(300))
}

#[tokio::test]
async fn reads_each_recorded_state() {
    let fake = start("docked").await;
    for (doing, state) in [
        ("docked", 8),
        ("cleaning", 18),
        ("returning", 6),
        ("emptying", 22),
    ] {
        *fake.doing.lock().unwrap() = doing;
        assert_eq!(client(&fake.addr).status().await.unwrap().state, state);
    }
    fake.assert_only_reads();
}

#[tokio::test]
async fn a_read_is_one_hello_and_one_get_status() {
    let fake = start("docked").await;
    client(&fake.addr).status().await.unwrap();
    assert_eq!(*fake.received.lock().unwrap(), ["hello", "get_status"]);
}

#[tokio::test]
async fn however_the_answer_arrives() {
    let fake = start("cleaning").await;
    for behaviour in [
        Behaviour::Joins,
        Behaviour::Trickles,
        Behaviour::AnswersAnotherFirst,
    ] {
        *fake.behaviour.lock().unwrap() = behaviour;
        let status = client(&fake.addr).status().await.unwrap();
        assert_eq!(status.state, 18, "{behaviour:?}");
    }
    fake.assert_only_reads();
}

#[tokio::test]
async fn unreachable_silent_and_hanging_up() {
    // Refused, or (on Windows, which retries refused connects for ~2 s)
    // out of time first.
    let err = hasty(&nowhere().await, KEY).status().await.unwrap_err();
    assert!(
        matches!(err, RoborockError::Io(_) | RoborockError::Timeout(_)),
        "{err}"
    );

    let fake = start("docked").await;
    *fake.behaviour.lock().unwrap() = Behaviour::Silent;
    let err = hasty(&fake.addr, KEY).status().await.unwrap_err();
    assert!(matches!(err, RoborockError::Timeout(_)), "{err}");

    *fake.behaviour.lock().unwrap() = Behaviour::HangsUp;
    let err = client(&fake.addr).status().await.unwrap_err();
    assert!(matches!(err, RoborockError::Io(_)), "{err}");
    fake.assert_only_reads();
}

#[tokio::test]
async fn a_wrong_key_is_named_as_the_likely_cause() {
    let fake = start("docked").await;
    let err = hasty(&fake.addr, "fedcba9876543210")
        .status()
        .await
        .unwrap_err();
    assert!(matches!(err, RoborockError::NoStatus(_)), "{err}");
    assert!(err.to_string().contains("key right"), "{err}");
}

#[tokio::test]
async fn watcher_reports_changes_then_offline_then_back() {
    let fake = start("docked").await;
    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let status = Arc::new(tokio::sync::watch::Sender::new(VacuumStatus::default()));
    tokio::spawn(watch(
        "vacuum".into(),
        hasty(&fake.addr, KEY),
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
    let online = || HubEvent::DeviceOnline {
        device: "vacuum".into(),
    };
    let state = |state: &str| HubEvent::Vacuum {
        vacuum: "vacuum".into(),
        state: state.into(),
    };
    assert_eq!(next().await, online());
    assert_eq!(next().await, state("docked"));

    // Started from the Roborock app.
    *fake.doing.lock().unwrap() = "cleaning";
    assert_eq!(next().await, state("cleaning"));

    *fake.behaviour.lock().unwrap() = Behaviour::Silent;
    assert!(matches!(next().await, HubEvent::DeviceOffline { .. }));
    // What it was last doing is kept.
    let seen = status
        .subscribe()
        .wait_for(|s| !s.online)
        .await
        .unwrap()
        .clone();
    assert_eq!(seen.last.unwrap().word(), "cleaning");

    *fake.behaviour.lock().unwrap() = Behaviour::Normal;
    assert_eq!(next().await, online());
    fake.assert_only_reads();
}
