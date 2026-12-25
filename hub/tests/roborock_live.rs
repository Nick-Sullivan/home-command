//! The Roborock client against the fake vacuum
//! (`support/fake_roborock.rs`).
//!
//! Checked on the real vacuum: hello, the empty acknowledgement before the
//! answer, the answer's own `seq`, and the four statuses. Assumed: that a
//! wrong key gets no answer. Made up: the network faults.

#[path = "support/fake_roborock.rs"]
mod fake_roborock;

use std::time::Duration;

use fake_roborock::{Behaviour, KEY, nowhere, start};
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
