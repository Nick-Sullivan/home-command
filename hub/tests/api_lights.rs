//! The hub API's lights, against the fake Kasa plug built from the real
//! captures.

#[path = "support/fake_kasa.rs"]
mod fake_kasa;
#[path = "support/hub_api.rs"]
mod hub_api;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use hub::api::{ApiState, Light, LightView, serve};
use hub::kasa::KasaClient;
use hub::kasa::watch::{LightStatus, WatchOptions};
use hub_api::{hub, nowhere};
use serde_json::{Value, json};
use tokio::net::TcpListener;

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
        WatchOptions {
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
