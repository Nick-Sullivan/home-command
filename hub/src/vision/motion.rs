//! The door's state from its frames: the vision lab's `motion` method
//! (`MotionStates` in `evaluate.py`, with the guard and alignment it
//! inherits from `RobustStates`), plus two things the lab's version doesn't
//! have: the way back from a false opening, and the percentage from the
//! bottom edge. `cargo vision-eval` checks it on the recorded clips.
//!
//! - **Moves come from panel shift:** how far the door's pattern moved over
//!   the last half second starts and reverses moves. Added up, it gives the
//!   travel since the door was last closed. A move ends once the door has
//!   been still for [`STILL_FOR`]. Only a pattern that still matches can
//!   start one ([`MATCH`]): lights going off change it without moving it. Nor
//!   can a picture too dark to see the door in ([`DARK`]).
//! - **The bottom edge** catches a close starting from fully open (only a
//!   sliver of door is in view then, so panel shift is slow), keeps that
//!   close going while panel shift is weak near the top, and says whether an
//!   open that stopped is fully open. Followed down to the floor until its
//!   light goes out, it says a close has landed ([`LANDED`]).
//! - **Meross** saying closed resets the travel and ends a close. If it keeps
//!   saying closed for [`BELIEVE_CLOSED`] while the state says otherwise, and
//!   the door looks as it did when it was last closed, it's closed: the
//!   opening was a false one. The look is what keeps a sensor stuck on closed
//!   from hiding an open door.
//! - **How far open** follows the bottom edge while it's in view and close to
//!   where the panels' movement puts the door, and that movement otherwise.
//! - **Guard:** a blown-out frame, or one unlike the scene half a second
//!   earlier (a hand over the lens, a light switched on), is skipped, and the
//!   state holds; after [`BLIND_UNKNOWN`] of them it's unknown.
//! - **Alignment:** while the door is at rest, the frame is compared with a
//!   reference of that resting state; a camera offset that holds for
//!   [`HOLD`] is adopted, and every frame is shifted back by it first.

use std::collections::VecDeque;

use serde::Serialize;

use super::Framing;
use super::align::{self, Align};
use super::frame::{self, Gray};
use super::signals::{EdgeTracker, correlation, door_brightness, panel_shift, shift_profile};
use crate::meross::Position;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Closed,
    Opening,
    Open,
    Closing,
    /// Blinded for too long, or not started yet.
    Unknown,
}

impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            State::Closed => "closed",
            State::Opening => "opening",
            State::Open => "open",
            State::Closing => "closing",
            State::Unknown => "unknown",
        })
    }
}

// The guard.
/// Seconds back a frame is compared with, to spot a sudden scene change.
const DISTURB_LAG: f64 = 0.5;
/// Thumbnail similarity under this is a disturbed frame. Every other
/// moment in the clips scores 0.77+ (a daytime close going dark, 0.33+).
const DISTURBED: f32 = 0.2;
/// Seconds of skipped frames before the state is unknown.
const BLIND_UNKNOWN: f64 = 3.0;

// Alignment.
const ALIGN_EVERY: f64 = 0.5;
const ALIGN_MIN_RESPONSE: f64 = 0.2;
/// Offsets closer than this (px) are the same offset.
const SAME: f64 = 1.5;
/// Seconds a new offset must hold before it's adopted (a person walking
/// past can't move it).
const HOLD: f64 = 1.0;

// Motion.
/// Seconds over which panel shift is measured.
const SHIFT_LAG: f64 = 0.5;
/// Rows per SHIFT_LAG, frames in a row, to start a move.
const START: f64 = 0.5;
const START_FRAMES: i32 = 2;
/// How well the door's pattern must match where it was SHIFT_LAG earlier for
/// a frame to help start a move. When the garage lights go off, the best match
/// is still some rows away, but a poor one: 0.40 at most on the clips, where no
/// real move starts any later for this.
const MATCH: f64 = 0.5;
/// A door dimmer than this (0–255) can't start a move. Just after the garage
/// lights go off the picture is all but black, and what's left of it drifts as
/// the camera adjusts: false shifts on the clips come at 0.8 or less, real
/// openings start at 47 or more.
const DARK: f64 = 3.0;
/// Rows per SHIFT_LAG, frames in a row, to reverse a move.
const REVERSE: f64 = 1.0;
const REVERSE_FRAMES: i32 = 5;
/// Rows per SHIFT_LAG below which the door counts as still...
const STILL: f64 = 0.3;
/// ...for this many seconds before a move ends.
const STILL_FOR: f64 = 1.5;
/// A close ending within this many rows of travel is closed.
const CLOSED_TRAVEL: f64 = 15.0;
/// A close is down if its edge was last seen within this many percent of the
/// floor and then went out. Against daylight the door is near black down there,
/// so its travel can come up 25 rows short or more.
const LANDED: f64 = 5.0;
/// An edge this many rows above the lowest one seen during a close is a seam,
/// picked up after the light went out: the door's own edge can't go back up.
const SEAM_ABOVE: f64 = 6.0;
/// Share of the full travel an open must make to count as fully open.
const FULLY: f64 = 0.5;
/// Rows per SHIFT_LAG for a tracked edge to count as moving.
const EDGE_MOVE: f64 = 1.0;
/// Rows an edge near the top must come down to start a close.
const RISE: f64 = 2.0;

