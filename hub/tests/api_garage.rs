//! The hub API's garage door, against the fake opener built from the real
//! captures.

#[path = "support/fake_meross.rs"]
mod fake_meross;
#[path = "support/hub_api.rs"]
mod hub_api;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use fake_meross::{Behaviour, TEST_KEY};
use hub::api::{ApiState, GarageDoor, GarageDoorView, serve};
use hub::meross::MerossClient;
use hub::meross::door::OperateOptions;
use hub::meross::watch::{DoorStatus, WatchOptions, watch};
use hub::vision::State;
use hub::vision::watch::VisionStatus;
use hub_api::{hub, nowhere};
use serde_json::{Value, json};
use tokio::net::TcpListener;

/// The hub API with a garage door on `fake`, its watcher running.
async fn hub_with_door(fake_url: &str) -> String {
    hub_with_door_and_camera(fake_url, None).await
}

/// The same, with the door also watched through a camera.
async fn hub_with_door_and_camera(
    fake_url: &str,
    vision: Option<Arc<tokio::sync::watch::Sender<VisionStatus>>>,
) -> String {
    let client = Arc::new(MerossClient::new(
        fake_url,
        TEST_KEY,
        Duration::from_millis(500),
    ));
    let status = Arc::new(tokio::sync::watch::Sender::new(DoorStatus::default()));
    tokio::spawn(watch(
        "garage_door".into(),
        0,
        client.clone(),
        hub::events::EventBus::new(),
        status.clone(),
        WatchOptions {
            poll_every: Duration::from_millis(30),
            failures: 2,
        },
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = ApiState::new(vec![], nowhere().await).with_garage_door(GarageDoor {
        name: "garage_door".into(),
        channel: 0,
        camera: Some("garage".into()),
        more_cameras: vec!["front".into()],
        client,
        status,
        vision,
        operate: OperateOptions {
            poll_every: Duration::from_millis(30),
            margin: Duration::from_millis(200),
            default_travel: Duration::from_secs(5),
        },
        moves: Default::default(),
    });
    tokio::spawn(async move { serve(listener, state).await.unwrap() });
    url
}

async fn door_view(hub: &str) -> GarageDoorView {
    reqwest::get(format!("{hub}/api/garage-door"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

/// Waits for the watcher's first read.
async fn door_known(hub: &str) -> GarageDoorView {
    for _ in 0..100 {
        let v = door_view(hub).await;
        if v.state != "unknown" {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("door state never known");
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// A door command sent `age_ms` ago (negative: from a clock that's ahead).
fn action_sent(hub: &str, action: &str, age_ms: i64) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("{hub}/api/garage-door"))
        .header(hub::api::SENT_AT, (now_ms() - age_ms).to_string())
        .json(&json!({ "action": action }))
}

fn action(hub: &str, action: &str) -> reqwest::RequestBuilder {
    action_sent(hub, action, 0)
}

#[tokio::test]
async fn garage_door_state_comes_from_the_watcher() {
    let fake = fake_meross::start(false, Behaviour::Moves).await;
    let hub = hub_with_door(&fake.url).await;
    assert_eq!(
        door_known(&hub).await,
        GarageDoorView {
            name: "garage_door".into(),
            state: "closed".into(),
            source: "sensor".into(),
            sensor: "closed".into(),
            camera_state: None,
            open_percent: None,
            online: true,
            camera: Some("garage".into()),
            more_cameras: vec!["front".into()],
            last_move: None,
        }
    );
}

#[tokio::test]
async fn the_camera_gives_the_state_while_it_sees_the_door() {
    let fake = fake_meross::start(false, Behaviour::Moves).await;
    let seen = |state, ago: u64| VisionStatus {
        state,
        travel: 40.0,
        open_percent: Some(45),
        offset: (0.0, 0.0),
        seen: std::time::Instant::now().checked_sub(Duration::from_secs(ago)),
    };
    let vision = Arc::new(tokio::sync::watch::Sender::new(VisionStatus::default()));
    let hub = hub_with_door_and_camera(&fake.url, Some(vision.clone())).await;
    door_known(&hub).await; // the sensor has been read
    vision.send_replace(seen(State::Opening, 0));
    let v = door_view(&hub).await;
    // The sensor only knows closed; the camera sees the door going up.
    assert_eq!(
        (v.state.as_str(), v.source.as_str(), v.sensor.as_str()),
        ("opening", "camera", "closed")
    );
    assert_eq!(v.camera_state.as_deref(), Some("opening"));
    assert_eq!(v.open_percent, Some(45));
    // A camera gone quiet, or blinded, falls back to the sensor, which
    // can't tell how far open the door is.
    vision.send_replace(seen(State::Opening, 10));
    let v = door_view(&hub).await;
    assert_eq!((v.state.as_str(), v.source.as_str()), ("closed", "sensor"));
    assert_eq!(v.camera_state.as_deref(), Some("unknown"));
    assert_eq!(v.open_percent, None);
    vision.send_replace(seen(State::Unknown, 0));
    assert_eq!(door_view(&hub).await.source, "sensor");
}

#[tokio::test]
async fn opening_returns_once_the_door_is_open() {
    let fake = fake_meross::start(false, Behaviour::Moves).await;
    let hub = hub_with_door(&fake.url).await;
    door_known(&hub).await;
    let resp = action(&hub, "open").send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let view: GarageDoorView = resp.json().await.unwrap();
    assert_eq!(view.state, "open");
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_stuck_door_is_504_with_its_state_and_one_command() {
    let fake = fake_meross::start(true, Behaviour::Stuck).await;
    let hub = hub_with_door(&fake.url).await;
    let resp = action(&hub, "close").send().await.unwrap();
    assert_eq!(resp.status(), 504);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["state"], "open");
    assert!(
        body["error"].as_str().unwrap().contains("still open after"),
        "{body}"
    );
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_second_tap_while_moving_is_409_and_sends_nothing() {
    let fake = fake_meross::start(true, Behaviour::Stuck).await;
    let hub = hub_with_door(&fake.url).await;
    let first = tokio::spawn(action(&hub, "close").send());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let second = action(&hub, "close").send().await.unwrap();
    assert_eq!(second.status(), 409);
    assert_eq!(first.await.unwrap().unwrap().status(), 504);
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1);
}

/// The press `id`, sent (again).
fn press(hub: &str, to: &str, id: &str) -> reqwest::RequestBuilder {
    action(hub, to).header(hub::api::COMMAND_ID, id)
}

/// Waits for the latest move to end, one way or the other.
async fn move_over(hub: &str) -> GarageDoorView {
    for _ in 0..200 {
        let v = door_view(hub).await;
        if let Some(m) = &v.last_move
            && (m.state == "done" || m.state == "failed")
        {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the move never ended");
}

#[tokio::test]
async fn a_press_answers_once_sent_and_its_move_is_followed_from_the_state() {
    let fake = fake_meross::start(false, Behaviour::Moves).await;
    let hub = hub_with_door(&fake.url).await;
    door_known(&hub).await;
    let resp = press(&hub, "open", "press0001").send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(
        body["move"],
        json!({ "id": "press0001", "to": "open", "state": "moving", "error": null })
    );
    let end = move_over(&hub).await;
    assert_eq!(end.last_move.unwrap().state, "done");
    assert_eq!(end.state, "open");
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn copies_of_a_press_send_one_command() {
    let fake = fake_meross::start(false, Behaviour::Moves).await;
    let hub = hub_with_door(&fake.url).await;
    door_known(&hub).await;
    // All at once...
    let copies: Vec<_> = (0..8)
        .map(|_| tokio::spawn(press(&hub, "open", "press0001").send()))
        .collect();
    for copy in copies {
        assert_eq!(copy.await.unwrap().unwrap().status(), 200);
    }
    // ...one while it moves or just after, and one once it's long over, late.
    let again = press(&hub, "open", "press0001").send().await.unwrap();
    assert_eq!(again.status(), 200);
    move_over(&hub).await;
    let late = action_sent(&hub, "open", 20_000)
        .header(hub::api::COMMAND_ID, "press0001")
        .send()
        .await
        .unwrap();
    assert_eq!(late.status(), 200);
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1);

    // Another press is another command.
    let other = press(&hub, "close", "press0002").send().await.unwrap();
    assert_eq!(other.status(), 200);
    move_over(&hub).await;
    assert_eq!(fake.sets.load(Ordering::SeqCst), 2);
}

/// The phone's connection dropping used to drop the move with it, and let a
/// second press pulse a moving door.
#[tokio::test]
async fn a_move_carries_on_without_the_phone_and_still_blocks_another() {
    let fake = fake_meross::start(true, Behaviour::Stuck).await;
    let hub = hub_with_door(&fake.url).await;
    door_known(&hub).await;
    // An older app, whose request stays open until the door gets there.
    let gone = action(&hub, "close")
        .timeout(Duration::from_millis(100))
        .send()
        .await;
    assert!(gone.unwrap_err().is_timeout());
    let second = press(&hub, "close", "press0002").send().await.unwrap();
    assert_eq!(second.status(), 409);
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1);

    let end = move_over(&hub).await.last_move.unwrap();
    assert_eq!(end.state, "failed");
    assert!(end.error.unwrap().contains("still open after"));
}

#[tokio::test]
async fn a_new_press_that_is_late_or_from_before_a_restart_sends_nothing() {
    let fake = fake_meross::start(false, Behaviour::Moves).await;
    let hub = hub_with_door(&fake.url).await;
    door_known(&hub).await;
    for age in [20_000, 10_000] {
        // The hub has only just started: 10 s ago was before that.
        let resp = action_sent(&hub, "open", age)
            .header(hub::api::COMMAND_ID, "press0001")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 409);
    }
    let bad = press(&hub, "open", "no spaces").send().await.unwrap();
    assert_eq!(bad.status(), 400);
    assert_eq!(fake.sets.load(Ordering::SeqCst), 0);
    assert_eq!(door_view(&hub).await.last_move, None);
}

#[tokio::test]
async fn an_opener_that_doesnt_answer_fails_the_press_and_its_copies() {
    let fake = fake_meross::start(false, Behaviour::Moves).await;
    let hub = hub_with_door(&fake.url).await;
    door_known(&hub).await;
    fake.silent.store(true, Ordering::SeqCst);
    for _ in 0..2 {
        let resp = press(&hub, "open", "press0001").send().await.unwrap();
        assert_eq!(resp.status(), 502);
    }
    assert_eq!(fake.sets.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn already_closed_sends_nothing_and_bad_actions_are_400() {
    let fake = fake_meross::start(false, Behaviour::Moves).await;
    let hub = hub_with_door(&fake.url).await;
    let resp = action(&hub, "close").send().await.unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(fake.sets.load(Ordering::SeqCst), 0);
    assert_eq!(action(&hub, "toggle").send().await.unwrap().status(), 400);
}

#[tokio::test]
async fn a_late_or_untimed_command_is_refused_and_sends_nothing() {
    let fake = fake_meross::start(false, Behaviour::Moves).await;
    let hub = hub_with_door(&fake.url).await;
    door_known(&hub).await;

    let untimed = reqwest::Client::new()
        .post(format!("{hub}/api/garage-door"))
        .json(&json!({ "action": "open" }))
        .send()
        .await
        .unwrap();
    assert_eq!(untimed.status(), 400);

    let late = action_sent(&hub, "open", 20_000).send().await.unwrap();
    assert_eq!(late.status(), 409);
    let body: Value = late.json().await.unwrap();
    assert!(
        body["error"].as_str().unwrap().contains("took 20 s"),
        "{body}"
    );

    let ahead = action_sent(&hub, "open", -20_000).send().await.unwrap();
    assert_eq!(ahead.status(), 409);
    let body: Value = ahead.json().await.unwrap();
    assert!(body["error"].as_str().unwrap().contains("ahead"), "{body}");

    assert_eq!(fake.sets.load(Ordering::SeqCst), 0);

    // A little skew either way is fine.
    let skewed = action_sent(&hub, "open", 5_000).send().await.unwrap();
    assert_eq!(skewed.status(), 200);
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn without_a_door_it_is_404() {
    let hub = hub(&nowhere().await).await;
    let resp = reqwest::get(format!("{hub}/api/garage-door"))
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
}
