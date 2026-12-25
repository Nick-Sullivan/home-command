//! What a Roborock's `get_status` says.

use std::fmt;

use serde_json::Value;

use super::client::RoborockError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The vacuum's own code; see [`state_name`].
    pub state: i64,
    /// Percent.
    pub battery: i64,
    /// 0 is none.
    pub error: i64,
    /// 0 is none.
    pub dock_error: i64,
    /// A clean is under way. False once it heads back to the dock.
    pub cleaning: bool,
    /// Percent of this clean done. Goes back to 0 when the clean ends, and
    /// may never reach 100 (the recorded one ended at 93).
    pub progress: Option<i64>,
    /// This clean's seconds so far, or the last one's total.
    pub clean_seconds: Option<i64>,
    /// This clean's area so far in mm², or the last one's total.
    pub clean_area: Option<i64>,
}

/// Parses the `result` of a `get_status` answer.
pub fn parse_status(result: &Value) -> Result<Status, RoborockError> {
    let status = &result[0];
    let need = |k: &str| {
        status[k]
            .as_i64()
            .ok_or_else(|| RoborockError::Reply(format!("no {k} in the status")))
    };
    Ok(Status {
        state: need("state")?,
        battery: need("battery")?,
        error: need("error_code")?,
        // Not every model has a dock that reports errors.
        dock_error: status["dock_error_status"].as_i64().unwrap_or(0),
        cleaning: need("in_cleaning")? != 0,
        progress: status["clean_percent"].as_i64(),
        clean_seconds: status["clean_time"].as_i64(),
        clean_area: status["clean_area"].as_i64(),
    })
}

/// States the real vacuum has reported, and what it was doing.
fn seen_state(code: i64) -> Option<&'static str> {
    Some(match code {
        6 => "returning to the dock",
        8 => "charging",
        18 => "cleaning",
        22 => "emptying the bin",
        _ => return None,
    })
}

/// The more likely of python-roborock's other states. **Not yet seen from the real
/// vacuum**, so they're shown with their number.
fn unseen_state(code: i64) -> Option<&'static str> {
    Some(match code {
        1 => "starting",
        2 => "charger disconnected",
        3 => "idle",
        4 => "remote control",
        5 => "cleaning",
        7 => "manual mode",
        9 => "charging problem",
        10 => "paused",
        11 => "spot cleaning",
        12 => "error",
        13 => "shutting down",
        14 => "updating",
        15 => "docking",
        16 => "going to a spot",
        17 => "cleaning a zone",
        23 | 25 => "washing the mop",
        26 => "going to wash the mop",
        29 => "mapping",
        100 => "fully charged",
        101 => "offline",
        103 => "locked",
        _ => return None,
    })
}

pub fn state_name(code: i64) -> String {
    match (seen_state(code), unseen_state(code)) {
        (Some(name), _) => name.into(),
        (None, Some(name)) => format!("{name} (state {code})"),
        (None, None) => format!("state {code}"),
    }
}

impl Status {
    /// What it's doing as one word for the API and events: `docked`,
    /// `cleaning`, `washing_the_mop`, or `state_77` for an unknown one. The
    /// app shows it as it is, so a new one needs no change there.
    pub fn word(&self) -> String {
        match self.state {
            6 => "returning".into(),
            // It keeps saying "charging" on the dock when full.
            8 if self.battery >= 100 => "docked".into(),
            22 => "emptying_bin".into(),
            code => match seen_state(code).or(unseen_state(code)) {
                Some(name) => name.replace(' ', "_"),
                None => format!("state_{code}"),
            },
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // It keeps saying "charging" on the dock when full.
        if self.state == 8 && self.battery >= 100 {
            write!(f, "docked")?;
        } else {
            write!(f, "{}", state_name(self.state))?;
        }
        write!(f, ", battery {}%", self.battery)?;
        if let (true, Some(done)) = (self.cleaning, self.progress) {
            write!(f, ", {done}% done")?;
        }
        if self.error != 0 {
            write!(f, ", error {}", self.error)?;
        }
        if self.dock_error != 0 {
            write!(f, ", dock error {}", self.dock_error)?;
        }
        Ok(())
    }
}
