//! Watches the door through its camera for as long as the hub runs:
//! publishes the camera's view of the door when it changes, and keeps the
//! latest for the API.
//!
//! The door's sensor reading comes from the event bus (the Meross watcher's
//! `garage_door.state`); drivers don't call each other.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast::{self, error::TryRecvError};
use tokio::sync::watch;
use tracing::{info, warn};

use super::source::Frames;
use super::{Detector, Framing, State};
use crate::events::{EventBus, HubEvent};
use crate::meross::Position;

/// The door as the camera last saw it, for the API.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisionStatus {
    pub state: State,
    /// Rows the door has travelled up from closed.
    pub travel: f64,
    /// Roughly how far open, 0–100 (see [`super::Reading`]).
    pub open_percent: Option<u8>,
    /// The camera's offset being undone, in pixels (see [`super::Reading`]).
    pub offset: (f64, f64),
    /// When the last frame was read.
    pub seen: Option<Instant>,
}

impl Default for VisionStatus {
    fn default() -> Self {
        Self {
            state: State::Unknown,
            travel: 0.0,
            open_percent: None,
            offset: (0.0, 0.0),
            seen: None,
        }
    }
}

impl VisionStatus {
    /// The camera's state, if it's worth trusting: a frame read within
    /// `max_age`, and not unknown.
    pub fn trusted(&self, max_age: Duration) -> Option<State> {
        let fresh = self.seen.is_some_and(|seen| seen.elapsed() <= max_age);
        (fresh && self.state != State::Unknown).then_some(self.state)
    }
}

#[derive(Debug, Clone)]
pub struct WatchOptions {
    pub ffmpeg: PathBuf,
    /// No frame for this long restarts ffmpeg.
    pub stall: Duration,
    /// How long to wait for the sensor's first reading before starting
    /// without it (it says whether a door that's still is closed).
    pub sensor_wait: Duration,
    /// The camera and the sensor disagreeing about a door at rest for this
    /// long is logged.
    pub mismatch: Duration,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            ffmpeg: super::ffmpeg(),
            stall: Duration::from_secs(10),
            sensor_wait: Duration::from_secs(10),
            mismatch: Duration::from_secs(10),
        }
    }
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Runs until the task is dropped. `events` must be subscribed before the
/// door's sensor watcher starts, so its first reading isn't missed.
pub async fn watch(
    door: String,
    url: String,
    framing: Framing,
    mut events: broadcast::Receiver<HubEvent>,
    bus: EventBus,
    status: Arc<watch::Sender<VisionStatus>>,
    opts: WatchOptions,
) {
    let mut detector = Detector::new(framing);
    let mut sensor: Option<Position> = None;
    let started = Instant::now();
    let mut last: Option<State> = None;
    let mut mismatch_since: Option<Instant> = None;
    let mut warned = false;
    let mut backoff = Duration::from_secs(2);
    let publish = |state: State, last: &mut Option<State>| {
        if *last != Some(state) {
            *last = Some(state);
            bus.publish(HubEvent::GarageDoorCamera {
                door: door.clone(),
                state,
            });
        }
    };
    loop {
        let mut frames = match Frames::start(&opts.ffmpeg, &url) {
            Ok(frames) => frames,
            Err(e) => {
                warn!(ffmpeg = %opts.ffmpeg.display(), %e, "can't start ffmpeg for the door's camera");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(60));
                continue;
            }
        };
        info!(door = %door, "watching the door through its camera");
        loop {
            let frame = match tokio::time::timeout(opts.stall, frames.next()).await {
                Ok(Ok(frame)) => frame,
                Ok(Err(e)) => {
                    warn!(door = %door, %e, "the camera's frames stopped");
                    break;
                }
                Err(_) => {
                    warn!(door = %door, after = ?opts.stall, "no frames from the camera");
                    break;
                }
            };
            backoff = Duration::from_secs(2);
            loop {
                match events.try_recv() {
                    Ok(HubEvent::GarageDoor { door: d, state }) if d == door => {
                        sensor = Some(state)
                    }
                    Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                    Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                }
            }
            if sensor.is_none() && started.elapsed() < opts.sensor_wait {
                continue;
            }
            let reading = detector.update(&frame, unix_now(), sensor);
            status.send_replace(VisionStatus {
                state: reading.state,
                travel: reading.travel,
                open_percent: reading.open_percent,
                offset: (reading.dx, reading.dy),
                seen: Some(Instant::now()),
            });
            publish(reading.state, &mut last);

            let disagree = matches!(
                (reading.state, sensor),
                (State::Closed, Some(Position::Open)) | (State::Open, Some(Position::Closed))
            );
            if !disagree {
                mismatch_since = None;
                warned = false;
            } else if let Some(since) = mismatch_since {
                if !warned && since.elapsed() >= opts.mismatch {
                    warn!(
                        door = %door,
                        camera = %reading.state,
                        sensor = ?sensor,
                        for_secs = opts.mismatch.as_secs(),
                        "the camera and the door's sensor disagree"
                    );
                    warned = true; // once, until they agree again
                }
            } else {
                mismatch_since = Some(Instant::now());
            }
        }
        status.send_modify(|s| {
            s.state = State::Unknown;
            s.open_percent = None;
        });
        publish(State::Unknown, &mut last);
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}
