//! The Meross client, open/close and the watcher against the fake opener
//! (`support/fake_meross.rs`), which replays the real device's captures.
//!
//! Checked on the real MSG100: signing, the sign-error reply, the
//! repeated-messageId silence, and reading state. Assumed (the real door
//! hasn't been moved by the hub yet): the SETACK body and how quickly the
//! sensor reports a change.

#[path = "support/fake_meross.rs"]
mod fake_meross;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use fake_meross::{Behaviour, TEST_KEY, nowhere, start};
use hub::events::{EventBus, HubEvent};
use hub::meross::door::{self, OperateError, OperateOptions, Outcome, Position};
use hub::meross::watch::{DoorStatus, WatchOptions, watch};
use hub::meross::{MerossClient, MerossError};

fn client(url: &str, key: &str) -> MerossClient {
    MerossClient::new(url, key, Duration::from_millis(500))
}

fn fast() -> OperateOptions {
    OperateOptions {
        poll_every: Duration::from_millis(30),
        margin: Duration::from_millis(200),
        default_travel: Duration::from_secs(5),
    }
}

#[tokio::test]
async fn reads_the_closed_door() {
    let fake = start(false, Behaviour::Moves).await;
    let state = door::state(&client(&fake.url, TEST_KEY), 0).await.unwrap();
    assert_eq!(state.position, Position::Closed);
}

#[tokio::test]
async fn every_request_has_a_fresh_message_id() {
    // The fake, like the real device, doesn't answer a repeated messageId.
    let fake = start(true, Behaviour::Moves).await;
    let c = client(&fake.url, TEST_KEY);
    for _ in 0..3 {
        assert_eq!(door::state(&c, 0).await.unwrap().position, Position::Open);
    }
}

#[tokio::test]
async fn wrong_key_is_a_sign_error() {
    let fake = start(false, Behaviour::Moves).await;
    let err = door::state(&client(&fake.url, "wrong"), 0)
        .await
        .unwrap_err();
    assert!(matches!(err, MerossError::Sign), "{err}");
}

#[tokio::test]
async fn unreachable_and_silent_are_request_errors() {
    let err = door::state(&client(&nowhere().await, TEST_KEY), 0)
        .await
        .unwrap_err();
    assert!(matches!(err, MerossError::Request(_)), "{err}");

    let fake = start(false, Behaviour::Moves).await;
    fake.silent.store(true, Ordering::SeqCst);
    let err = door::state(&client(&fake.url, TEST_KEY), 0)
        .await
        .unwrap_err();
    assert!(matches!(err, MerossError::Request(_)), "{err}");
}

#[tokio::test]
async fn close_sends_one_command_and_waits_for_closed() {
    let fake = start(true, Behaviour::Moves).await;
    let outcome = door::operate(&client(&fake.url, TEST_KEY), 0, Position::Closed, &fast())
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Moved(ref s) if s.position == Position::Closed));
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_stuck_door_times_out_without_a_second_command() {
    let fake = start(true, Behaviour::Stuck).await;
    let err = door::operate(&client(&fake.url, TEST_KEY), 0, Position::Closed, &fast())
        .await
        .unwrap_err();
    match err {
        OperateError::TimedOut { position, after } => {
            assert_eq!(position, Position::Open);
            // The fake's 300 ms travel time plus the margin.
            assert_eq!(after, Duration::from_millis(500));
        }
        other => panic!("{other}"),
    }
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1, "never resend");
}

#[tokio::test]
async fn already_there_sends_nothing() {
    let fake = start(false, Behaviour::Moves).await;
    let outcome = door::operate(&client(&fake.url, TEST_KEY), 0, Position::Closed, &fast())
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::AlreadyThere(_)));
    assert_eq!(fake.sets.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn watcher_reports_changes_then_offline_then_back() {
    let fake = start(false, Behaviour::Moves).await;
    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let status = Arc::new(tokio::sync::watch::Sender::new(DoorStatus::default()));
    tokio::spawn(watch(
        "garage_door".into(),
        0,
        Arc::new(client(&fake.url, TEST_KEY)),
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
    let door = || "garage_door".to_string();
    assert_eq!(next().await, HubEvent::DeviceOnline { device: door() });
    assert_eq!(
        next().await,
        HubEvent::GarageDoor {
            door: door(),
            state: Position::Closed
        }
    );

    // Moved by hand.
    fake.open.store(true, Ordering::SeqCst);
    assert_eq!(
        next().await,
        HubEvent::GarageDoor {
            door: door(),
            state: Position::Open
        }
    );
    assert_eq!(
        *status.borrow(),
        DoorStatus {
            online: true,
            position: Some(Position::Open)
        }
    );

    fake.silent.store(true, Ordering::SeqCst);
    assert!(matches!(next().await, HubEvent::DeviceOffline { .. }));
    assert!(!status.borrow().online);

    fake.silent.store(false, Ordering::SeqCst);
    assert_eq!(next().await, HubEvent::DeviceOnline { device: door() });
}
