//! The hub's HTTP API for the app, on the LAN. The app talks only to this;
//! go2rtc stays on localhost behind it.
//!
//! - `GET  /api/health`               → `{"ok": true}`
//! - `GET  /api/cameras`              → `[{"name": "garage", "live": true}, ...]`
//! - `POST /api/cameras/{name}/webrtc` with `{"type":"offer","sdp":...}`
//!   → go2rtc's `{"type":"answer","sdp":...}`. go2rtc puts its ICE
//!   candidates in the answer, so one round trip is the whole handshake.
//! - `GET  /api/garage-door`          → `{"name": "garage_door", "state": "open"|"closed"|"unknown", "online": true, "camera": "garage"}`
//!   (`camera` is the camera that shows the door, or null)
//! - `POST /api/garage-door` with `{"action":"open"|"close"}` → the same
//!   shape once the door gets there (one command, never resent). 409 if a
//!   command is already running, 504 if the door didn't get there in its
//!   travel time, 502 if the opener is unreachable. 404 if no door is
//!   configured.
//! - `GET  /api/lights`               → `[{"name": "driveway_lights", "on": true|false|null, "online": true}, ...]`
//!   (`on` is null until the plug has been read)
//! - `POST /api/lights/{name}` with `{"on": true|false}` → that light, once
//!   the plug reads back switched. 404 for an unknown light, 502 if the plug
//!   is unreachable or didn't switch.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, http::header};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::watch;
use tracing::{info, warn};

use crate::kasa::KasaClient;
use crate::kasa::plug;
use crate::kasa::watch::LightStatus;
use crate::meross::MerossClient;
use crate::meross::Position;
use crate::meross::door::{self, OperateError, OperateOptions, Outcome};
use crate::meross::watch::DoorStatus;

#[derive(Clone)]
pub struct ApiState {
    inner: Arc<Inner>,
}

struct Inner {
    /// Camera names, in the order the app shows them.
    cameras: Vec<String>,
    /// go2rtc's API base URL, e.g. `http://127.0.0.1:1984`.
    go2rtc: String,
    http: reqwest::Client,
    garage_door: Option<GarageDoor>,
    /// In the order the app shows them.
    lights: Vec<Light>,
}

/// A light on a Kasa plug, as the API drives it.
pub struct Light {
    pub name: String,
    pub client: Arc<KasaClient>,
    /// Shared with the plug's watcher, which keeps it current.
    pub status: Arc<watch::Sender<LightStatus>>,
}

/// The garage door, as the API drives it.
pub struct GarageDoor {
    pub name: String,
    pub channel: u32,
    /// The camera that shows the door, for the app.
    pub camera: Option<String>,
    pub client: Arc<MerossClient>,
    /// Shared with the door's watcher, which keeps it current.
    pub status: Arc<watch::Sender<DoorStatus>>,
    pub operate: OperateOptions,
    /// Held while a command runs, so two taps can't send two pulses.
    pub busy: tokio::sync::Mutex<()>,
}

impl ApiState {
    pub fn new(cameras: Vec<String>, go2rtc: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(10))
            .build()
            .expect("reqwest client builds with static config");
        Self {
            inner: Arc::new(Inner {
                cameras,
                go2rtc: go2rtc.into().trim_end_matches('/').to_string(),
                http,
                garage_door: None,
                lights: Vec::new(),
            }),
        }
    }

    pub fn with_light(mut self, light: Light) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set up before the state is shared")
            .lights
            .push(light);
        self
    }

    pub fn with_garage_door(mut self, door: GarageDoor) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set up before the state is shared")
            .garage_door = Some(door);
        self
    }
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/cameras", get(cameras))
        .route("/api/cameras/{name}/webrtc", post(webrtc))
        .route(
            "/api/garage-door",
            get(garage_door).post(operate_garage_door),
        )
        .route("/api/lights", get(lights))
        .route("/api/lights/{name}", post(switch_light))
        .with_state(state)
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LightView {
    pub name: String,
    /// `None` until the plug has been read.
    pub on: Option<bool>,
    pub online: bool,
}

fn light_view(light: &Light) -> LightView {
    let status = *light.status.borrow();
    LightView {
        name: light.name.clone(),
        on: status.on,
        online: status.online,
    }
}

async fn lights(State(state): State<ApiState>) -> Json<Vec<LightView>> {
    Json(state.inner.lights.iter().map(light_view).collect())
}

#[derive(Debug, Deserialize)]
struct Switch {
    on: bool,
}

