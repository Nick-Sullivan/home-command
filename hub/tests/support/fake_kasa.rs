//! A fake HS110 on localhost, built from the captures in
//! `fixtures/kasa/driveway/`. It frames replies with the same codec as the
//! real plug, answers `get_sysinfo` with the recorded reply (with
//! `relay_state` swapped in), and, like the real plug, keeps the connection
//! open after replying. (Switching on changed only `relay_state` and `rssi`
//! in the real replies.)
//!
//! The error reply is still a `*.sample.*` fixture.

#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use hub::kasa::client::{decrypt, frame};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/kasa/driveway/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn fixture_text(name: &str) -> String {
    String::from_utf8(fixture(name)).unwrap()
}

/// What the relay does when told to switch.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Behaviour {
    Switches,
    /// Acknowledges but doesn't switch.
    Stuck,
}

pub struct FakeKasa {
    /// `host:port`.
    pub addr: String,
    pub on: Arc<AtomicBool>,
    /// `set_relay_state` calls received.
    pub sets: Arc<AtomicUsize>,
    /// While set, it accepts connections but never answers.
    pub silent: Arc<AtomicBool>,
}

async fn read_message(sock: &mut TcpStream) -> Option<Value> {
    let len = sock.read_u32().await.ok()? as usize;
    let mut cipher = vec![0; len];
    sock.read_exact(&mut cipher).await.ok()?;
    serde_json::from_slice(&decrypt(&cipher)).ok()
}

pub async fn start(on: bool, behaviour: Behaviour) -> FakeKasa {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fake = FakeKasa {
        addr: listener.local_addr().unwrap().to_string(),
        on: Arc::new(AtomicBool::new(on)),
        sets: Arc::new(AtomicUsize::new(0)),
        silent: Arc::new(AtomicBool::new(false)),
    };
    let (on, sets, silent) = (fake.on.clone(), fake.sets.clone(), fake.silent.clone());
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let (on, sets, silent) = (on.clone(), sets.clone(), silent.clone());
            tokio::spawn(async move {
                // Like the real plug, keep answering on the same connection.
                while let Some(req) = read_message(&mut sock).await {
                    if silent.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_secs(3600)).await;
                        return;
                    }
                    let system = &req["system"];
                    let reply = if system.get("get_sysinfo").is_some() {
                        let state = if on.load(Ordering::SeqCst) { 1 } else { 0 };
                        fixture_text("sysinfo_off.response.json")
                            .replace("\"relay_state\":0", &format!("\"relay_state\":{state}"))
                    } else if let Some(set) = system.get("set_relay_state") {
                        sets.fetch_add(1, Ordering::SeqCst);
                        if behaviour == Behaviour::Switches {
                            on.store(set["state"] == 1, Ordering::SeqCst);
                        }
                        // On and off get the same reply from the real plug.
                        fixture_text("set_on.response.json")
                    } else {
                        let method = system
                            .as_object()
                            .and_then(|m| m.keys().next().cloned())
                            .unwrap_or_default();
                        fixture_text("unknown_method.sample.response.json")
                            .replace("get_foo", &method)
                    };
                    if sock.write_all(&frame(reply.as_bytes())).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    fake
}

/// An address where nothing listens.
pub async fn nowhere() -> String {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string()
}