// A false opening.
/// Seconds the sensor must say closed, with the door looking closed, to
/// overrule the state. A real opening shows on the sensor within its 5 s poll.
const BELIEVE_CLOSED: f64 = 8.0;
/// How well the door's pattern must match the closed door's. On the clips a
/// door over 5% open never passes 0.4; a closed one is mostly over 0.8.
const LOOKS_CLOSED: f64 = 0.6;
/// A closed door's pattern is only learnt from a steady picture: one that
/// matches the picture SHIFT_LAG earlier this well.
const STEADY: f64 = 0.9;

/// The edge is believed about how far open the door is only within this many
/// points of where the panels' movement puts it: further off, it's a seam or
/// something outside.
const EDGE_NEAR: f64 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rest {
    Closed,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Move {
    Opening,
    Closing,
}

/// What [`Detector::update`] reports for a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub state: State,
    /// Rows the door has travelled up from closed (about 0 to
    /// `full_travel`; it undercounts by up to a third).
    pub travel: f64,
    /// Roughly how far open the door is: 0 closed, 100 fully open, and 1–99
    /// in between, from the bottom edge where it can be seen. `None` while
    /// unknown.
    pub open_percent: Option<u8>,
    /// The camera's offset being undone, in pixels.
    pub dx: f64,
    pub dy: f64,
}

pub struct Detector {
    framing: Framing,
    align: Align,
    // The guard.
    thumbs: VecDeque<(f64, Vec<f32>)>,
    blind_since: Option<f64>,
    skipped: u32,
    // Alignment.
    refs: [Option<(Vec<f32>, f64, f64)>; 2],
    dx: f64,
    dy: f64,
    candidate: Option<(f64, f64, f64)>,
    last_align: f64,
    // Motion.
    /// Time, the door's pattern and its brightness.
    past: VecDeque<(f64, Vec<f64>, f64)>,
    tracker: EdgeTracker,
    edge_past: VecDeque<(f64, Option<f64>)>,
    rest: Option<Rest>,
    fully: bool,
    moving: Option<Move>,
    travel: f64,
    run: i32,
    still_since: Option<f64>,
    prev_t: Option<f64>,
    top_edge: Option<f64>,
    /// The lowest row the edge was clearly seen at during this move.
    lowest_edge: Option<f64>,
    state: State,
    // For the percentage only; the state never reads these.
    /// Travel counts from closed, so it means nothing until the door has
    /// been closed (a hub started with the door open doesn't know).
    travel_known: bool,
    /// What travel added up to at the last full open: a better scale than
    /// `full_travel`, which travel undercounts.
    full_open_travel: Option<f64>,
    /// How far open, in percent.
    open: f64,
    /// When the current move started, and the percentage then.
    began: (f64, f64),
    /// The edge's row when the door is fully open, once seen.
    top_row: Option<f64>,
    // For a false opening.
    /// The door's pattern when it was last closed.
    closed_look: Option<Vec<f64>>,
    /// Since when the sensor and the door's look have both said closed while
    /// the state says otherwise.
    closed_since: Option<f64>,
}

impl Detector {
    pub fn new(framing: Framing) -> Self {
        Self {
            framing,
            align: Align::new(),
            thumbs: VecDeque::new(),
            blind_since: None,
            skipped: 0,
            refs: [None, None],
            dx: 0.0,
            dy: 0.0,
            candidate: None,
            last_align: f64::NEG_INFINITY,
            past: VecDeque::new(),
            tracker: EdgeTracker::default(),
            edge_past: VecDeque::new(),
            rest: None,
            fully: false,
            moving: None,
            travel: 0.0,
            run: 0,
            still_since: None,
            prev_t: None,
            top_edge: None,
            lowest_edge: None,
            state: State::Closed,
            travel_known: false,
            full_open_travel: None,
            open: 0.0,
            began: (0.0, 0.0),
            top_row: None,
            closed_look: None,
            closed_since: None,
        }
    }