async fn switch_light(
    State(state): State<ApiState>,
    Path(name): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    let Some(light) = state.inner.lights.iter().find(|l| l.name == name) else {
        return error(StatusCode::NOT_FOUND, format!("no light named {name:?}"));
    };
    let Ok(Switch { on }) = serde_json::from_slice(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            r#"expected {"on":true} or {"on":false}"#,
        );
    };
    info!(light = %light.name, on, "light switched from the app");
    match plug::set(&light.client, on).await {
        Ok(info) => {
            light.status.send_modify(|s| {
                s.online = true;
                s.on = Some(info.on);
            });
            Json(light_view(light)).into_response()
        }
        Err(e) => {
            warn!(light = %light.name, %e, "switching the light failed");
            error(StatusCode::BAD_GATEWAY, format!("{}: {e}", light.name))
        }
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct GarageDoorView {
    pub name: String,
    /// `open`, `closed` or `unknown`.
    pub state: String,
    pub online: bool,
    /// The camera that shows the door, if one is set.
    pub camera: Option<String>,
}

fn view(door: &GarageDoor, status: DoorStatus) -> GarageDoorView {
    GarageDoorView {
        name: door.name.clone(),
        state: status.position.map_or("unknown".into(), |p| p.to_string()),
        online: status.online,
        camera: door.camera.clone(),
    }
}

fn no_door() -> Response {
    error(StatusCode::NOT_FOUND, "The hub has no garage door.")
}

async fn garage_door(State(state): State<ApiState>) -> Response {
    let Some(door) = &state.inner.garage_door else {
        return no_door();
    };
    let status = *door.status.borrow();
    Json(view(door, status)).into_response()
}

#[derive(Debug, Deserialize)]
struct Action {
    action: String,
}

async fn operate_garage_door(State(state): State<ApiState>, body: axum::body::Bytes) -> Response {
    let Some(door) = &state.inner.garage_door else {
        return no_door();
    };
    let target = match serde_json::from_slice::<Action>(&body) {
        Ok(a) if a.action == "open" => Position::Open,
        Ok(a) if a.action == "close" => Position::Closed,
        _ => {
            return error(
                StatusCode::BAD_REQUEST,
                r#"expected {"action":"open"} or {"action":"close"}"#,
            );
        }
    };
    let Ok(_guard) = door.busy.try_lock() else {
        return error(StatusCode::CONFLICT, "The door is already moving.");
    };
    info!(door = %door.name, %target, "garage door command from the app");
    let result = door::operate(&door.client, door.channel, target, &door.operate).await;
    match result {
        Ok(outcome) => {
            let position = outcome.state().position;
            door.status.send_modify(|s| {
                s.online = true;
                s.position = Some(position);
            });
            if let Outcome::Moved(_) = outcome {
                info!(door = %door.name, %position, "garage door got there");
            }
            Json(view(door, *door.status.borrow())).into_response()
        }
        Err(OperateError::TimedOut { position, after }) => {
            warn!(door = %door.name, %position, ?after, "garage door didn't get there");
            door.status.send_modify(|s| s.position = Some(position));
            let message = format!("The door is still {position} after {}s.", after.as_secs());
            (
                StatusCode::GATEWAY_TIMEOUT,
                Json(json!({ "error": message, "state": position.to_string() })),
            )
                .into_response()
        }
        Err(OperateError::Device(e)) => {
            warn!(door = %door.name, %e, "garage door command failed");
            error(StatusCode::BAD_GATEWAY, format!("garage door: {e}"))
        }
    }
}

/// Serves until the listener fails.
pub async fn serve(listener: tokio::net::TcpListener, state: ApiState) -> std::io::Result<()> {
    axum::serve(listener, router(state)).await
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "ok": true }))
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Camera {
    pub name: String,
    /// go2rtc has a stream for it, so it can be watched.
    pub live: bool,
}

async fn cameras(State(state): State<ApiState>) -> Json<Vec<Camera>> {
    let s = &state.inner;
    // go2rtc's /api/streams is an object keyed by stream name. If go2rtc is
    // down, every camera is listed as not live rather than failing the list.
    let streams: serde_json::Map<String, serde_json::Value> = match s
        .http
        .get(format!("{}/api/streams", s.go2rtc))
        .send()
        .await
        .and_then(|r| r.error_for_status())
    {
        Ok(resp) => resp.json().await.unwrap_or_default(),
        Err(e) => {
            warn!(%e, "go2rtc unreachable; listing cameras as not live");
            Default::default()
        }
    };
    Json(
        s.cameras
            .iter()
            .map(|name| Camera {
                name: name.clone(),
                live: streams.contains_key(name),
            })
            .collect(),
    )
}

#[derive(Debug, Deserialize)]
struct Offer {
    #[serde(rename = "type")]
    kind: String,
    sdp: String,
}

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

async fn webrtc(
    State(state): State<ApiState>,
    Path(name): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    let s = &state.inner;
    if !s.cameras.contains(&name) {
        return error(StatusCode::NOT_FOUND, format!("no camera named {name:?}"));
    }
    match serde_json::from_slice::<Offer>(&body) {
        Ok(offer) if offer.kind == "offer" && !offer.sdp.is_empty() => {}
        _ => {
            return error(
                StatusCode::BAD_REQUEST,
                r#"expected {"type":"offer","sdp":"..."}"#,
            );
        }
    }
    let resp = s
        .http
        .post(format!("{}/api/webrtc", s.go2rtc))
        .query(&[("src", &name)])
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await;
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            warn!(%e, camera = %name, "go2rtc unreachable");
            return error(StatusCode::BAD_GATEWAY, "video service unreachable");
        }
    };
    let status = resp.status();
    let answer = resp.bytes().await.unwrap_or_default();
    if !status.is_success() {
        let detail = String::from_utf8_lossy(&answer).trim().to_string();
        warn!(camera = %name, %status, %detail, "go2rtc refused the offer");
        return error(StatusCode::BAD_GATEWAY, format!("video service: {detail}"));
    }
    ([(header::CONTENT_TYPE, "application/json")], answer).into_response()
}
