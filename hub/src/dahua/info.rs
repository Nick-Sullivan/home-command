//! Device identity: `magicBox.cgi`.

use std::collections::BTreeMap;

use super::client::{DahuaClient, DahuaError};

/// Parses Dahua's plain `key=value` per-line response bodies.
pub fn parse_kv(body: &str) -> BTreeMap<String, String> {
    body.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub device_type: Option<String>,
    pub serial: Option<String>,
    pub software_version: Option<String>,
}

impl DeviceInfo {
    pub fn from_bodies(system_info: &str, software_version: &str) -> Self {
        let sys = parse_kv(system_info);
        let sw = parse_kv(software_version);
        Self {
            device_type: sys.get("deviceType").cloned(),
            serial: sys.get("serialNumber").cloned(),
            software_version: sw.get("version").cloned(),
        }
    }
}

pub async fn fetch(client: &DahuaClient) -> Result<DeviceInfo, DahuaError> {
    let sys = client
        .get_text("/cgi-bin/magicBox.cgi?action=getSystemInfo")
        .await?;
    let sw = client
        .get_text("/cgi-bin/magicBox.cgi?action=getSoftwareVersion")
        .await?;
    Ok(DeviceInfo::from_bodies(&sys, &sw))
}
