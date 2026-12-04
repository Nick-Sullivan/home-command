//! Dahua IP cameras over their local HTTP CGI API.

pub mod channels;
pub mod client;
pub mod encode;
pub mod events;
pub mod info;
pub mod watch;

pub use client::{DahuaClient, DahuaError};

/// `snapShot.cgi` for a one-based channel.
pub fn snapshot_path(channel: u32) -> String {
    format!("/cgi-bin/snapShot.cgi?channel={channel}")
}
