//! The garage door: reading its state from the opener's replies, and opening
//! or closing it.
//!
//! The MSG100 only knows "closed" (the sensor at the bottom sees the door)
//! or "open" (anything else, including moving). Each command just pulses
//! the door's own opener, so a second pulse while the door moves stops or
//! reverses it. That's why [`operate`] never resends: it polls until the
//! door gets there or the travel time runs out, then reports.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::client::{MerossClient, MerossError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    Open,
    Closed,
}

impl std::fmt::Display for Position {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Position::Open => "open",
            Position::Closed => "closed",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoorState {
    pub channel: u32,
    pub position: Position,
    /// When it last changed, in Unix seconds (the device's `lmTime`).
    pub changed_at: u64,
}

/// What `Appliance.System.All` says about the opener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemInfo {
    pub model: Option<String>,
    pub hardware: Option<String>,
    pub firmware: Option<String>,
    pub uuid: Option<String>,
    pub doors: Vec<DoorState>,
}

/// One `{"channel":0,"open":0,"lmTime":...}` entry.
fn door(v: &Value) -> Option<DoorState> {
    Some(DoorState {
        channel: u32::try_from(v["channel"].as_u64()?).ok()?,
        position: match v["open"].as_u64()? {
            0 => Position::Closed,
            _ => Position::Open,
        },
        changed_at: v["lmTime"].as_u64().unwrap_or_default(),
    })
}

/// A single door object or an array of them (multi-door openers).
fn doors(v: &Value) -> Vec<DoorState> {
    match v {
        Value::Array(items) => items.iter().filter_map(door).collect(),
        other => door(other).into_iter().collect(),
    }
}

/// Parses the payload of an `Appliance.System.All` GETACK.
pub fn parse_system_all(payload: &Value) -> SystemInfo {
    let all = &payload["all"];
    let s = |v: &Value| v.as_str().map(str::to_string);
    SystemInfo {
        model: s(&all["system"]["hardware"]["type"]),
        hardware: s(&all["system"]["hardware"]["version"]),
        firmware: s(&all["system"]["firmware"]["version"]),
        uuid: s(&all["system"]["hardware"]["uuid"]),
        doors: doors(&all["digest"]["garageDoor"]),
    }
}

/// Parses the payload of an `Appliance.GarageDoor.State` GETACK or SETACK.
pub fn parse_state(payload: &Value) -> Vec<DoorState> {
    doors(&payload["state"])
}

/// How long the door takes to open and to close, from
/// `Appliance.GarageDoor.Config` (`doorOpenDuration`/`doorCloseDuration`, ms).
pub fn parse_travel(payload: &Value) -> Option<(Duration, Duration)> {
    let c = &payload["config"];
    Some((
        Duration::from_millis(c["doorOpenDuration"].as_u64()?),
        Duration::from_millis(c["doorCloseDuration"].as_u64()?),
    ))
}

pub async fn system_all(client: &MerossClient) -> Result<SystemInfo, MerossError> {
    let payload = client
        .request("Appliance.System.All", "GET", json!({}))
        .await?;
    Ok(parse_system_all(&payload))
}

/// The state of one channel.
pub async fn state(client: &MerossClient, channel: u32) -> Result<DoorState, MerossError> {
    let info = system_all(client).await?;
    info.doors
        .into_iter()
        .find(|d| d.channel == channel)
        .ok_or_else(|| MerossError::Reply(format!("no garage door on channel {channel}")))
}

#[derive(Debug, Clone)]
pub struct OperateOptions {
    pub poll_every: Duration,
    /// Added to the door's own travel time before giving up.
    pub margin: Duration,
    /// Travel time to assume if the device doesn't say.
    pub default_travel: Duration,
}

impl Default for OperateOptions {
    fn default() -> Self {
        Self {
            poll_every: Duration::from_secs(2),
            margin: Duration::from_secs(15),
            default_travel: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OperateError {
    #[error("still {position} after {after:?}; not sending again")]
    TimedOut { position: Position, after: Duration },
    #[error(transparent)]
    Device(#[from] MerossError),
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It was already there; nothing was sent.
    AlreadyThere(DoorState),
    /// One command was sent and the door got there.
    Moved(DoorState),
}

impl Outcome {
    pub fn state(&self) -> &DoorState {
        match self {
            Outcome::AlreadyThere(s) | Outcome::Moved(s) => s,
        }
    }
}

/// A command that was sent, for [`wait`].
#[derive(Debug, Clone)]
pub struct Sent {
    /// Where the door was before.
    from: Position,
    at: tokio::time::Instant,
    /// How long to give it.
    limit: Duration,
}

/// What [`begin`] did.
#[derive(Debug, Clone)]
pub enum Begun {
    /// It was already there; nothing was sent.
    AlreadyThere(DoorState),
    /// One command was sent, and the opener confirmed it.
    Sent(Sent),
}

/// Opens or closes the door with **one** command, then polls until it gets
/// there. Never sends a second command: on timeout it returns
/// [`OperateError::TimedOut`] and the caller decides what to do.
pub async fn operate(
    client: &MerossClient,
    channel: u32,
    target: Position,
    opts: &OperateOptions,
) -> Result<Outcome, OperateError> {
    match begin(client, channel, target, opts).await? {
        Begun::AlreadyThere(state) => Ok(Outcome::AlreadyThere(state)),
        Begun::Sent(sent) => wait(client, channel, target, opts, sent)
            .await
            .map(Outcome::Moved),
    }
}

/// The first half of [`operate`]: sends the one command, unless the door is
/// already there.
pub async fn begin(
    client: &MerossClient,
    channel: u32,
    target: Position,
    opts: &OperateOptions,
) -> Result<Begun, OperateError> {
    let info = system_all(client).await?;
    let current = info
        .doors
        .iter()
        .find(|d| d.channel == channel)
        .cloned()
        .ok_or_else(|| MerossError::Reply(format!("no garage door on channel {channel}")))?;
    if current.position == target {
        return Ok(Begun::AlreadyThere(current));
    }

    let travel = match client
        .request("Appliance.GarageDoor.Config", "GET", json!({}))
        .await
    {
        Ok(payload) => parse_travel(&payload).map(|(open, close)| match target {
            Position::Open => open,
            Position::Closed => close,
        }),
        Err(_) => None,
    }
    .unwrap_or(opts.default_travel);

    let mut state = json!({
        "channel": channel,
        "open": u8::from(target == Position::Open),
    });
    if let Some(uuid) = &info.uuid {
        state["uuid"] = json!(uuid);
    }
    client
        .request(
            "Appliance.GarageDoor.State",
            "SET",
            json!({ "state": state }),
        )
        .await?;

    Ok(Begun::Sent(Sent {
        from: current.position,
        at: tokio::time::Instant::now(),
        limit: travel + opts.margin,
    }))
}

/// The second half of [`operate`]: polls until the door gets there. Sends
/// nothing.
pub async fn wait(
    client: &MerossClient,
    channel: u32,
    target: Position,
    opts: &OperateOptions,
    sent: Sent,
) -> Result<DoorState, OperateError> {
    let limit = sent.limit;
    let mut last = sent.from;
    loop {
        tokio::time::sleep(opts.poll_every).await;
        // A failed poll isn't a failed command; keep polling until the limit.
        if let Ok(now) = self::state(client, channel).await {
            if now.position == target {
                return Ok(now);
            }
            last = now.position;
        }
        if sent.at.elapsed() >= limit {
            return Err(OperateError::TimedOut {
                position: last,
                after: limit,
            });
        }
    }
}