    fn reading(&self, state: State) -> Reading {
        Reading {
            state,
            travel: self.travel,
            open_percent: self.open_percent(state),
            dx: self.dx,
            dy: self.dy,
        }
    }

    /// The ends are known for sure; partway is never shown as an end, and
    /// only once the door has been closed (or fully open) to count from.
    fn open_percent(&self, state: State) -> Option<u8> {
        match state {
            State::Unknown => None,
            State::Closed => Some(0),
            State::Open if self.fully => Some(100),
            _ if !self.travel_known => None,
            _ => Some(self.open.round().clamp(1.0, 99.0) as u8),
        }
    }

    /// One frame, taken at `t` seconds (any fixed origin), with what the
    /// opener's own sensor last said, if anything.
    pub fn update(&mut self, gray: &Gray, t: f64, sensor: Option<Position>) -> Reading {
        let th = align::thumbnail(gray);
        self.thumbs.push_back((t, th));
        while self
            .thumbs
            .front()
            .is_some_and(|(t0, _)| *t0 < t - DISTURB_LAG)
        {
            self.thumbs.pop_front();
        }
        let (t0, oldest) = self.thumbs.front().expect("just pushed");
        let newest = &self.thumbs.back().expect("just pushed").1;
        let disturbed = t - t0 > DISTURB_LAG * 0.8 && align::similarity(oldest, newest) < DISTURBED;
        if disturbed || !align::usable(gray) {
            let since = *self.blind_since.get_or_insert(t);
            self.skipped += 1;
            if t - since >= BLIND_UNKNOWN {
                return self.reading(State::Unknown);
            }
            return self.reading(self.state);
        }
        if self.skipped > 0 {
            self.after_blind(t);
            self.skipped = 0;
            self.blind_since = None;
        }
        self.align(gray, t);
        let state = if self.dx.abs() >= 0.5 || self.dy.abs() >= 0.5 {
            let g = frame::shift_back(gray, self.dx, self.dy);
            self.step(&g, t, sensor)
        } else {
            self.step(gray, t, sensor)
        };
        self.state = state;
        self.reading(state)
    }

    /// Which reference the door is resting at, if it is.
    fn resting(&self) -> Option<usize> {
        match (self.moving, self.rest) {
            (Some(_), _) => None,
            (None, Some(Rest::Closed)) => Some(0),
            (None, Some(Rest::Open)) if self.fully => Some(1),
            _ => None,
        }
    }

    fn align(&mut self, raw: &Gray, t: f64) {
        let Some(key) = self.resting() else {
            return;
        };
        if t - self.last_align < ALIGN_EVERY {
            return;
        }
        self.last_align = t;
        let e = self.align.edges(raw);
        let Some((reference, rdx, rdy)) = &self.refs[key] else {
            self.refs[key] = Some((e, self.dx, self.dy));
            return;
        };
        let (ddx, ddy, response) = self.align.phase_correlate(reference, &e);
        if response < ALIGN_MIN_RESPONSE {
            return;
        }
        let (dx, dy) = (rdx + ddx, rdy + ddy);
        if (dx - self.dx).abs() < SAME && (dy - self.dy).abs() < SAME {
            self.candidate = None;
        } else if let Some((cx, cy, since)) = self.candidate
            && (dx - cx).abs() < SAME
            && (dy - cy).abs() < SAME
        {
            if t - since >= HOLD {
                self.dx = dx;
                self.dy = dy;
                self.candidate = None;
            }
        } else {
            self.candidate = Some((dx, dy, t));
        }
    }

    /// After skipped frames: don't measure across the gap. A door that was
    /// moving is taken to have carried on at its speed so far.
    fn after_blind(&mut self, t: f64) {
        if let (Some(_), Some(since)) = (self.moving, self.blind_since)
            && since - self.began.0 > 1.0
        {
            let speed = (self.open - self.began.1) / (since - self.began.0);
            let gap = (t - since).min(BLIND_UNKNOWN);
            self.open = (self.open + speed * gap).clamp(0.0, 100.0);
        }
        self.past.clear();
        self.prev_t = None;
        // Blind frames are not evidence of stillness.
        self.still_since = None;
    }

    fn start(&mut self, m: Move, t: f64) {
        self.moving = Some(m);
        self.began = (t, self.open);
        self.still_since = None;
        self.lowest_edge = None;
        self.run = 0;
    }

