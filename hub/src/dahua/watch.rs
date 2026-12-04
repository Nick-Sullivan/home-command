//! Keeps a device's event stream attached for as long as the hub runs:
//! publishes its events, notices when the device stops responding, and
//! reconnects with backoff. Online/offline transitions are published once per
//! change.
//!
//! Liveness is checked with a separate cheap request, not by stream silence:
//! the real NVR (firmware 3.203, 2017) ignores `heartbeat=` and sends nothing
//! at all while no events happen.

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header;
use tracing::{debug, warn};

use super::client::DahuaClient;
use super::events::{StreamParser, attach_path, boundary_from_content_type, parse_part};
use crate::config::DahuaDevice;
use crate::events::{EventBus, HubEvent};

/// Cheap request used to check the device is alive.
pub const PROBE_PATH: &str = "/cgi-bin/global.cgi?action=getCurrentTime";

#[derive(Debug, Clone)]
pub struct WatchOptions {
    /// Heartbeat interval requested from the device (newer firmware honours it).
    pub heartbeat: Duration,
    /// How often to probe the device while attached.
    pub probe_every: Duration,
    /// Consecutive failed probes before the device counts as offline.
    pub probe_failures: u32,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            heartbeat: Duration::from_secs(5),
            probe_every: Duration::from_secs(30),
            probe_failures: 2,
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
        }
    }
}

/// Runs until the task is dropped.
pub async fn watch(device: DahuaDevice, client: DahuaClient, bus: EventBus, opts: WatchOptions) {
    let mut watcher = Watcher {
        device,
        client,
        bus,
        opts,
        online: None,
    };
    let mut backoff = watcher.opts.backoff_min;
    loop {
        let (connected, reason) = watcher.session().await;
        if connected {
            backoff = watcher.opts.backoff_min;
        }
        if watcher.online != Some(false) {
            watcher.online = Some(false);
            watcher.bus.publish(HubEvent::DeviceOffline {
                device: watcher.device.name.clone(),
                reason: reason.clone(),
            });
        }
        warn!(device = %watcher.device.name, %reason, retry_in = ?backoff, "event stream down");
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(watcher.opts.backoff_max);
    }
}

struct Watcher {
    device: DahuaDevice,
    client: DahuaClient,
    bus: EventBus,
    opts: WatchOptions,
    online: Option<bool>,
}

impl Watcher {
    /// One attach. Returns whether it connected, and why it ended.
    async fn session(&mut self) -> (bool, String) {
        let path = attach_path(self.opts.heartbeat.as_secs().max(1));
        let resp = match self.client.get_stream(&path).await {
            Ok(r) => r,
            Err(e) => return (false, e.to_string()),
        };
        let boundary = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(boundary_from_content_type)
            .unwrap_or_else(|| "myboundary".into());

        if self.online != Some(true) {
            self.online = Some(true);
            self.bus.publish(HubEvent::DeviceOnline {
                device: self.device.name.clone(),
            });
        }

        let mut parser = StreamParser::new(&boundary);
        let mut body = resp.bytes_stream();
        let mut probe = tokio::time::interval(self.opts.probe_every);
        probe.tick().await; // the first tick is immediate; we just connected
        let mut failed_probes = 0;
        loop {
            let chunk = tokio::select! {
                chunk = body.next() => chunk,
                _ = probe.tick() => {
                    match self.client.get_text(PROBE_PATH).await {
                        Ok(_) => failed_probes = 0,
                        Err(e) => {
                            failed_probes += 1;
                            debug!(device = %self.device.name, %e, failed_probes, "probe failed");
                            if failed_probes >= self.opts.probe_failures {
                                return (true, format!("not responding: {e}"));
                            }
                        }
                    }
                    continue;
                }
            };
            let chunk = match chunk {
                None => return (true, "device closed the stream".into()),
                Some(Err(e)) => return (true, e.to_string()),
                Some(Ok(chunk)) => chunk,
            };
            for part in parser.push(&chunk) {
                for event in parse_part(&part) {
                    debug!(device = %self.device.name, ?event, "dahua event");
                    if let Some(e) = HubEvent::from_dahua(|ch| self.device.camera_name(ch), event) {
                        self.bus.publish(e);
                    }
                }
            }
        }
    }
}
