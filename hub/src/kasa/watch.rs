//! Polls a plug for as long as the hub runs: publishes on/off when it
//! changes (including from the Kasa app or the plug's own schedule), and
//! online/offline once per change. The plug never pushes, so polling is all
//! there is.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tracing::{debug, warn};

use super::client::KasaClient;
use super::plug;
use crate::events::{EventBus, HubEvent};

#[derive(Debug, Clone)]
pub struct WatchOptions {
    pub poll_every: Duration,
    /// Consecutive failed polls before the plug counts as offline.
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

/// The light as last seen, for the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LightStatus {
    pub online: bool,
    /// `None` until the first successful read.
    pub on: Option<bool>,
}

/// Runs until the task is dropped.
pub async fn watch(
    name: String,
    client: Arc<KasaClient>,
    bus: EventBus,
    status: Arc<watch::Sender<LightStatus>>,
    opts: WatchOptions,
) {
    let mut online: Option<bool> = None;
    let mut last: Option<bool> = None;
    let mut failed = 0;
    let mut tick = tokio::time::interval(opts.poll_every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        match plug::sysinfo(&client).await {
            Ok(info) => {
                failed = 0;
                if online != Some(true) {
                    online = Some(true);
                    bus.publish(HubEvent::DeviceOnline {
                        device: name.clone(),
                    });
                }
                // Compared with this watcher's own last reading, not `status`
                // (which the API also updates), so switches from the app are
                // published too.
                if last != Some(info.on) {
                    last = Some(info.on);
                    bus.publish(HubEvent::Light {
                        light: name.clone(),
                        on: info.on,
                    });
                }
                status.send_modify(|s| s.on = Some(info.on));
            }
            Err(e) => {
                failed += 1;
                debug!(light = %name, %e, failed, "poll failed");
                if failed >= opts.failures && online != Some(false) {
                    online = Some(false);
                    warn!(light = %name, %e, "plug not responding");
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
