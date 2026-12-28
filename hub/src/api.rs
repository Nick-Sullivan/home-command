//! The hub's API for the app. The app talks only to this; go2rtc stays on
//! localhost behind it.
//!
//! Phones use HTTPS (`api.listen_tls`, see [`phone_router`]) and show the
//! client certificate they got when they paired; without one, only
//! `/api/health` and `/api/pair` answer (401, or 403 for a certificate
//! that's been unpaired). Plain HTTP (`api.listen`) is on localhost only,
//! for the Pi's status page and updater, and has no `/api/pair`.
//!
//! - `POST /api/pair` with `{"code": ..., "public_key": ..., "signature": ...}`
//!   (see [`crate::pairing`]) → `{"name": ..., "certificate": ..., "ca": ...}`.
//!   403 for a wrong or expired code, 400 for an unusable key.
//! - `GET  /api/health`               → `{"ok": true}`
//! - `GET  /api/cameras`              → `[{"name": "garage", "live": true}, ...]`
//! - `POST /api/cameras/{name}/webrtc` with `{"type":"offer","sdp":...}`
//!   → go2rtc's `{"type":"answer","sdp":...}`. go2rtc puts its ICE
//!   candidates in the answer, so one round trip is the whole handshake.
//! - `GET  /api/garage-door`          → `{"name": "garage_door", "state": "open"|"closed"|"opening"|"closing"|"unknown", "source": "camera"|"sensor", "sensor": "open"|"closed"|"unknown", "camera_state": "closing"|...|"unknown"|null, "open_percent": 45|null, "online": true, "camera": "garage", "more_cameras": ["front"]}`
//!   (`state` is the camera's view while it has one, otherwise the
//!   opener's sensor, which only knows open or closed; `source` says which.
//!   `sensor` and `camera_state` are each one's own reading: `camera_state`
//!   is `unknown` while the camera has no recent picture, and null if no
//!   camera watches the door. `open_percent` is roughly how far open the
//!   door is (0 closed, 100 fully open, rough in between), only while
//!   `state` comes from the camera. `online` is whether the opener answers.
//!   `camera` is the camera that shows the door, or null; `more_cameras`
//!   are others to show with it)
//!   Also `move`, the latest one the app asked for: `{"id": "..."|null,
//!   "to": "open"|"closed", "state": "sending"|"moving"|"done"|"failed",
//!   "error": "..."|null}`, or null if there hasn't been one. (Its being
//!   there at all tells the app that this hub knows `X-Command-Id`.)
//! - `POST /api/garage-door` with `{"action":"open"|"close"}`, `X-Sent-At`
//!   (when the button was pressed, unix milliseconds) and `X-Command-Id` (a
//!   random ID for the press) â†’ the same shape as soon as the opener has the
//!   command; `move` then says how it's going. One press is one command,
//!   however often it's sent: a copy gets the first one's result. The move
//!   carries on if the phone goes away. 400 without `X-Sent-At`; 409 if it's
//!   more than [`COMMAND_MAX_AGE`] off the hub's clock (held up on the way,
//!   or a clock is wrong), from before the hub started, or if another move is
//!   running; 504 if the door didn't get there in its travel time, 502 if the
//!   opener is unreachable. 404 if no door is configured. Without
//!   `X-Command-Id` (older apps) it answers once the door gets there.
//! - `GET  /api/hub`                  → `{"id": "0123456789abcdef", "relay": "abc-ats.iot.<region>.amazonaws.com"|null}`
//!   (the hub's relay id and the relay it's reachable through from outside
//!   the home, see [`crate::relay`]; null if it has none)
//! - `GET  /api/lights`               → `[{"name": "driveway_lights", "on": true|false|null, "online": true, "camera": "front"}, ...]`
//!   (`on` is null until the plug has been read; `camera` is the camera
//!   that shows what the light lights, or null)
//! - `POST /api/lights/{name}` with `{"on": true|false}` → that light, once
//!   the plug reads back switched. 404 for an unknown light, 502 if the plug
//!   is unreachable or didn't switch.
//! - `GET  /api/vacuum`               → `{"name": "vacuum", "online": true, "state": "cleaning", "battery": 87, "progress": 44, "clean_area_m2": 26, "clean_seconds": 1620, "error": null, "dock_error": null, "duid": "abc123"}`
//!   (`state` is a word to show as it is, see
//!   [`crate::roborock::Status::word`]; it and `battery`, in percent, are
//!   null until the vacuum has been read. `progress` (percent),
//!   `clean_area_m2` and `clean_seconds` are this clean's, null when it isn't
//!   cleaning. `error` and `dock_error` are Roborock's numbers, or null.
//!   `duid` is Roborock's ID for it, null if hub.toml doesn't have it.)
//!   404 if no vacuum is configured. Read-only: there's no `POST`.
//! - `GET  /api/status`               → everything the Pi's status page
//!   shows about the hub: version, uptime, each device's reachability, each
//!   camera's video, the door and the lights. See [`StatusView`].

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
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
use crate::meross::door::{self, Begun, OperateError, OperateOptions};
use crate::meross::watch::DoorStatus;
use crate::moves::{Failure, MoveView, Moves, Refused, Step};
use crate::pairing::{PairError, PairRequest, Pairing};
use crate::roborock::watch::VacuumStatus;
use crate::status::{DeviceBoard, Reachability, VERSION};
use crate::tls::{Peer, TlsListener};
use crate::vision::watch::VisionStatus;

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
    vacuum: Option<Vacuum>,
    status: StatusSource,
    hub: HubInfo,
}

