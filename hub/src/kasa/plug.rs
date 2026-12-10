//! A Kasa smart plug with one relay (e.g. the HS110): reading its state and
//! switching it.

use serde_json::{Value, json};

use super::client::{KasaClient, KasaError};

/// What `system.get_sysinfo` says about the plug.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SysInfo {
    pub model: Option<String>,
    pub hardware: Option<String>,
    pub firmware: Option<String>,
    /// The name set in the Kasa app.
    pub alias: Option<String>,
    pub on: bool,
}

/// Parses the `get_sysinfo` part of a reply.
pub fn parse_sysinfo(info: &Value) -> Result<SysInfo, KasaError> {
    let s = |k: &str| info[k].as_str().map(str::to_string);
    let on = match info["relay_state"].as_u64() {
        Some(0) => false,
        Some(_) => true,
        // Power strips (KP303, KP400) report per-outlet `children` instead.
        None if info["children"].is_array() => {
            return Err(KasaError::Reply(
                "plugs with several outlets aren't supported yet".into(),
            ));
        }
        None => return Err(KasaError::Reply("no relay_state in sysinfo".into())),
    };
    Ok(SysInfo {
        model: s("model"),
        hardware: s("hw_ver"),
        firmware: s("sw_ver"),
        alias: s("alias"),
        on,
    })
}

pub async fn sysinfo(client: &KasaClient) -> Result<SysInfo, KasaError> {
    parse_sysinfo(&client.call("system", "get_sysinfo", json!({})).await?)
}

/// Switches the relay, then reads it back. Returns an error if the plug
/// acknowledged but didn't switch.
pub async fn set(client: &KasaClient, on: bool) -> Result<SysInfo, KasaError> {
    client
        .call(
            "system",
            "set_relay_state",
            json!({ "state": u8::from(on) }),
        )
        .await?;
    let info = sysinfo(client).await?;
    if info.on != on {
        return Err(KasaError::Reply(format!(
            "acknowledged but still {}",
            if info.on { "on" } else { "off" }
        )));
    }
    Ok(info)
}
