//! Roborock vacuums over their local TCP protocol. Read-only: nothing here
//! can start, stop or change the vacuum.

pub mod client;
pub mod status;
pub mod watch;

pub use client::{RoborockClient, RoborockError};
pub use status::Status;
