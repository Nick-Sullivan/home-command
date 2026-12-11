//! Device health for the Pi's status page, served as `GET /api/status`.
//!
//! [`DeviceBoard`] listens on the event bus and remembers each device's
//! latest online/offline event and each camera's video loss, with since
//! when, so the page can say "offline since 14:02: timed out". Drivers stay
//! unaware of it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::broadcast::error::RecvError;

use crate::events::{EventBus, HubEvent};

/// The release tag the hub was built from (`HUB_VERSION` in CI), or `dev`.
pub const VERSION: &str = match option_env!("HUB_VERSION") {
    Some(v) => v,
    None => "dev",
};

/// Whether something is up, since when, and why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reachability {
    pub online: bool,
    /// Unix seconds of the event that set this.
    pub since: u64,
    /// Why it's offline, as the driver said.
    pub reason: Option<String>,
}

#[derive(Default)]
struct Board {
    devices: BTreeMap<String, Reachability>,
    /// Cameras the NVR reported video loss for (and its recovery).
    video: BTreeMap<String, Reachability>,
}

/// The latest reachability of every device and camera, from the event bus.
#[derive(Clone, Default)]
pub struct DeviceBoard {
    board: Arc<Mutex<Board>>,
}

impl DeviceBoard {
    /// Subscribes now (so no event published after this is missed) and keeps
    /// the board current in a background task.
    pub fn spawn(bus: &EventBus) -> Self {
        let board = Self::default();
        let mut events = bus.subscribe();
        let updater = board.clone();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(event) => updater.apply(&event, now()),
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
        });
        board
    }

    /// Records one event that happened at `at` (Unix seconds).
    pub fn apply(&self, event: &HubEvent, at: u64) {
        let mut board = self.board.lock().expect("board lock");
        let (map, name, online, reason) = match event {
            HubEvent::DeviceOnline { device } => (&mut board.devices, device, true, None),
            HubEvent::DeviceOffline { device, reason } => {
                (&mut board.devices, device, false, Some(reason.clone()))
            }
            HubEvent::CameraOnline { camera } => (&mut board.video, camera, true, None),
            HubEvent::CameraOffline { camera, reason } => {
                (&mut board.video, camera, false, Some(reason.clone()))
            }
            _ => return,
        };
        map.insert(
            name.clone(),
            Reachability {
                online,
                since: at,
                reason,
            },
        );
    }

    /// A device's latest state; `None` before its first online/offline event.
    pub fn device(&self, name: &str) -> Option<Reachability> {
        self.board
            .lock()
            .expect("board lock")
            .devices
            .get(name)
            .cloned()
    }

    /// Whether the NVR last reported this camera as having lost video.
    pub fn video_lost(&self, camera: &str) -> bool {
        self.board
            .lock()
            .expect("board lock")
            .video
            .get(camera)
            .is_some_and(|r| !r.online)
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn online(device: &str) -> HubEvent {
        HubEvent::DeviceOnline {
            device: device.into(),
        }
    }

    #[test]
    fn the_board_keeps_each_devices_latest_state() {
        let board = DeviceBoard::default();
        assert_eq!(board.device("nvr"), None);

        board.apply(&online("nvr"), 100);
        board.apply(&online("garage_door"), 101);
        board.apply(
            &HubEvent::DeviceOffline {
                device: "nvr".into(),
                reason: "timed out".into(),
            },
            200,
        );
        assert_eq!(
            board.device("nvr"),
            Some(Reachability {
                online: false,
                since: 200,
                reason: Some("timed out".into())
            })
        );
        assert!(board.device("garage_door").unwrap().online);

        board.apply(&online("nvr"), 300);
        assert_eq!(board.device("nvr").unwrap().since, 300);
        assert_eq!(board.device("nvr").unwrap().reason, None);
    }

    #[test]
    fn video_loss_comes_and_goes() {
        let board = DeviceBoard::default();
        assert!(!board.video_lost("garage"));
        board.apply(
            &HubEvent::CameraOffline {
                camera: "garage".into(),
                reason: "video loss".into(),
            },
            10,
        );
        assert!(board.video_lost("garage"));
        board.apply(
            &HubEvent::CameraOnline {
                camera: "garage".into(),
            },
            20,
        );
        assert!(!board.video_lost("garage"));
        // Other events change nothing.
        board.apply(
            &HubEvent::Light {
                light: "x".into(),
                on: true,
            },
            30,
        );
        assert_eq!(board.device("x"), None);
    }

    #[tokio::test]
    async fn spawn_follows_the_bus() {
        let bus = EventBus::new();
        let board = DeviceBoard::spawn(&bus);
        bus.publish(online("nvr"));
        for _ in 0..100 {
            if board.device("nvr").is_some() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the board never saw the event");
    }
}
