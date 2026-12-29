//! The hub API against a fake go2rtc, shaped like go2rtc 1.9.15's real
//! responses: `/api/streams` is an object keyed by stream name, and
//! `/api/webrtc` takes a JSON offer and returns a JSON answer.

#[path = "support/hub_api.rs"]
mod hub_api;

use axum::Json;
use axum::extract::Query;
use axum::routing::{get, post};
use hub::api::{ApiState, Camera, serve};
use hub_api::{hub, nowhere, start};
use serde_json::{Value, json};
use tokio::net::TcpListener;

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
