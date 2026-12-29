//! The hub API's vacuum, against the fake Roborock built from the real
//! captures. Recorded: docked, cleaning, returning, emptying. Errors are only
//! from python-roborock's field names, so they're set by hand.

#[path = "support/fake_roborock.rs"]
mod fake_roborock;
#[path = "support/hub_api.rs"]
mod hub_api;

use std::sync::Arc;
use std::time::Duration;

use hub::api::{ApiState, Vacuum, VacuumView, serve};
use hub::roborock::RoborockClient;
use hub::roborock::watch::VacuumStatus;
use hub_api::{hub, nowhere};
use serde_json::json;
use tokio::net::TcpListener;

async fn hub_with_vacuum(status: Arc<tokio::sync::watch::Sender<VacuumStatus>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = ApiState::new(vec![], nowhere().await).with_vacuum(Vacuum {
        name: "vacuum".into(),
        duid: Some("abc123".into()),
        status,
    });
    tokio::spawn(async move { serve(listener, state).await.unwrap() });
    url
}

async fn vacuum_view(hub: &str) -> VacuumView {
    let resp = reqwest::get(format!("{hub}/api/vacuum")).await.unwrap();
    assert_eq!(resp.status(), 200);
    resp.json().await.unwrap()
}

#[tokio::test]
async fn the_vacuum_in_each_recorded_state() {
    let fake = fake_roborock::start("docked").await;
    let client = RoborockClient::new(&fake.addr, fake_roborock::KEY, Duration::from_secs(2));
    let status = Arc::new(tokio::sync::watch::Sender::new(VacuumStatus::default()));
    let hub = hub_with_vacuum(status.clone()).await;
    let unread = VacuumView {
        name: "vacuum".into(),
        online: false,
        state: None,
        battery: None,
        progress: None,
        clean_area_m2: None,
        clean_seconds: None,
        error: None,
        dock_error: None,
        duid: Some("abc123".into()),
    };
    assert_eq!(vacuum_view(&hub).await, unread);

    for (doing, word) in [
        ("docked", "docked"),
        ("cleaning", "cleaning"),
        ("returning", "returning"),
        ("emptying", "emptying_bin"),
    ] {
        *fake.doing.lock().unwrap() = doing;
        let read = client.status().await.unwrap();
        status.send_replace(VacuumStatus {
            online: true,
            last: Some(read.clone()),
        });
        let view = vacuum_view(&hub).await;
        assert!(view.online);
        assert_eq!(view.state.as_deref(), Some(word));
        assert_eq!(view.battery, Some(read.battery));
        assert_eq!((view.error, view.dock_error), (None, None));
        if doing == "cleaning" {
            assert_eq!(view.progress, read.progress);
            // The fixtures' area is a placeholder: 30 square metres.
            assert_eq!(view.clean_area_m2, Some(30));
            assert_eq!(view.clean_seconds, read.clean_seconds);
            assert!(read.clean_seconds.unwrap() > 0);
        } else {
            // The vacuum still reports the last clean's, but it's over.
            let clean = (view.progress, view.clean_area_m2, view.clean_seconds);
            assert_eq!(clean, (None, None, None), "{doing}");
        }
    }

    // Offline: what it was last doing stays.
    status.send_modify(|s| s.online = false);
    let view = vacuum_view(&hub).await;
    assert!(!view.online);
    assert_eq!(view.state.as_deref(), Some("emptying_bin"));

    status.send_modify(|s| {
        let last = s.last.as_mut().unwrap();
        (last.error, last.dock_error) = (5, 38);
    });
    let view = vacuum_view(&hub).await;
    assert_eq!((view.error, view.dock_error), (Some(5), Some(38)));
    fake.assert_only_reads();
}

#[tokio::test]
async fn the_vacuum_is_read_only_and_404_without_one() {
    let without = hub(&nowhere().await).await;
    let resp = reqwest::get(format!("{without}/api/vacuum")).await.unwrap();
    assert_eq!(resp.status(), 404);

    let with = hub_with_vacuum(Arc::new(tokio::sync::watch::Sender::new(
        VacuumStatus::default(),
    )))
    .await;
    let resp = reqwest::Client::new()
        .post(format!("{with}/api/vacuum"))
        .json(&json!({ "action": "start" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 405);
}
