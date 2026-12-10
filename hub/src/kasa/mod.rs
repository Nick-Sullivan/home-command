//! Kasa smart plugs (e.g. the HS110) over their local TCP protocol.

pub mod client;
pub mod plug;
pub mod watch;

pub use client::{KasaClient, KasaError};
