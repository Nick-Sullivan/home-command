//! The garage door's moves: each press runs once, however many times the
//! phone sends it, and to the end, even if the phone goes away.
//!
//! A second pulse stops or reverses a moving door, so the phone may only
//! retry a press because [`Moves`] knows it by its ID. Looking an ID up and
//! recording it happen under one lock: two copies arriving together can't
//! both start a move.

use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::meross::Position;

/// How long a finished move is remembered. A command is refused once it's
/// [`crate::api::COMMAND_MAX_AGE`] old, so no copy can turn up later.
const REMEMBER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The opener hasn't confirmed the command yet.
    Sending,
    /// It has; the door isn't there yet.
    Moving,
    Done,
    Failed(Failure),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    /// Where the door was left, if it just didn't get there in time; `None`
    /// if the opener couldn't be reached.
    pub left: Option<Position>,
}

impl Step {
    fn active(&self) -> bool {
        matches!(self, Step::Sending | Step::Moving)
    }
}

/// One move, as `GET /api/garage-door` gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveView {
    /// The phone's ID for the press; `None` from an app that sends none.
    pub id: Option<String>,
    /// `open` or `closed`.
    pub to: Position,
    /// `sending`, `moving`, `done` or `failed`.
    pub state: String,
    pub error: Option<String>,
}

struct Entry {
    id: Option<String>,
    to: Position,
    at: Instant,
    step: watch::Receiver<Step>,
}

impl Entry {
    /// A move whose task is gone (it panicked) isn't running, whatever it
    /// last said.
    fn running(&self) -> bool {
        self.step.borrow().active() && self.step.has_changed().is_ok()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Another move is running.
    Busy,
    /// Sent before the hub started, which may already have run it.
    Restarted,
}

pub struct Moves {
    started: Instant,
    /// Oldest first; the last is the latest.
    entries: Mutex<Vec<Entry>>,
}

impl Default for Moves {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            entries: Mutex::default(),
        }
    }
}

impl Moves {
    fn entries(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The move already made for the press `id`, if there is one.
    pub fn find(&self, id: &str) -> Option<watch::Receiver<Step>> {
        self.entries()
            .iter()
            .find(|e| e.id.as_deref() == Some(id))
            .map(|e| e.step.clone())
    }

    /// Starts the move `run` makes, in a task of its own, unless the press
    /// `id` already has one, which is returned instead. `age` is how long
    /// ago the press was.
    pub fn start<F, R>(
        &self,
        id: Option<String>,
        to: Position,
        age: Duration,
        run: F,
    ) -> Result<watch::Receiver<Step>, Refused>
    where
        F: FnOnce(watch::Sender<Step>) -> R,
        R: Future<Output = ()> + Send + 'static,
    {
        let mut entries = self.entries();
        if id.is_some()
            && let Some(e) = entries.iter().find(|e| e.id == id)
        {
            return Ok(e.step.clone());
        }
        if entries.iter().any(Entry::running) {
            return Err(Refused::Busy);
        }
        if id.is_some() && age > self.started.elapsed() {
            return Err(Refused::Restarted);
        }
        entries.retain(|e| e.at.elapsed() < REMEMBER);
        let (tx, step) = watch::channel(Step::Sending);
        entries.push(Entry {
            id,
            to,
            at: Instant::now(),
            step: step.clone(),
        });
        tokio::spawn(run(tx));
        Ok(step)
    }

    pub fn latest(&self) -> Option<MoveView> {
        let entries = self.entries();
        let e = entries.last()?;
        let step = e.step.borrow().clone();
        let (state, error) = match step {
            Step::Sending => ("sending", None),
            Step::Moving => ("moving", None),
            Step::Done => ("done", None),
            Step::Failed(f) => ("failed", Some(f.message)),
        };
        Some(MoveView {
            id: e.id.clone(),
            to: e.to,
            state: state.into(),
            error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_press_from_before_the_hub_started_is_refused() {
        let moves = Moves::default();
        let start = |id: Option<&str>, age| {
            moves.start(
                id.map(String::from),
                Position::Open,
                Duration::from_secs(age),
                |tx| async move {
                    tx.send_replace(Step::Done);
                },
            )
        };
        assert_eq!(start(Some("a"), 5).unwrap_err(), Refused::Restarted);
        assert!(moves.latest().is_none());
        // One without an ID is never retried, so it can't have run before.
        assert!(start(None, 5).is_ok());
    }

    #[tokio::test]
    async fn a_move_whose_task_died_doesnt_block_the_next() {
        let moves = Moves::default();
        let go = |id: &str| {
            moves.start(
                Some(id.into()),
                Position::Open,
                Duration::ZERO,
                |tx| async { drop(tx) },
            )
        };
        let mut step = go("a").unwrap();
        while step.changed().await.is_ok() {}
        assert!(go("b").is_ok());
    }
}
