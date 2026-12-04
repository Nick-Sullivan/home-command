//! Polls the opener for as long as the hub runs: publishes the door's
//! position when it changes, and online/offline once per change. Plain HTTP
//! has no push, so polling is all there is.

use std::time::Duration;

use tokio::sync::watch;
use tracing::{debug, warn};

use super::client::MerossClient;
use super::door::{self, Position};
use crate::events::{EventBus, HubEvent};

#[derive(Debug, Clone)]
pub struct WatchOptions {
    pub poll_every: Duration,
    /// Consecutive failed polls before the door counts as offline.
    pub failures: u32,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            poll_every: Duration::from_secs(5),
            failures: 3,
        }
    }
}

/// The door as last seen, for the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DoorStatus {
    pub online: bool,
    /// `None` until the first successful read.
    pub position: Option<Position>,
}

/// Runs until the task is dropped.
pub async fn watch(
    name: String,
    channel: u32,
    client: std::sync::Arc<MerossClient>,
    bus: EventBus,
    status: std::sync::Arc<watch::Sender<DoorStatus>>,
    opts: WatchOptions,
) {
    let mut online: Option<bool> = None;
    let mut position: Option<Position> = None;
    let mut failed = 0;
    let mut tick = tokio::time::interval(opts.poll_every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        match door::state(&client, channel).await {
            Ok(state) => {
                failed = 0;
                if online != Some(true) {
                    online = Some(true);
                    bus.publish(HubEvent::DeviceOnline {
                        device: name.clone(),
                    });
                }
                if position != Some(state.position) {
                    position = Some(state.position);
                    bus.publish(HubEvent::GarageDoor {
                        door: name.clone(),
                        state: state.position,
                    });
                }
            }
            Err(e) => {
                failed += 1;
                debug!(door = %name, %e, failed, "poll failed");
                if failed >= opts.failures && online != Some(false) {
                    online = Some(false);
                    warn!(door = %name, %e, "garage door not responding");
                    bus.publish(HubEvent::DeviceOffline {
                        device: name.clone(),
                        reason: e.to_string(),
                    });
                }
            }
        }
        status.send_replace(DoorStatus {
            online: online == Some(true),
            position,
        });
    }
}