    fn stop(&mut self) {
        let last = self.moving.take();
        if last == Some(Move::Closing) && (self.travel < CLOSED_TRAVEL || self.landed()) {
            self.set_closed();
        } else {
            // Travel undercounts (66–98 of 110 rows at a full open), so
            // fully open is an edge at the top plus at least half the travel.
            let top = self.tracker.row.or(self.tracker.lost_at);
            self.rest = Some(Rest::Open);
            self.fully = last == Some(Move::Opening)
                && top.is_some_and(|row| row <= self.framing.top)
                && self.travel >= FULLY * self.framing.full_travel;
            if self.fully && self.travel_known {
                self.full_open_travel = Some(self.travel);
            }
            if self.fully {
                self.open = 100.0;
                self.top_row = self.tracker.row.or(self.top_row);
            }
        }
    }

    /// Whether this close's edge was followed down to the floor and its light
    /// then went out. While light still shows under the door, it isn't down.
    fn landed(&self) -> bool {
        let Some(lowest) = self.lowest_edge else {
            return false;
        };
        let lit = self.tracker.weak == 0
            && self
                .tracker
                .row
                .is_some_and(|row| lowest - row < SEAM_ABOVE);
        !lit && self.edge_percent(lowest) <= LANDED
    }

    /// How far open the door is with its bottom edge at `row`.
    fn edge_percent(&self, row: f64) -> f64 {
        let top = self.top_row.unwrap_or(self.framing.edge_rows.0 as f64);
        100.0 - (row - top) / self.framing.full_travel * 100.0
    }

    /// The door is closed and still: everything counts from here.
    fn set_closed(&mut self) {
        self.moving = None;
        self.rest = Some(Rest::Closed);
        self.travel = 0.0;
        self.fully = false;
        self.travel_known = true;
        self.open = 0.0;
        self.closed_since = None;
    }

    /// Learns what the closed door looks like, or, if the state says it isn't
    /// closed, whether the sensor and that look have both said it is for long
    /// enough to overrule it.
    fn check_closed(&mut self, now: &[f64], steady: bool, closed: bool, t: f64) {
        if self.moving.is_none() && self.rest == Some(Rest::Closed) {
            self.closed_since = None;
            if closed && steady {
                self.closed_look = Some(now.to_vec());
            }
            return;
        }
        let looks_closed = self
            .closed_look
            .as_ref()
            .is_some_and(|look| correlation(look, now) >= LOOKS_CLOSED);
        if !(closed && looks_closed) {
            self.closed_since = None;
        } else if t - *self.closed_since.get_or_insert(t) >= BELIEVE_CLOSED {
            self.set_closed();
            self.run = 0;
        }
    }

    /// Moves the percentage on by the panels' movement (rows, up positive),
    /// then onto the edge if that's believable. It never goes back during a
    /// move.
    fn follow(&mut self, moving: Move, rows: f64) {
        let full = self.full_open_travel.unwrap_or(self.framing.full_travel);
        let before = self.open;
        let mut open = before + rows / full * 100.0;
        if let Some(row) = self.tracker.row
            && self.tracker.weak == 0
        {
            let edge = self.edge_percent(row);
            if (edge - open).abs() <= EDGE_NEAR {
                open = edge;
            }
        }
        self.open = match moving {
            Move::Opening => open.max(before),
            Move::Closing => open.min(before),
        }
        .clamp(0.0, 100.0);
    }

