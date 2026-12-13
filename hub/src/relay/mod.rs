//! Reaching the hub from outside the home, through AWS IoT Core.
//!
//! The hub keeps one outbound MQTT connection open ([`mqtt`]), so nothing
//! at home needs opening to the internet and it works behind CGNAT. A phone
//! away from home opens a tunnel session over MQTT ([`tunnel`], framed by
//! [`frame`]) and does TLS through it to the hub's own HTTPS listener,
//! showing the certificate it got when it paired. IoT Core only ever
//! carries ciphertext.
//!
//! Phones log in to IoT Core with that same certificate: the hub CA is
//! registered there with just-in-time provisioning (`terraform/remote/`).
//! The hub logs in with its own relay certificate ([`certs`]).

pub mod certs;
pub mod client;
pub mod frame;
pub mod mqtt;
pub mod observe;
pub mod tunnel;
