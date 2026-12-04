//! Video encode settings: `configManager.cgi?action=getConfig&name=Encode`.
//!
//! The body is flat `table.Encode[ch].<Format>[i].<field>=value` lines.
//! `MainFormat[0]` is the main stream's normal profile (`[1]`/`[2]` are the
//! motion/alarm profiles, which we ignore); `ExtraFormat[0]` and `[1]` are
//! substreams 1 and 2, i.e. RTSP `subtype=1` and `subtype=2`.

use super::client::{DahuaClient, DahuaError};
use super::info::parse_kv;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamEncode {
    /// Zero-based, as in the config table (RTSP uses `channel=index+1`).
    pub channel_index: u32,
    /// RTSP `subtype`: 0 main, 1 and 2 substreams.
    pub subtype: u32,
    pub enabled: bool,
    pub compression: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<String>,
}

impl StreamEncode {
    /// H.265 often won't play in Android WebRTC, and transcoding on a Pi is
    /// too expensive, so streams we use must be H.264.
    pub fn is_h265(&self) -> bool {
        let c = self.compression.to_ascii_uppercase();
        c.starts_with("H.265") || c.starts_with("H265") || c == "HEVC"
    }

    pub fn name(&self) -> &'static str {
        match self.subtype {
            0 => "main",
            1 => "sub1",
            2 => "sub2",
            _ => "other",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EncodeConfig {
    pub streams: Vec<StreamEncode>,
    /// Zero-based channel indexes the device returned only an `ErrorId` for:
    /// on an NVR, an empty slot or a camera it can't currently reach.
    pub unavailable: Vec<u32>,
}

/// Channel indexes present in `table.<name>[i]...` keys, in order. A channel
/// may carry only `ErrorId` (real NVR: channels 4 and 6 do), so never stop at
/// the first one without streams.
fn channel_indexes<'a>(keys: impl Iterator<Item = &'a String>, table: &str) -> Vec<u32> {
    let prefix = format!("table.{table}[");
    let mut indexes: Vec<u32> = keys
        .filter_map(|k| k.strip_prefix(&prefix)?.split(']').next()?.parse().ok())
        .collect();
    indexes.sort_unstable();
    indexes.dedup();
    indexes
}

pub fn parse(body: &str) -> EncodeConfig {
    let kv = parse_kv(body);
    let mut config = EncodeConfig::default();
    for channel_index in channel_indexes(kv.keys(), "Encode") {
        let ch = format!("table.Encode[{channel_index}]");
        let before = config.streams.len();
        for (subtype, format) in [
            (0, "MainFormat[0]"),
            (1, "ExtraFormat[0]"),
            (2, "ExtraFormat[1]"),
        ] {
            let prefix = format!("{ch}.{format}");
            let get = |field: &str| kv.get(&format!("{prefix}.{field}")).cloned();
            let Some(compression) = get("Video.Compression") else {
                continue;
            };
            config.streams.push(StreamEncode {
                channel_index,
                subtype,
                // Main stream has no VideoEnable on some firmware; it's always on.
                enabled: get("VideoEnable").is_none_or(|v| v == "true"),
                compression,
                width: get("Video.Width").and_then(|v| v.parse().ok()),
                height: get("Video.Height").and_then(|v| v.parse().ok()),
                fps: get("Video.FPS"),
            });
        }
        if config.streams.len() == before {
            config.unavailable.push(channel_index);
        }
    }
    config
}

pub async fn fetch(client: &DahuaClient) -> Result<EncodeConfig, DahuaError> {
    let body = client
        .get_text("/cgi-bin/configManager.cgi?action=getConfig&name=Encode")
        .await?;
    Ok(parse(&body))
}
