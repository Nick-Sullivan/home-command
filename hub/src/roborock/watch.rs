//! Reads a vacuum for as long as the hub runs: publishes what it's doing
//! when that changes, and online/offline once per change. The vacuum pushed
//! nothing over a whole clean, so polling is all there is.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tracing::{debug, warn};

use super::client::RoborockClient;
use super::status::Status;
use crate::events::{EventBus, HubEvent};

#[derive(Debug, Clone)]
pub struct WatchOptions {
    pub poll_every: Duration,
    /// Consecutive failed polls before the vacuum counts as offline.
    pub failures: u32,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            poll_every: Duration::from_secs(10),
            failures: 3,
        }
    }
}

/// The vacuum as last seen, for the API.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VacuumStatus {
    pub online: bool,
    /// `None` until the first successful read.
    pub last: Option<Status>,
}

/// Runs until the task is dropped.
pub async fn watch(
    name: String,
    client: RoborockClient,
    bus: EventBus,
    status: Arc<watch::Sender<VacuumStatus>>,
    opts: WatchOptions,
) {
    let mut online: Option<bool> = None;
    let mut last: Option<String> = None;
    let mut failed = 0;
    let mut tick = tokio::time::interval(opts.poll_every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        match client.status().await {
            Ok(read) => {
                failed = 0;
                if online != Some(true) {
                    online = Some(true);
                    bus.publish(HubEvent::DeviceOnline {
                        device: name.clone(),
                    });
                }
                let state = read.word();
                if last.as_ref() != Some(&state) {
                    last = Some(state.clone());
                    bus.publish(HubEvent::Vacuum {
                        vacuum: name.clone(),
                        state,
                    });
                }
                status.send_modify(|s| s.last = Some(read));
            }
            Err(e) => {
                failed += 1;
                debug!(vacuum = %name, %e, failed, "poll failed");
                if failed >= opts.failures && online != Some(false) {
                    online = Some(false);
                    warn!(vacuum = %name, %e, "vacuum not responding");
                    bus.publish(HubEvent::DeviceOffline {
                        device: name.clone(),
                        reason: e.to_string(),
                    });
                }
            }
        }
        status.send_modify(|s| s.online = online == Some(true));
    }
}
