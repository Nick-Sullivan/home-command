//! The hub API against a fake go2rtc, shaped like go2rtc 1.9.15's real
//! responses: `/api/streams` is an object keyed by stream name, and
//! `/api/webrtc` takes a JSON offer and returns a JSON answer.

use axum::Json;
use axum::extract::Query;
use axum::routing::{get, post};
use hub::api::{ApiState, Camera, serve};
use serde_json::{Value, json};
use tokio::net::TcpListener;

/// Starts `app` on a free localhost port and returns its base URL.
async fn start(app: axum::Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

async fn fake_go2rtc() -> String {
    start(
        axum::Router::new()
            .route(
                "/api/streams",
                // Only garage and front have streams (as alfresco and shed
                // are left out of the real go2rtc.yaml).
                get(|| async { Json(json!({ "garage": {"producers": []}, "front": {} })) }),
            )
            .route(
                "/api/webrtc",
                post(
                    |Query(q): Query<std::collections::HashMap<String, String>>,
                     Json(offer): Json<Value>| async move {
                        Json(json!({
                            "type": "answer",
                            "sdp": format!("answer for {} to {}", q["src"], offer["sdp"].as_str().unwrap()),
                        }))
                    },
                ),
            ),
    )
    .await
}

/// The hub API on a free port, with `go2rtc` as its video service.
async fn hub(go2rtc: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = ApiState::new(
        ["front", "garage", "alfresco"].map(String::from).to_vec(),
        go2rtc,
    );
    tokio::spawn(async move { serve(listener, state).await.unwrap() });
    url
}

/// A URL where nothing listens.
async fn nowhere() -> String {
    let addr = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    format!("http://{addr}")
}

fn offer() -> Value {
    json!({ "type": "offer", "sdp": "v=0 offer" })
}

#[tokio::test]
async fn health() {
    let hub = hub(&nowhere().await).await;
    let body: Value = reqwest::get(format!("{hub}/api/health"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body, json!({ "ok": true }));
}

#[tokio::test]
async fn cameras_are_listed_in_order_with_live_from_go2rtc() {
    let hub = hub(&fake_go2rtc().await).await;
    let cameras: Vec<Camera> = reqwest::get(format!("{hub}/api/cameras"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let live = |name: &str, live| Camera {
        name: name.into(),
        live,
    };
    assert_eq!(
        cameras,
        [
            live("front", true),
            live("garage", true),
            live("alfresco", false)
        ]
    );
}

#[tokio::test]
async fn with_go2rtc_down_cameras_are_listed_as_not_live() {
    let hub = hub(&nowhere().await).await;
    let cameras: Vec<Camera> = reqwest::get(format!("{hub}/api/cameras"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cameras.len(), 3);
    assert!(cameras.iter().all(|c| !c.live));
}

#[tokio::test]
async fn an_offer_is_passed_to_go2rtc_for_that_camera() {
    let hub = hub(&fake_go2rtc().await).await;
    let resp = reqwest::Client::new()
        .post(format!("{hub}/api/cameras/garage/webrtc"))
        .json(&offer())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let answer: Value = resp.json().await.unwrap();
    assert_eq!(
        answer,
        json!({ "type": "answer", "sdp": "answer for garage to v=0 offer" })
    );
}

#[tokio::test]
async fn errors_are_404_400_and_502() {
    let client = reqwest::Client::new();
    let hub_up = hub(&fake_go2rtc().await).await;
    let post = |hub: String, camera: &str, body: Value| {
        client
            .post(format!("{hub}/api/cameras/{camera}/webrtc"))
            .json(&body)
            .send()
    };

    let unknown = post(hub_up.clone(), "porch", offer()).await.unwrap();
    assert_eq!(unknown.status(), 404);

    let not_an_offer = post(hub_up, "garage", json!({ "type": "answer", "sdp": "x" }))
        .await
        .unwrap();
    assert_eq!(not_an_offer.status(), 400);

    let hub_down = hub(&nowhere().await).await;
    let down = post(hub_down, "garage", offer()).await.unwrap();
    assert_eq!(down.status(), 502);
    let body: Value = down.json().await.unwrap();
    assert!(body["error"].as_str().unwrap().contains("unreachable"));
}

// --- Garage door, against the fake opener built from the real captures. ---

#[path = "support/fake_meross.rs"]
mod fake_meross;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use fake_meross::{Behaviour, TEST_KEY};
use hub::api::{GarageDoor, GarageDoorView};
use hub::meross::MerossClient;
use hub::meross::door::OperateOptions;
use hub::meross::watch::{DoorStatus, WatchOptions, watch};
use hub::vision::State;
use hub::vision::watch::VisionStatus;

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
async fn hub_info_says_the_relay() {
    let state = ApiState::new(vec![], nowhere().await).with_hub(hub::api::HubInfo {
        id: "0123456789abcdef".into(),
        relay: Some("example-ats.iot.ap-southeast-2.amazonaws.com".into()),
    });
    let url = start(hub::api::router(state)).await;
    let body: Value = reqwest::get(format!("{url}/api/hub"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        body,
        json!({"id": "0123456789abcdef", "relay": "example-ats.iot.ap-southeast-2.amazonaws.com"})
    );
}

#[tokio::test]
async fn without_a_door_it_is_404() {
    let hub = hub(&nowhere().await).await;
    let resp = reqwest::get(format!("{hub}/api/garage-door"))
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
}

// --- Lights, against the fake Kasa plug built from the real captures. ---

#[path = "support/fake_kasa.rs"]
mod fake_kasa;

use hub::api::{Light, LightView};
use hub::kasa::KasaClient;
use hub::kasa::watch::{LightStatus, WatchOptions as LightWatchOptions};

/// The hub API with one light on `fake`, its watcher running, linked to
/// `camera`.
async fn hub_with_light(fake_addr: &str, camera: Option<&str>) -> String {
    let client = Arc::new(KasaClient::new(fake_addr, Duration::from_millis(500)));
    let status = Arc::new(tokio::sync::watch::Sender::new(LightStatus::default()));
    tokio::spawn(hub::kasa::watch::watch(
        "driveway_lights".into(),
        client.clone(),
        hub::events::EventBus::new(),
        status.clone(),
        LightWatchOptions {
            poll_every: Duration::from_millis(30),
            failures: 2,
        },
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = ApiState::new(vec![], nowhere().await).with_light(Light {
        name: "driveway_lights".into(),
        camera: camera.map(String::from),
        client,
        status,
    });
    tokio::spawn(async move { serve(listener, state).await.unwrap() });
    url
}

async fn lights_known(hub: &str) -> Vec<LightView> {
    for _ in 0..100 {
        let v: Vec<LightView> = reqwest::get(format!("{hub}/api/lights"))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if v.iter().all(|l| l.on.is_some()) {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("light state never known");
}

fn switch(hub: &str, name: &str, body: Value) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("{hub}/api/lights/{name}"))
        .json(&body)
}

#[tokio::test]
async fn lights_are_listed_with_state_from_the_watcher() {
    let fake = fake_kasa::start(false, fake_kasa::Behaviour::Switches).await;
    let hub = hub_with_light(&fake.addr, Some("front")).await;
    assert_eq!(
        lights_known(&hub).await,
        [LightView {
            name: "driveway_lights".into(),
            on: Some(false),
            online: true,
            camera: Some("front".into()),
        }]
    );
}

#[tokio::test]
async fn a_light_without_a_camera_says_null() {
    let fake = fake_kasa::start(false, fake_kasa::Behaviour::Switches).await;
    let hub = hub_with_light(&fake.addr, None).await;
    let lights: Value = reqwest::get(format!("{hub}/api/lights"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(lights[0]["camera"], Value::Null);
}

#[tokio::test]
async fn switching_a_light_returns_it_switched() {
    let fake = fake_kasa::start(false, fake_kasa::Behaviour::Switches).await;
    let hub = hub_with_light(&fake.addr, None).await;
    let resp = switch(&hub, "driveway_lights", json!({ "on": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let view: LightView = resp.json().await.unwrap();
    assert_eq!(view.on, Some(true));
    assert!(fake.on.load(Ordering::SeqCst));
    assert_eq!(fake.sets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn light_errors_are_404_400_and_502() {
    let fake = fake_kasa::start(false, fake_kasa::Behaviour::Stuck).await;
    let hub = hub_with_light(&fake.addr, None).await;
    let status = |name: &'static str, body: Value| {
        let hub = hub.clone();
        async move { switch(&hub, name, body).send().await.unwrap().status() }
    };
    assert_eq!(status("porch", json!({ "on": true })).await, 404);
    assert_eq!(status("driveway_lights", json!({ "on": "yes" })).await, 400);
    // Acknowledged but didn't switch.
    assert_eq!(status("driveway_lights", json!({ "on": true })).await, 502);
}

#[tokio::test]
async fn without_lights_the_list_is_empty() {
    let hub = hub(&nowhere().await).await;
    let lights: Vec<LightView> = reqwest::get(format!("{hub}/api/lights"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(lights.is_empty());
}

/// The hub API with status sources: the NVR was heard from, the door opener
/// wasn't yet, garage lost video and alfresco has `video = false`.
async fn hub_with_status(go2rtc: &str) -> String {
    use hub::events::HubEvent;
    use hub::status::DeviceBoard;
    let board = DeviceBoard::default();
    board.apply(
        &HubEvent::DeviceOnline {
            device: "nvr".into(),
        },
        100,
    );
    board.apply(
        &HubEvent::CameraOffline {
            camera: "garage".into(),
            reason: "video loss".into(),
        },
        150,
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = ApiState::new(
        ["front", "garage", "alfresco"].map(String::from).to_vec(),
        go2rtc,
    )
    .with_status(hub::api::StatusSource {
        board,
        devices: vec!["nvr".into(), "garage_door".into()],
        no_video: vec!["alfresco".into()],
        started: std::time::Instant::now(),
    });
    tokio::spawn(async move { serve(listener, state).await.unwrap() });
    url
}

#[tokio::test]
async fn status_reports_devices_and_each_cameras_video() {
    use hub::api::{CameraStatusView, DeviceStatusView, StatusView};
    let hub = hub_with_status(&fake_go2rtc().await).await;
    let status: StatusView = reqwest::get(format!("{hub}/api/status"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status.version, "dev");
    assert_eq!(
        status.devices,
        [
            DeviceStatusView {
                name: "nvr".into(),
                online: Some(true),
                since: Some(100),
                reason: None,
            },
            DeviceStatusView {
                name: "garage_door".into(),
                online: None,
                since: None,
                reason: None,
            },
        ]
    );
    let video = |name: &str, video: &str| CameraStatusView {
        name: name.into(),
        video: video.into(),
    };
    assert_eq!(
        status.cameras,
        [
            video("front", "live"),
            video("garage", "video_loss"),
            video("alfresco", "off"),
        ]
    );
    assert_eq!(status.garage_door, None);
    assert!(status.lights.is_empty());
}

#[tokio::test]
async fn status_answers_quickly_with_go2rtc_down() {
    let hub = hub_with_status(&nowhere().await).await;
    let started = std::time::Instant::now();
    let status: Value = reqwest::get(format!("{hub}/api/status"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(status["cameras"][0]["video"], "not_live");
    assert_eq!(status["cameras"][2]["video"], "off");
}

// --- The vacuum, against the fake Roborock built from the real captures. ---
// Recorded: docked, cleaning, returning, emptying. Errors are only from
// python-roborock's field names, so they're set by hand.

#[path = "support/fake_roborock.rs"]
mod fake_roborock;

use hub::api::{Vacuum, VacuumView};
use hub::roborock::RoborockClient;
use hub::roborock::watch::VacuumStatus;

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
