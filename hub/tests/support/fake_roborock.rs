//! A fake Roborock on localhost, built from the captures in
//! `fixtures/roborock/vacuum/`. It replays the vacuum's recorded messages,
//! changing only what differs each time: `seq`, `random`, timestamps, the
//! request's `id` and so the encryption and CRC. Like the real one, it keeps
//! the connection open and sends nothing unasked.
//!
//! It answers only what the real vacuum has been asked: hello, ping and
//! `get_status`. Anything else gets silence and fails
//! [`FakeRoborock::assert_only_reads`].
//!
//! **Assumed**, never tried on the vacuum: with the wrong key it says hello
//! but never answers. Every [`Behaviour`] but `Normal` is a made-up fault.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hub::roborock::client::{self, Message};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The placeholder key the fixtures are encrypted with.
pub const KEY: &str = "0123456789abcdef";

pub fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/roborock/vacuum/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Splits captured bytes into messages, without their length prefixes.
pub fn messages(mut wire: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while !wire.is_empty() {
        let len = u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize;
        out.push(wire[4..4 + len].to_vec());
        wire = &wire[4 + len..];
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Behaviour {
    Normal,
    /// Accepts connections but never answers.
    Silent,
    /// Hangs up instead of answering the status request.
    HangsUp,
    /// Sends the acknowledgement and the answer a few bytes at a time.
    Trickles,
    /// Sends the acknowledgement and the answer in one write.
    Joins,
    /// Sends the answer to some other request first.
    AnswersAnotherFirst,
}

pub struct FakeRoborock {
    /// `host:port`.
    pub addr: String,
    /// The capture it answers with: `docked`, `cleaning`, `returning` or
    /// `emptying`.
    pub doing: Arc<Mutex<&'static str>>,
    pub behaviour: Arc<Mutex<Behaviour>>,
    /// Every message received: `hello`, `ping`, a method, or what was odd.
    pub received: Arc<Mutex<Vec<String>>>,
}

impl FakeRoborock {
    pub fn assert_only_reads(&self) {
        for got in self.received.lock().unwrap().iter() {
            assert!(
                ["hello", "ping", "get_status"].contains(&got.as_str()),
                "the hub sent {got:?}"
            );
        }
    }
}

/// A recorded message with no payload, as an answer to `to`.
fn empty_reply(recorded: &[u8], to: &Message) -> Vec<u8> {
    let mut body = recorded.to_vec();
    body[3..7].copy_from_slice(&to.seq.to_be_bytes());
    body[7..11].copy_from_slice(&0x1122_3344u32.to_be_bytes());
    body[11..15].copy_from_slice(&to.timestamp.to_be_bytes());
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend(body);
    out
}

/// The id in a request's or an answer's inner JSON, and its method if any.
fn id_and_method(payload: &[u8], point: &str) -> (u64, String) {
    let outer: Value = serde_json::from_slice(payload).unwrap();
    let inner: Value = serde_json::from_str(outer["dps"][point].as_str().unwrap()).unwrap();
    let method = inner["method"].as_str().unwrap_or_default().to_string();
    (inner["id"].as_u64().unwrap(), method)
}

/// The recorded answer with this request's id. Keeps its own `seq`.
fn answer(recorded: &[u8], id: u64, timestamp: u32) -> Vec<u8> {
    let mut message = Message::decode(recorded, KEY).unwrap();
    let (old, _) = id_and_method(&message.payload, "102");
    let text = String::from_utf8(message.payload).unwrap();
    let (before, after) = text.split_once(&old.to_string()).unwrap();
    message.payload = format!("{before}{id}{after}").into_bytes();
    assert_eq!(id_and_method(&message.payload, "102").0, id);
    message.timestamp = timestamp;
    message.encode(KEY)
}

async fn read_body(sock: &mut TcpStream) -> Option<Vec<u8>> {
    let len = sock.read_u32().await.ok()? as usize;
    let mut body = vec![0; len];
    sock.read_exact(&mut body).await.ok()?;
    Some(body)
}

pub async fn start(doing: &'static str) -> FakeRoborock {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fake = FakeRoborock {
        addr: listener.local_addr().unwrap().to_string(),
        doing: Arc::new(Mutex::new(doing)),
        behaviour: Arc::new(Mutex::new(Behaviour::Normal)),
        received: Arc::default(),
    };
    let state = (
        fake.doing.clone(),
        fake.behaviour.clone(),
        fake.received.clone(),
    );
    tokio::spawn(async move {
        loop {
            let (sock, _) = listener.accept().await.unwrap();
            let (doing, behaviour, received) = state.clone();
            tokio::spawn(serve(sock, doing, behaviour, received));
        }
    });
    fake
}

async fn serve(
    mut sock: TcpStream,
    doing: Arc<Mutex<&'static str>>,
    behaviour: Arc<Mutex<Behaviour>>,
    received: Arc<Mutex<Vec<String>>>,
) {
    sock.set_nodelay(true).unwrap();
    while let Some(body) = read_body(&mut sock).await {
        let note = |what: &str| received.lock().unwrap().push(what.to_string());
        let behaviour = *behaviour.lock().unwrap();
        let Ok(message) = Message::decode(&body, KEY) else {
            note("something it can't decrypt");
            continue;
        };
        // What to send, one write each.
        let mut writes = Vec::new();
        match message.kind {
            client::HELLO => {
                note("hello");
                let recorded = &messages(&fixture("hello.response.bin"))[0];
                writes.push(empty_reply(recorded, &message));
            }
            client::PING => {
                note("ping");
                let recorded = &messages(&fixture("ping.response.bin"))[0];
                writes.push(empty_reply(recorded, &message));
            }
            client::RPC => {
                let (id, method) = id_and_method(&message.payload, "101");
                note(&method);
                if method != "get_status" {
                    continue;
                }
                if behaviour == Behaviour::HangsUp {
                    return;
                }
                let name = format!("status_{}.response.bin", *doing.lock().unwrap());
                let recorded = messages(&fixture(&name));
                writes.push(empty_reply(&recorded[0], &message));
                if behaviour == Behaviour::AnswersAnotherFirst {
                    let other = messages(&fixture("status_emptying.response.bin"));
                    writes.push(answer(&other[1], id + 1, message.timestamp));
                }
                writes.push(answer(&recorded[1], id, message.timestamp));
            }
            other => {
                note(&format!("type {other}"));
                continue;
            }
        }
        match behaviour {
            Behaviour::Silent => continue,
            Behaviour::Joins => writes = vec![writes.concat()],
            Behaviour::Trickles => {
                writes = writes.concat().chunks(99).map(<[u8]>::to_vec).collect();
            }
            _ => {}
        }
        for bytes in writes {
            if sock.write_all(&bytes).await.is_err() {
                return;
            }
            if behaviour == Behaviour::Trickles {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
    }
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
