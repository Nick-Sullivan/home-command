//! The hub's internal event bus. Drivers publish [`HubEvent`]s; features
//! (logging now; API, alerts and automations later) subscribe.

use serde::Serialize;
use tokio::sync::broadcast;

use crate::dahua::events::DahuaEvent;
use crate::meross::Position;
use crate::vision::State as VisionState;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type")]
pub enum HubEvent {
    /// The hub can (again) talk to a device, e.g. the NVR.
    #[serde(rename = "device.online")]
    DeviceOnline { device: String },
    #[serde(rename = "device.offline")]
    DeviceOffline { device: String, reason: String },
    /// A camera behind a device lost or regained video (NVR `VideoLoss`).
    #[serde(rename = "camera.offline")]
    CameraOffline { camera: String, reason: String },
    #[serde(rename = "camera.online")]
    CameraOnline { camera: String },
    /// Any other camera event, passed through as-is.
    #[serde(rename = "camera.event")]
    CameraEvent {
        camera: String,
        code: String,
        action: String,
    },
    /// The garage door was seen open or closed (on change only).
    #[serde(rename = "garage_door.state")]
    GarageDoor { door: String, state: Position },
    /// The garage door as its camera sees it (on change only): open,
    /// closed, opening, closing, or unknown (blinded, or no frames).
    #[serde(rename = "garage_door.camera")]
    GarageDoorCamera { door: String, state: VisionState },
    /// A light was seen on or off (on change only, whoever switched it).
    #[serde(rename = "light.state")]
    Light { light: String, on: bool },
    /// What a vacuum is doing, as [`crate::roborock::Status::word`] says it
    /// (on change only).
    #[serde(rename = "vacuum.state")]
    Vacuum { vacuum: String, state: String },
}

impl HubEvent {
    /// Maps a raw Dahua event, naming the camera by its 1-based channel.
    /// Heartbeats map to nothing.
    pub fn from_dahua(camera_name: impl Fn(u32) -> String, event: DahuaEvent) -> Option<Self> {
        let DahuaEvent::Event {
            code,
            action,
            index,
            ..
        } = event
        else {
            return None;
        };
        // Dahua's index is zero-based; channels (as in RTSP) start at 1.
        let camera = camera_name(index + 1);
        // The NVR's own `VideoMotion` deliberately passes through as a plain
        // `camera.event`: NVR motion detection isn't relied on (it's off on
        // this NVR anyway).
        Some(match (code.as_str(), action.as_str()) {
            ("VideoLoss", "Start") => HubEvent::CameraOffline {
                camera,
                reason: "video loss".into(),
            },
            ("VideoLoss", "Stop") => HubEvent::CameraOnline { camera },
            _ => HubEvent::CameraEvent {
                camera,
                code,
                action,
            },
        })
    }
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<HubEvent>,
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self { tx }
    }

    pub fn publish(&self, event: HubEvent) {
        // No subscribers is fine; the event just goes nowhere.
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<HubEvent> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(code: &str, action: &str, index: u32) -> DahuaEvent {
        DahuaEvent::Event {
            code: code.into(),
            action: action.into(),
            index,
            data: None,
        }
    }

    fn name(channel: u32) -> String {
        match channel {
            1 => "garage".into(),
            n => format!("nvr-ch{n}"),
        }
    }

    #[test]
    fn camera_is_named_from_the_one_based_channel() {
        assert!(matches!(
            HubEvent::from_dahua(name, raw("VideoLoss", "Stop", 0)),
            Some(HubEvent::CameraOnline { camera }) if camera == "garage"
        ));
        assert!(matches!(
            HubEvent::from_dahua(name, raw("VideoLoss", "Stop", 3)),
            Some(HubEvent::CameraOnline { camera }) if camera == "nvr-ch4"
        ));
    }

    #[test]
    fn nvr_motion_is_just_a_camera_event() {
        assert_eq!(
            HubEvent::from_dahua(name, raw("VideoMotion", "Start", 0)),
            Some(HubEvent::CameraEvent {
                camera: "garage".into(),
                code: "VideoMotion".into(),
                action: "Start".into(),
            })
        );
    }

    #[test]
    fn video_loss_is_a_camera_going_offline_and_back() {
        assert!(matches!(
            HubEvent::from_dahua(name, raw("VideoLoss", "Start", 0)),
            Some(HubEvent::CameraOffline { camera, .. }) if camera == "garage"
        ));
        assert_eq!(
            HubEvent::from_dahua(name, raw("VideoLoss", "Stop", 0)),
            Some(HubEvent::CameraOnline {
                camera: "garage".into()
            })
        );
    }

    #[test]
    fn heartbeat_maps_to_nothing_and_others_pass_through() {
        assert_eq!(HubEvent::from_dahua(name, DahuaEvent::Heartbeat), None);
        assert!(matches!(
            HubEvent::from_dahua(name, raw("CrossLineDetection", "Pulse", 0)),
            Some(HubEvent::CameraEvent { .. })
        ));
    }

    #[test]
    fn serialises_with_dotted_type() {
        let json = serde_json::to_string(&HubEvent::DeviceOnline {
            device: "nvr".into(),
        })
        .unwrap();
        assert_eq!(json, r#"{"type":"device.online","device":"nvr"}"#);
    }
}
