//! Meross garage door openers (MSG100) over their local HTTP API.

pub mod client;
pub mod door;
pub mod watch;

pub use client::{MerossClient, MerossError};
pub use door::Position;