/// `GET /api/hub`: how the app reaches this hub from outside the home.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubInfo {
    /// [`crate::pairing::HubCa::id`]: names the hub's relay topics.
    pub id: String,
    /// The AWS IoT endpoint, if the relay is set up.
    pub relay: Option<String>,
}

/// A door command whose `X-Sent-At` is further than this from the hub's
/// clock isn't sent: one held up on the way never moves the door late.
pub const COMMAND_MAX_AGE: Duration = Duration::from_secs(15);

/// The header a door command carries: when the phone sent it, in unix
/// milliseconds.
pub const SENT_AT: &str = "x-sent-at";

/// The header naming the press a door command is for, the same on every
/// copy of it.
pub const COMMAND_ID: &str = "x-command-id";

/// What `/api/status` reports from, besides the door and lights.
pub struct StatusSource {
    pub board: DeviceBoard,
    /// Every configured device name, so ones not heard from yet are listed.
    pub devices: Vec<String>,
    /// Cameras whose `video` is off in hub.toml (never streamed).
    pub no_video: Vec<String>,
    pub started: std::time::Instant,
}

impl Default for StatusSource {
    fn default() -> Self {
        Self {
            board: DeviceBoard::default(),
            devices: Vec::new(),
            no_video: Vec::new(),
            started: std::time::Instant::now(),
        }
    }
}

/// A light on a Kasa plug, as the API drives it.
pub struct Light {
    pub name: String,
    /// The camera that shows what the light lights, for the app.
    pub camera: Option<String>,
    pub client: Arc<KasaClient>,
    /// Shared with the plug's watcher, which keeps it current.
    pub status: Arc<watch::Sender<LightStatus>>,
}

/// The vacuum, as the API shows it.
pub struct Vacuum {
    pub name: String,
    pub duid: Option<String>,
    /// Shared with the vacuum's watcher, which keeps it current.
    pub status: Arc<watch::Sender<VacuumStatus>>,
}