    fn step(&mut self, g: &Gray, t: f64, sensor: Option<Position>) -> State {
        let f = &self.framing;
        let p = shift_profile(g, f);
        self.past.push_back((t, p, door_brightness(g, f)));
        while self
            .past
            .front()
            .is_some_and(|(t0, ..)| *t0 < t - SHIFT_LAG)
        {
            self.past.pop_front();
        }
        let (t0, before, bright_before) = self.past.front().expect("just pushed");
        let measured = t - t0 > SHIFT_LAG * 0.8;
        let (_, now, bright) = self.past.back().expect("just pushed").clone();
        let dark = bright.min(*bright_before) < DARK;
        let (shift, matched) = if measured {
            panel_shift(before, &now)
        } else {
            (0.0, 0.0)
        };
        let steady = measured && correlation(before, &now) >= STEADY;
        let dt = self.prev_t.map_or(0.0, |prev| t - prev);
        self.prev_t = Some(t);

        let closed = sensor == Some(Position::Closed);
        if self.rest.is_none() {
            // Cold start: the sensor is right about a door at rest.
            self.rest = Some(if closed { Rest::Closed } else { Rest::Open });
            self.travel_known = closed;
        }
        // The sensor is right about a door on the floor: it resets drift and
        // ends a close the moment the door is down.
        if closed
            && self.moving != Some(Move::Opening)
            && (self.moving.is_some() || self.rest != Some(Rest::Closed))
            && (self.moving == Some(Move::Closing) || self.travel < CLOSED_TRAVEL * 2.0)
        {
            self.set_closed();
        }
        self.check_closed(&now, steady, closed, t);
        let f = &self.framing;

        if self.moving.is_none() && (matched < MATCH || dark) {
            // Not the same picture moved, but a different one, or too little
            // of one to tell.
            self.run = 0;
        } else if shift < -START {
            self.run = self.run.min(0) - 1;
        } else if shift > START {
            self.run = self.run.max(0) + 1;
        } else {
            self.run = 0;
        }

        let row = self.tracker.update(g, f);
        if let Some(r) = row
            && self.tracker.weak == 0
        {
            self.lowest_edge = Some(self.lowest_edge.map_or(r, |low| low.max(r)));
        }
        self.edge_past.push_back((t, row));
        while self
            .edge_past
            .front()
            .is_some_and(|(t0, _)| *t0 < t - SHIFT_LAG)
        {
            self.edge_past.pop_front();
        }
        let then = self.edge_past.front().expect("just pushed").1;
        let edge_moving = matches!((row, then), (Some(r), Some(r0)) if (r - r0).abs() >= EDGE_MOVE);

        // A close starting from fully open: an edge appearing near the top
        // and coming down RISE rows.
        if self.rest == Some(Rest::Open) && self.fully && self.moving.is_none() {
            match row {
                Some(r) if r <= f.top + 10.0 => match self.top_edge {
                    None => self.top_edge = Some(r),
                    Some(first) if r - first >= RISE => {
                        self.start(Move::Closing, t);
                        self.top_edge = None;
                    }
                    Some(_) => {}
                },
                _ => self.top_edge = None,
            }
        }

        match self.moving {
            None => {
                if self.run.abs() >= START_FRAMES {
                    let direction = if self.run < 0 {
                        Move::Opening
                    } else {
                        Move::Closing
                    };
                    // A closed door can only open; a fully open one only close.
                    let impossible = (self.rest == Some(Rest::Closed)
                        && direction == Move::Closing)
                        || (self.rest == Some(Rest::Open)
                            && self.fully
                            && direction == Move::Opening);
                    if !impossible {
                        self.start(direction, t);
                    }
                }
            }
            Some(moving) => {
                self.travel = (self.travel - shift * dt / SHIFT_LAG)
                    .clamp(0.0, self.framing.full_travel * 1.2);
                self.follow(moving, -shift * dt / SHIFT_LAG);
                let against = match moving {
                    Move::Opening => self.run >= REVERSE_FRAMES && shift > REVERSE,
                    Move::Closing => -self.run >= REVERSE_FRAMES && shift < -REVERSE,
                };
                if against {
                    let back = match moving {
                        Move::Opening => Move::Closing,
                        Move::Closing => Move::Opening,
                    };
                    self.start(back, t);
                } else if !measured {
                    // No shift history yet (after a blind spell).
                } else if edge_moving {
                    // Near the top the shift is weak; the edge isn't.
                    self.still_since = None;
                } else if shift.abs() < STILL {
                    let since = *self.still_since.get_or_insert(t);
                    if t - since >= STILL_FOR {
                        self.stop();
                    }
                } else {
                    self.still_since = None;
                }
            }
        }
        match (self.moving, self.rest) {
            (Some(Move::Opening), _) => State::Opening,
            (Some(Move::Closing), _) => State::Closing,
            (None, Some(Rest::Closed)) => State::Closed,
            (None, _) => State::Open,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{door_frame, framing};
    use super::*;

    /// A synthetic clip at 20 fps: the bottom edge's row, the camera's x
    /// offset and whether the frame is blown out, per frame; and the
    /// sensor's reading (closed only once the door is right down).
    struct Scene {
        frames: Vec<(f64, f64, bool)>,
        /// Says closed whatever the door does.
        sensor_stuck: bool,
    }

    impl Scene {
        fn new() -> Self {
            Self {
                frames: Vec::new(),
                sensor_stuck: false,
            }
        }
        fn hold(mut self, row: f64, secs: f64) -> Self {
            for _ in 0..(secs * 20.0) as usize {
                self.frames.push((row, 0.0, false));
            }
            self
        }
        fn travel(mut self, from: f64, to: f64, secs: f64) -> Self {
            let n = (secs * 20.0) as usize;
            for i in 1..=n {
                self.frames
                    .push((from + (to - from) * i as f64 / n as f64, 0.0, false));
            }
            self
        }
        /// From `from` s on, the camera sits `dx` px to the right.
        fn bumped(mut self, from: f64, dx: f64) -> Self {
            for f in &mut self.frames[(from * 20.0) as usize..] {
                f.1 = dx;
            }
            self
        }
        fn sensor_stuck_on_closed(mut self) -> Self {
            self.sensor_stuck = true;
            self
        }
        fn blown_out(mut self, from: f64, secs: f64) -> Self {
            let start = (from * 20.0) as usize;
            for f in &mut self.frames[start..start + (secs * 20.0) as usize] {
                f.2 = true;
            }
            self
        }

        /// The detector's state changes, with when they happened.
        fn run(&self, detector: &mut Detector) -> Vec<(f64, State)> {
            let mut changes: Vec<(f64, State)> = Vec::new();
            for (t, r) in self.readings(detector) {
                if changes.last().is_none_or(|(_, s)| *s != r.state) {
                    changes.push((t, r.state));
                }
            }
            changes
        }

        /// Every frame's reading, with its time.
        fn readings(&self, detector: &mut Detector) -> Vec<(f64, Reading)> {
            let mut out = Vec::new();
            for (i, &(row, dx, blown)) in self.frames.iter().enumerate() {
                let t = i as f64 / 20.0;
                let mut g = door_frame(row, dx);
                if blown {
                    g.data.iter_mut().for_each(|v| *v = 255.0);
                }
                let sensor = if self.sensor_stuck || row >= CLOSED_ROW {
                    Position::Closed
                } else {
                    Position::Open
                };
                out.push((t, detector.update(&g, 1_000_000.0 + t, Some(sensor))));
            }
            out
        }
    }

    /// Where the synthetic door's bottom edge is when it's down.
    const CLOSED_ROW: f64 = 246.0;
    const OPEN_ROW: f64 = 118.0;

    fn states(changes: &[(f64, State)]) -> Vec<State> {
        changes.iter().map(|&(_, s)| s).collect()
    }

    #[test]
    fn a_full_open_and_close() {
        let scene = Scene::new()
            .hold(CLOSED_ROW, 3.0)
            .travel(CLOSED_ROW, OPEN_ROW, 15.0)
            .hold(OPEN_ROW, 6.0)
            .travel(OPEN_ROW, CLOSED_ROW, 15.0)
            .hold(CLOSED_ROW, 5.0);
        let changes = scene.run(&mut Detector::new(framing()));
        use State::*;
        assert_eq!(
            states(&changes),
            [Closed, Opening, Open, Closing, Closed],
            "{changes:?}"
        );
        // Opening is seen within a second of the door starting to move.
        assert!(changes[1].0 < 4.0, "{changes:?}");
    }

    #[test]
    fn a_bump_and_a_blinding_change_nothing() {
        let scene = Scene::new()
            .hold(CLOSED_ROW, 6.0)
            .travel(CLOSED_ROW, OPEN_ROW, 15.0)
            .hold(OPEN_ROW, 6.0)
            .bumped(2.0, 15.0)
            .blown_out(10.0, 1.0);
        let mut detector = Detector::new(framing());
        let changes = scene.run(&mut detector);
        use State::*;
        assert_eq!(states(&changes), [Closed, Opening, Open], "{changes:?}");
        // The bump was measured at rest and is being undone.
        assert!((detector.dx - 15.0).abs() < 1.0, "dx {}", detector.dx);
    }

    #[test]
    fn a_long_blinding_is_unknown_then_recovers() {
        let scene = Scene::new().hold(CLOSED_ROW, 10.0).blown_out(3.0, 4.0);
        let changes = scene.run(&mut Detector::new(framing()));
        use State::*;
        assert_eq!(states(&changes), [Closed, Unknown, Closed], "{changes:?}");
    }

    /// 22 Dec 2026: a false opening after dark, then "open" for an hour with
    /// the sensor saying closed all along.
    #[test]
    fn a_false_opening_is_put_right_by_the_sensor() {
        // Something looks like the door going up; then the picture is back.
        let scene = Scene::new()
            .hold(CLOSED_ROW, 5.0)
            .travel(CLOSED_ROW, 190.0, 6.0)
            .hold(CLOSED_ROW, 20.0)
            .blown_out(11.0, 1.0)
            .sensor_stuck_on_closed();
        let readings = scene.readings(&mut Detector::new(framing()));
        let at = |t: f64| readings[(t * 20.0) as usize].1;
        assert_eq!(at(14.5).state, State::Open);
        assert!(at(14.5).travel > CLOSED_TRAVEL * 2.0, "{:?}", at(14.5));
        let end = at(22.0);
        assert_eq!((end.state, end.open_percent), (State::Closed, Some(0)));
    }

    /// The garage as real rows of brightness: the two door strips' row means
    /// just before and after the lights went off with the door shut (the
    /// `lights-off-car` clip), each spread over its half of the picture.
    fn real_rows(when: &str) -> Gray {
        let text = include_str!("../../tests/fixtures/vision/lights_off_rows.csv");
        let rows: Vec<Vec<f32>> = text
            .lines()
            .filter_map(|l| {
                let (key, values) = l.split_once(&format!(",{when},"))?;
                assert!(key == "0" || key == "1");
                Some(values.split(',').map(|v| v.parse().unwrap()).collect())
            })
            .collect();
        assert_eq!(rows.len(), 2);
        let mut g = Gray::new(frame::W, frame::H);
        for (i, v) in g.data.iter_mut().enumerate() {
            let (x, y) = (i % frame::W, i / frame::W);
            *v = rows[usize::from(x >= 150)][y];
        }
        g
    }

    /// 24 Dec 2026: "opening" for 3 s when the garage lights went off.
    #[test]
    fn the_lights_going_off_isnt_an_opening() {
        let (lit, dark) = (real_rows("lit"), real_rows("dark"));
        let mut detector = Detector::new(framing());
        for i in 0..160 {
            let t = i as f64 / 20.0;
            let g = if t < 3.0 { &lit } else { &dark };
            let r = detector.update(g, t, Some(Position::Closed));
            assert_eq!(r.state, State::Closed, "at {t} s");
        }
    }

    #[test]
    fn the_lights_going_off_as_the_door_starts_doesnt_hide_the_opening() {
        let mut detector = Detector::new(framing());
        let mut opening = None;
        for i in 0..200 {
            let t = i as f64 / 20.0;
            // Up from 3 s, 8 rows a second.
            let row = CLOSED_ROW - ((t - 3.0) * 8.0).clamp(0.0, 60.0);
            let mut g = door_frame(row, 0.0);
            if t >= 3.1 {
                // Lit from behind instead: what was bright is dark.
                g.data.iter_mut().for_each(|v| *v = 60.0 - *v * 0.25);
            }
            let r = detector.update(&g, t, Some(Position::Closed));
            if r.state == State::Opening && opening.is_none() {
                opening = Some(t);
            }
        }
        let at = opening.expect("never opening");
        assert!((3.0..4.5).contains(&at), "opening at {at} s");
    }

    /// 30 Dec 2026: "opening" for 2 s after the lights went off. The picture was
    /// almost black, and its last traces drifted up.
    #[test]
    fn a_drift_in_an_almost_black_picture_isnt_an_opening() {
        let mut detector = Detector::new(framing());
        for i in 0..160 {
            let t = i as f64 / 20.0;
            let row = CLOSED_ROW - ((t - 4.0) * 4.0).clamp(0.0, 6.0);
            let mut g = door_frame(row, 0.0);
            if t >= 3.0 {
                g.data.iter_mut().for_each(|v| *v *= 0.01);
            }
            let r = detector.update(&g, t, Some(Position::Closed));
            assert_eq!(r.state, State::Closed, "at {t} s");
        }
    }

    /// Fully open, then a close to `stop` whose travel comes up 30 rows short,
    /// as it does when the door is black against daylight. The sensor hasn't
    /// said closed yet. Returns the state once the door has settled.
    fn close_with_travel_short(stop: f64) -> State {
        let scene = Scene::new()
            .hold(CLOSED_ROW, 3.0)
            .travel(CLOSED_ROW, OPEN_ROW, 15.0)
            .hold(OPEN_ROW, 6.0)
            .travel(OPEN_ROW, stop, 15.0)
            .hold(stop, 5.0);
        let mut detector = Detector::new(framing());
        let mut state = State::Unknown;
        for (i, &(row, ..)) in scene.frames.iter().enumerate() {
            let t = i as f64 / 20.0;
            if i == 30 * 20 {
                assert_eq!(state, State::Closing);
                detector.travel += 30.0;
            }
            let sensor = if t < 3.0 {
                Position::Closed
            } else {
                Position::Open
            };
            let mut g = door_frame(row, 0.0);
            if t > 30.0 && row >= CLOSED_ROW {
                // No light under it any more: nothing to see by the floor.
                for (j, v) in g.data.iter_mut().enumerate() {
                    let (x, y) = (j % frame::W, j / frame::W);
                    if (50..290).contains(&x) && (228..246).contains(&y) {
                        *v = 55.0;
                    }
                }
            }
            state = detector.update(&g, t, Some(sensor)).state;
        }
        state
    }

    /// 25 to 30 Dec 2026: "open" for up to 8 s after the door landed.
    #[test]
    fn a_close_is_down_once_the_light_under_it_goes_out() {
        assert_eq!(close_with_travel_short(CLOSED_ROW), State::Closed);
    }

    #[test]
    fn a_door_stopped_just_off_the_floor_is_open() {
        assert_eq!(close_with_travel_short(225.0), State::Open);
    }

    #[test]
    fn a_sensor_stuck_on_closed_doesnt_hide_an_open_door() {
        for stop in [OPEN_ROW, 190.0] {
            let scene = Scene::new()
                .hold(CLOSED_ROW, 5.0)
                .travel(CLOSED_ROW, stop, 12.0)
                .hold(stop, 30.0)
                .sensor_stuck_on_closed();
            let changes = scene.run(&mut Detector::new(framing()));
            use State::*;
            assert_eq!(states(&changes), [Closed, Opening, Open], "{changes:?}");
        }
    }

    #[test]
    fn a_stop_halfway_is_open_and_can_close_again() {
        let scene = Scene::new()
            .hold(CLOSED_ROW, 3.0)
            .travel(CLOSED_ROW, 180.0, 8.0)
            .hold(180.0, 5.0)
            .travel(180.0, CLOSED_ROW, 8.0)
            .hold(CLOSED_ROW, 5.0);
        let changes = scene.run(&mut Detector::new(framing()));
        use State::*;
        assert_eq!(
            states(&changes),
            [Closed, Opening, Open, Closing, Closed],
            "{changes:?}"
        );
    }

    /// The percentage at the end of each run of one state.
    fn percents_by_state(readings: &[(f64, Reading)]) -> Vec<(State, Option<u8>)> {
        let mut out: Vec<(State, Option<u8>)> = Vec::new();
        for (_, r) in readings {
            match out.last_mut() {
                Some((s, p)) if *s == r.state => *p = r.open_percent,
                _ => out.push((r.state, r.open_percent)),
            }
        }
        out
    }

    #[test]
    fn the_percentage_is_exact_at_the_ends_and_rises_while_opening() {
        let scene = Scene::new()
            .hold(CLOSED_ROW, 3.0)
            .travel(CLOSED_ROW, OPEN_ROW, 15.0)
            .hold(OPEN_ROW, 6.0)
            .travel(OPEN_ROW, CLOSED_ROW, 15.0)
            .hold(CLOSED_ROW, 5.0);
        let readings = scene.readings(&mut Detector::new(framing()));
        use State::*;
        let ends = percents_by_state(&readings);
        assert_eq!(ends[0], (Closed, Some(0)), "{ends:?}");
        assert_eq!(ends[2], (Open, Some(100)), "{ends:?}");
        assert_eq!(ends[4], (Closed, Some(0)), "{ends:?}");
        let opening: Vec<u8> = readings
            .iter()
            .filter(|(_, r)| r.state == Opening)
            .map(|(_, r)| r.open_percent.unwrap())
            .collect();
        assert!(opening.windows(2).all(|w| w[1] >= w[0]), "{opening:?}");
        assert!(opening.iter().all(|p| (1..=99).contains(p)), "{opening:?}");
        assert!(*opening.last().unwrap() > 50, "{opening:?}");
        // A close from fully open starts near the top, not at the
        // undercounted travel.
        let closing: Vec<u8> = readings
            .iter()
            .filter(|(_, r)| r.state == Closing)
            .map(|(_, r)| r.open_percent.unwrap())
            .collect();
        assert!(closing[0] > 90, "{closing:?}");
        assert!(closing.windows(2).all(|w| w[1] <= w[0]), "{closing:?}");
    }

    #[test]
    fn a_door_stopped_halfway_is_partway_open() {
        let scene = Scene::new()
            .hold(CLOSED_ROW, 3.0)
            .travel(CLOSED_ROW, 180.0, 8.0)
            .hold(180.0, 5.0);
        let readings = scene.readings(&mut Detector::new(framing()));
        let (state, percent) = *percents_by_state(&readings).last().unwrap();
        assert_eq!(state, State::Open);
        let percent = percent.unwrap();
        assert!((1..=99).contains(&percent), "{percent}");
    }

    #[test]
    fn a_hub_started_with_the_door_open_doesnt_guess() {
        let scene = Scene::new().hold(180.0, 5.0);
        let readings = scene.readings(&mut Detector::new(framing()));
        let (state, percent) = *percents_by_state(&readings).last().unwrap();
        assert_eq!((state, percent), (State::Open, None));
    }
}
