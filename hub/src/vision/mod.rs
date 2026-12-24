//! The garage door's state from its camera: open, closed, opening or
//! closing, quicker and surer than the opener's one sensor.
//!
//! The method was chosen and tuned in `vision-lab/` (Python, on recorded
//! clips; see its README and FINDINGS.md) and ported here unchanged.
//! `cargo hub vision eval` scores this code on those clips, so a new clip
//! and a change to the method are checked the same way.
//!
//! Frames come from go2rtc's restream of the camera's substream through
//! ffmpeg ([`source`]); [`watch`] runs the [`Detector`] on them and
//! publishes the state. [`record`] keeps a clip of every move, to improve the
//! detector with.

pub mod align;
pub mod baseline;
pub mod eval;
pub mod frame;
pub mod mkv;
pub mod motion;
pub mod record;
pub mod signals;
pub mod source;
pub mod watch;

#[cfg(test)]
mod testing;

use std::path::PathBuf;

pub use motion::{Detector, Reading, State};

/// Where the door is in this camera's picture, in substream pixels
/// (352x288). Measured once per camera (see the vision lab's README).
#[derive(Debug, Clone, PartialEq)]
pub struct Framing {
    /// Column ranges `[x0, x1)` that see the door and nothing in front of
    /// it (clear of the opener's cord, the tracks and lens marks).
    pub strips: Vec<(usize, usize)>,
    /// Rows `[y0, y1)` the bottom edge travels: fully open to closed.
    pub edge_rows: (usize, usize),
    /// Rows `[y0, y1)` of door measured for panel shift.
    pub shift_rows: (usize, usize),
    /// An edge at or above this row is the door fully open.
    pub top: f64,
    /// An edge lost at or below this row was the door reaching the floor.
    pub bottom: f64,
    /// Rows of panel travel from closed to fully open.
    pub full_travel: f64,
}

/// The ffmpeg to run: the repo's `tools/ffmpeg.exe` on the laptop (as
/// go2rtc uses), otherwise the one on the PATH (the Pi's, from apt).
pub fn ffmpeg() -> PathBuf {
    let local = PathBuf::from("tools/ffmpeg.exe");
    if cfg!(windows) && local.exists() {
        local
    } else {
        PathBuf::from("ffmpeg")
    }
}