/// The garage door, as the API drives it.
pub struct GarageDoor {
    pub name: String,
    pub channel: u32,
    /// The camera that shows the door, for the app.
    pub camera: Option<String>,
    /// Other cameras the app shows with it.
    pub more_cameras: Vec<String>,
    pub client: Arc<MerossClient>,
    /// Shared with the door's watcher, which keeps it current.
    pub status: Arc<watch::Sender<DoorStatus>>,
    /// The door as its camera sees it, if it's watched through one.
    pub vision: Option<Arc<watch::Sender<VisionStatus>>>,
    pub operate: OperateOptions,
    /// The moves the app asked for: one at a time, each press once.
    pub moves: Moves,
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
                vacuum: None,
                status: StatusSource::default(),
                hub: HubInfo::default(),
            }),
        }
    }

    pub fn with_hub(mut self, hub: HubInfo) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set up before the state is shared")
            .hub = hub;
        self
    }

    pub fn with_status(mut self, status: StatusSource) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set up before the state is shared")
            .status = status;
        self
    }

    pub fn with_light(mut self, light: Light) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set up before the state is shared")
            .lights
            .push(light);
        self
    }

    pub fn with_vacuum(mut self, vacuum: Vacuum) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set up before the state is shared")
            .vacuum = Some(vacuum);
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
        .route("/api/vacuum", get(vacuum))
        .route("/api/status", get(status))
        .route("/api/hub", get(hub_info))
        .with_state(state)
}

async fn hub_info(State(state): State<ApiState>) -> Json<HubInfo> {
    Json(state.inner.hub.clone())
}

/// The press a command is for, if it says.
fn command_id(headers: &HeaderMap) -> Result<Option<String>, (StatusCode, String)> {
    let Some(id) = headers.get(COMMAND_ID) else {
        return Ok(None);
    };
    match id.to_str() {
        Ok(id) if (8..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            Ok(Some(id.into()))
        }
        _ => Err((StatusCode::BAD_REQUEST, "Bad X-Command-Id.".into())),
    }
}

