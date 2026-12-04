//! A fake MSG100 on localhost, built from the real captures in
//! `fixtures/meross/garage/`. It replays the recorded headers byte for byte
//! (HTTP/1.1, `Connection: close`, no Content-Length, then closes) and the
//! recorded bodies, with the messageId and door position swapped in.
//!
//! Like the real device: a bad sign gets the recorded `5001 sign error`, and
//! a repeated messageId gets no reply at all. Its travel time is shrunk so
//! tests run fast.

#![allow(dead_code)]

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const TEST_KEY: &str = "test-key-not-the-real-one";

/// What the door does after a command.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Behaviour {
    /// Gets there after `TRAVEL_MS / 3`.
    Moves,
    /// Never gets there (e.g. something in the way).
    Stuck,
}

/// The fake's travel time, put in its `GarageDoor.Config` reply.
pub const TRAVEL_MS: u64 = 300;

pub struct FakeMeross {
    pub url: String,
    pub open: Arc<AtomicBool>,
    /// SET commands received: each one is a pulse of the real door.
    pub sets: Arc<AtomicUsize>,
    /// While set, it accepts connections but never answers.
    pub silent: Arc<AtomicBool>,
}

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/meross/garage/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Recorded reply: (headers including the blank line, body).
fn recorded(name: &str) -> (String, String) {
    let text = fixture(name);
    let at = text.find("\r\n\r\n").unwrap() + 4;
    (text[..at].to_string(), text[at..].to_string())
}

fn recorded_message_id(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap();
    v["header"]["messageId"].as_str().unwrap().to_string()
}

async fn read_request(sock: &mut TcpStream) -> Option<Value> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = sock.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf);
        if let Some(at) = text.find("\r\n\r\n") {
            let len = text[..at]
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if buf.len() >= at + 4 + len {
                return serde_json::from_slice(&buf[at + 4..at + 4 + len]).ok();
            }
        }
    }
}

pub async fn start(open: bool, behaviour: Behaviour) -> FakeMeross {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fake = FakeMeross {
        url: format!("http://{}", listener.local_addr().unwrap()),
        open: Arc::new(AtomicBool::new(open)),
        sets: Arc::new(AtomicUsize::new(0)),
        silent: Arc::new(AtomicBool::new(false)),
    };
    let (open, sets, silent) = (fake.open.clone(), fake.sets.clone(), fake.silent.clone());
    let seen = Arc::new(Mutex::new(HashSet::<String>::new()));
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let (open, sets, silent, seen) =
                (open.clone(), sets.clone(), silent.clone(), seen.clone());
            tokio::spawn(async move {
                let Some(req) = read_request(&mut sock).await else {
                    return;
                };
                if silent.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                    return;
                }
                let header = &req["header"];
                let id = header["messageId"].as_str().unwrap_or_default().to_string();
                // Real device: a repeated messageId gets no reply.
                if !seen.lock().unwrap().insert(id.clone()) {
                    return;
                }
                let ts = header["timestamp"].as_u64().unwrap_or_default();
                let sign_ok = header["sign"].as_str()
                    == Some(hub::meross::client::sign(&id, TEST_KEY, ts).as_str());
                let ns = header["namespace"].as_str().unwrap_or_default();
                let method = header["method"].as_str().unwrap_or_default();
                let flag = |b: bool| if b { "\"open\":1" } else { "\"open\":0" };
                let (head, body) = if !sign_ok {
                    recorded("sign_error.response.txt")
                } else {
                    match (ns, method) {
                        ("Appliance.System.All", "GET") => {
                            if open.load(Ordering::SeqCst) {
                                recorded("system_all_open.response.txt")
                            } else {
                                recorded("system_all_closed.response.txt")
                            }
                        }
                        ("Appliance.GarageDoor.State", "GET") => {
                            let (h, b) = recorded("door_state_closed.response.txt");
                            (
                                h,
                                b.replace("\"open\":0", flag(open.load(Ordering::SeqCst))),
                            )
                        }
                        ("Appliance.GarageDoor.Config", "GET") => {
                            let (h, b) = recorded("door_config.response.txt");
                            (h, b.replace("30000", &TRAVEL_MS.to_string()))
                        }
                        ("Appliance.GarageDoor.State", "SET") => {
                            sets.fetch_add(1, Ordering::SeqCst);
                            let target = req["payload"]["state"]["open"] == 1;
                            // Like the real one, the ack says where the door
                            // was before the pulse.
                            let before = open.load(Ordering::SeqCst);
                            if behaviour == Behaviour::Moves {
                                let open = open.clone();
                                tokio::spawn(async move {
                                    tokio::time::sleep(Duration::from_millis(TRAVEL_MS / 3)).await;
                                    open.store(target, Ordering::SeqCst);
                                });
                            }
                            let (h, b) = recorded("set_open.response.txt");
                            (h, b.replace("\"open\":0", flag(before)))
                        }
                        _ => panic!("fake doesn't know {ns} {method}"),
                    }
                };
                let body = body.replace(&recorded_message_id(&body), &id);
                let _ = sock.write_all(format!("{head}{body}").as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    fake
}

/// A URL where nothing listens.
pub async fn nowhere() -> String {
    let addr = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    format!("http://{addr}")
}