/// How old a command is. Refuses one whose `X-Sent-At` is missing or more
/// than [`COMMAND_MAX_AGE`] from `now_ms`.
fn check_sent_at(headers: &HeaderMap, now_ms: u64) -> Result<Duration, (StatusCode, String)> {
    let Some(sent) = headers
        .get(SENT_AT)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
    else {
        return Err((
            StatusCode::BAD_REQUEST,
            "The command has no X-Sent-At time. Update the app.".into(),
        ));
    };
    let off = now_ms.abs_diff(sent);
    if off > COMMAND_MAX_AGE.as_millis() as u64 {
        let secs = off / 1000;
        let message = if sent < now_ms {
            format!("The command took {secs} s to reach the hub, so it wasn't sent.")
        } else {
            format!("The phone's clock is {secs} s ahead of the hub's, so the command wasn't sent.")
        };
        return Err((StatusCode::CONFLICT, message));
    }
    Ok(Duration::from_millis(now_ms.saturating_sub(sent)))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LightView {
    pub name: String,
    /// `None` until the plug has been read.
    pub on: Option<bool>,
    pub online: bool,
    /// The camera that shows what the light lights, if one is set.
    pub camera: Option<String>,
}

fn light_view(light: &Light) -> LightView {
    let status = *light.status.borrow();
    LightView {
        name: light.name.clone(),
        on: status.on,
        online: status.online,
        camera: light.camera.clone(),
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VacuumView {
    pub name: String,
    /// Whether the hub can reach the vacuum right now.
    pub online: bool,
    /// Null until the vacuum has been read.
    pub state: Option<String>,
    pub battery: Option<i64>,
    pub progress: Option<i64>,
    pub clean_area_m2: Option<i64>,
    pub clean_seconds: Option<i64>,
    pub error: Option<i64>,
    pub dock_error: Option<i64>,
    pub duid: Option<String>,
}

async fn vacuum(State(state): State<ApiState>) -> Response {
    let Some(vacuum) = &state.inner.vacuum else {
        return error(StatusCode::NOT_FOUND, "no vacuum is configured");
    };
    let VacuumStatus { online, last } = vacuum.status.borrow().clone();
    let last = last.as_ref();
    // Between cleans the vacuum still reports the last one's.
    let clean = last.filter(|s| s.cleaning);
    let fault = |code: i64| (code != 0).then_some(code);
    Json(VacuumView {
        name: vacuum.name.clone(),
        online,
        state: last.map(|s| s.word()),
        battery: last.map(|s| s.battery),
        progress: clean.and_then(|s| s.progress),
        clean_area_m2: clean
            .and_then(|s| s.clean_area)
            .map(|mm2| (mm2 + 500_000) / 1_000_000),
        clean_seconds: clean.and_then(|s| s.clean_seconds),
        error: last.and_then(|s| fault(s.error)),
        dock_error: last.and_then(|s| fault(s.dock_error)),
        duid: vacuum.duid.clone(),
    })
    .into_response()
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
    /// `open`, `closed`, `opening`, `closing` or `unknown`.
    pub state: String,
    /// Where `state` came from: `camera`, or `sensor` (the opener's).
    pub source: String,
    /// The opener's sensor: `open`, `closed` or `unknown`.
    pub sensor: String,
    /// The camera's own reading: `open`, `closed`, `opening`, `closing`, or
    /// `unknown` while it has no recent picture. `None` if no camera watches
    /// the door.
    pub camera_state: Option<String>,
    /// Roughly how far open the door is, 0–100, while `state` comes from
    /// the camera (the sensor can't tell); `None` otherwise, and while the
    /// camera doesn't know (a hub started with the door partway open).
    pub open_percent: Option<u8>,
    /// Whether the opener answers.
    pub online: bool,
    /// The camera that shows the door, if one is set.
    pub camera: Option<String>,
    /// Other cameras to show with it.
    pub more_cameras: Vec<String>,
    /// The latest move the app asked for.
    #[serde(rename = "move")]
    pub last_move: Option<MoveView>,
}

/// The camera's view counts while its last frame is this recent.
const CAMERA_FRESH: Duration = Duration::from_secs(3);

fn view(door: &GarageDoor, status: DoorStatus) -> GarageDoorView {
    let sensor = status.position.map_or("unknown".into(), |p| p.to_string());
    let camera = door.vision.as_ref().map(|v| {
        let v = v.borrow();
        v.trusted(CAMERA_FRESH).map(|state| (state, v.open_percent))
    });
    let (state, source, open_percent) = match camera.flatten() {
        Some((state, percent)) => (state.to_string(), "camera", percent),
        None => (sensor.clone(), "sensor", None),
    };
    GarageDoorView {
        name: door.name.clone(),
        state,
        source: source.into(),
        sensor,
        camera_state: camera.map(|c| c.map_or("unknown".into(), |(s, _)| s.to_string())),
        open_percent,
        online: status.online,
        camera: door.camera.clone(),
        more_cameras: door.more_cameras.clone(),
        last_move: door.moves.latest(),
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

async fn operate_garage_door(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Some(door) = &state.inner.garage_door else {
        return no_door();
    };
    let refuse = |(status, message): (StatusCode, String)| {
        warn!(door = %door.name, %message, "garage door command refused");
        error(status, message)
    };
    let id = match command_id(&headers) {
        Ok(id) => id,
        Err(e) => return refuse(e),
    };
    // A copy of a press that's already in: how it went, however late.
    if let Some(step) = id.as_deref().and_then(|id| door.moves.find(id)) {
        info!(door = %door.name, "the same garage door press again");
        return answer(door, step, false).await;
    }
    let age = match check_sent_at(&headers, now_ms()) {
        Ok(age) => age,
        Err(e) => return refuse(e),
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
    let to_the_end = id.is_none();
    let started = door.moves.start(id, target, age, |step| {
        info!(door = %door.name, %target, "garage door command from the app");
        run_move(state.clone(), target, step)
    });
    match started {
        Ok(step) => answer(door, step, to_the_end).await,
        Err(Refused::Busy) => refuse((StatusCode::CONFLICT, "The door is already moving.".into())),
        Err(Refused::Restarted) => refuse((StatusCode::CONFLICT, "The hub restarted.".into())),
    }
}

/// Answers a command once the opener has it, or (`to_the_end`) once the door
/// is there.
async fn answer(door: &GarageDoor, mut step: watch::Receiver<Step>, to_the_end: bool) -> Response {
    let ready = |s: &Step| match s {
        Step::Sending => false,
        Step::Moving => !to_the_end,
        Step::Done | Step::Failed(_) => true,
    };
    let Ok(step) = step.wait_for(ready).await.map(|s| s.clone()) else {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "The hub went wrong.");
    };
    match step {
        Step::Failed(Failure {
            message,
            left: Some(position),
        }) => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({ "error": message, "state": position.to_string() })),
        )
            .into_response(),
        Step::Failed(Failure { message, .. }) => error(StatusCode::BAD_GATEWAY, message),
        _ => Json(view(door, *door.status.borrow())).into_response(),
    }
}

/// One move, start to finish: one command, then polling. In a task of its
/// own, so it doesn't stop when the phone's connection does.
async fn run_move(state: ApiState, target: Position, step: watch::Sender<Step>) {
    let Some(door) = &state.inner.garage_door else {
        return;
    };
    let arrived = |position: Position| {
        door.status.send_modify(|s| {
            s.online = true;
            s.position = Some(position);
        });
    };
    let result = match door::begin(&door.client, door.channel, target, &door.operate).await {
        Ok(Begun::AlreadyThere(now)) => Ok(now),
        Ok(Begun::Sent(sent)) => {
            step.send_replace(Step::Moving);
            door::wait(&door.client, door.channel, target, &door.operate, sent).await
        }
        Err(e) => Err(e),
    };
    step.send_replace(match result {
        Ok(now) => {
            arrived(now.position);
            info!(door = %door.name, position = %now.position, "garage door got there");
            Step::Done
        }
        Err(OperateError::TimedOut { position, after }) => {
            warn!(door = %door.name, %position, ?after, "garage door didn't get there");
            door.status.send_modify(|s| s.position = Some(position));
            Step::Failed(Failure {
                message: format!("The door is still {position} after {}s.", after.as_secs()),
                left: Some(position),
            })
        }
        Err(OperateError::Device(e)) => {
            warn!(door = %door.name, %e, "garage door command failed");
            Step::Failed(Failure {
                message: format!("garage door: {e}"),
                left: None,
            })
        }
    });
}

/// Serves plain HTTP until the listener fails: no certificates, so only on
/// localhost (the Pi's status page and updater).
pub async fn serve(listener: tokio::net::TcpListener, state: ApiState) -> std::io::Result<()> {
    axum::serve(listener, router(state)).await
}

/// The API for phones, over HTTPS: every route needs a paired phone's
/// certificate, except `/api/health` and `/api/pair`.
pub fn phone_router(state: ApiState, pairing: Arc<Pairing>) -> Router {
    router(state)
        .route_layer(middleware::from_fn_with_state(
            pairing.clone(),
            require_paired_phone,
        ))
        .merge(
            Router::new()
                .route("/api/pair", post(pair))
                .with_state(pairing),
        )
}

/// Serves [`phone_router`] until the runtime stops.
pub async fn serve_tls(
    listener: TlsListener,
    state: ApiState,
    pairing: Arc<Pairing>,
) -> std::io::Result<()> {
    axum::serve(
        listener,
        phone_router(state, pairing).into_make_service_with_connect_info::<Peer>(),
    )
    .await
}

async fn require_paired_phone(
    State(pairing): State<Arc<Pairing>>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    request: Request,
    next: Next,
) -> Response {
    // So the app can check an address is a hub before it's paired.
    if request.uri().path() == "/api/health" {
        return next.run(request).await;
    }
    match &peer.certificate {
        Some(fp) if pairing.is_paired(fp) => next.run(request).await,
        Some(fp) => {
            warn!(peer = %peer.addr, certificate = %fp, "refused a phone that isn't paired (unpaired?)");
            error(StatusCode::FORBIDDEN, NOT_PAIRED)
        }
        None => error(StatusCode::UNAUTHORIZED, NOT_PAIRED),
    }
}

const NOT_PAIRED: &str = "This phone isn't paired with the hub.";

async fn pair(State(pairing): State<Arc<Pairing>>, body: axum::body::Bytes) -> Response {
    let Ok(request) = serde_json::from_slice::<PairRequest>(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            r#"expected {"code":...,"public_key":...,"signature":...}"#,
        );
    };
    match pairing.pair(&request).await {
        Ok(reply) => Json(reply).into_response(),
        Err(e) => {
            let status = match e {
                PairError::NotWaiting | PairError::Expired | PairError::WrongCode => {
                    StatusCode::FORBIDDEN
                }
                PairError::BadKey => StatusCode::BAD_REQUEST,
                PairError::Hub(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            warn!(%e, "pairing refused");
            error(status, e.to_string())
        }
    }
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

/// The names of go2rtc's streams, or `None` if go2rtc didn't answer within
/// `timeout`.
async fn go2rtc_streams(s: &Inner, timeout: Duration) -> Option<Vec<String>> {
    // go2rtc's /api/streams is an object keyed by stream name.
    let result = s
        .http
        .get(format!("{}/api/streams", s.go2rtc))
        .timeout(timeout)
        .send()
        .await
        .and_then(|r| r.error_for_status());
    match result {
        Ok(resp) => {
            let streams: serde_json::Map<String, serde_json::Value> =
                resp.json().await.unwrap_or_default();
            Some(streams.keys().cloned().collect())
        }
        Err(e) => {
            warn!(%e, "go2rtc unreachable");
            None
        }
    }
}

async fn cameras(State(state): State<ApiState>) -> Json<Vec<Camera>> {
    let s = &state.inner;
    // If go2rtc is down, every camera is listed as not live rather than
    // failing the list.
    let streams = go2rtc_streams(s, Duration::from_secs(10))
        .await
        .unwrap_or_default();
    Json(
        s.cameras
            .iter()
            .map(|name| Camera {
                name: name.clone(),
                live: streams.contains(name),
            })
            .collect(),
    )
}

/// `GET /api/status`: what the Pi's status page shows about the hub.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct StatusView {
    /// The release tag, or `dev`.
    pub version: String,
    pub uptime_secs: u64,
    /// Every configured device; `online` is null until it's been heard from.
    pub devices: Vec<DeviceStatusView>,
    pub cameras: Vec<CameraStatusView>,
    pub garage_door: Option<GarageDoorView>,
    pub lights: Vec<LightView>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceStatusView {
    pub name: String,
    pub online: Option<bool>,
    /// Unix seconds of the last change.
    pub since: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CameraStatusView {
    pub name: String,
    /// `live` (go2rtc streams it), `not_live` (go2rtc has no stream or is
    /// down), `video_loss` (the NVR says it lost video) or `off`
    /// (`video = false` in hub.toml).
    pub video: String,
}

async fn status(State(state): State<ApiState>) -> Json<StatusView> {
    let s = &state.inner;
    // Short: the status page asks every few seconds and must stay fast.
    let streams = go2rtc_streams(s, Duration::from_millis(500))
        .await
        .unwrap_or_default();
    let devices = s
        .status
        .devices
        .iter()
        .map(|name| {
            let r: Option<Reachability> = s.status.board.device(name);
            DeviceStatusView {
                name: name.clone(),
                online: r.as_ref().map(|r| r.online),
                since: r.as_ref().map(|r| r.since),
                reason: r.and_then(|r| r.reason),
            }
        })
        .collect();
    let cameras = s
        .cameras
        .iter()
        .map(|name| {
            let video = if s.status.no_video.contains(name) {
                "off"
            } else if s.status.board.video_lost(name) {
                "video_loss"
            } else if streams.contains(name) {
                "live"
            } else {
                "not_live"
            };
            CameraStatusView {
                name: name.clone(),
                video: video.into(),
            }
        })
        .collect();
    Json(StatusView {
        version: VERSION.into(),
        uptime_secs: s.status.started.elapsed().as_secs(),
        devices,
        cameras,
        garage_door: s
            .garage_door
            .as_ref()
            .map(|door| view(door, *door.status.borrow())),
        lights: s.lights.iter().map(light_view).collect(),
    })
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
