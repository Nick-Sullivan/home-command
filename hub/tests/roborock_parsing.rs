//! The Roborock codec and status parsing against the real captures in
//! `fixtures/roborock/vacuum/` (re-encrypted with a placeholder key; see its
//! README). States other than those four are python-roborock's, not captures.

#[path = "support/fake_roborock.rs"]
mod fake_roborock;

use fake_roborock::{KEY, fixture, messages};
use hub::roborock::client::{self, Message, answer, status_request};
use hub::roborock::status::{Status, parse_status, state_name};
use serde_json::{Value, json};

const STATES: [&str; 4] = ["docked", "cleaning", "returning", "emptying"];

fn only(name: &str) -> Message {
    let all = messages(&fixture(name));
    assert_eq!(all.len(), 1, "{name}");
    Message::decode(&all[0], KEY).unwrap()
}

fn recorded(state: &str) -> Value {
    serde_json::from_slice(&fixture(&format!("status_{state}.response.json"))).unwrap()
}

fn status(state: &str) -> Status {
    parse_status(&recorded(state)["result"]).unwrap()
}

#[test]
fn our_hello_is_byte_for_byte_the_captured_one() {
    let captured = only("hello.request.bin");
    let ours = Message {
        seq: 1,
        random: captured.random,
        timestamp: captured.timestamp,
        kind: client::HELLO,
        payload: Vec::new(),
    };
    assert_eq!(ours.encode(KEY), fixture("hello.request.bin"));
}

#[test]
fn our_status_request_is_byte_for_byte_the_captured_one() {
    for state in STATES {
        let name = format!("status_{state}.request.bin");
        let captured = only(&name);
        let id = recorded(state)["id"].as_u64().unwrap() as u32;
        let ours = Message {
            kind: client::RPC,
            payload: status_request(id, captured.timestamp),
            ..captured
        };
        assert_eq!(ours.encode(KEY), fixture(&name));
    }
}

#[test]
fn the_vacuums_empty_replies_have_no_checksum() {
    for (name, kind, len) in [
        ("hello.response.bin", client::HELLO_REPLY, 21),
        ("ping.response.bin", client::PING_REPLY, 17),
    ] {
        assert_eq!(messages(&fixture(name))[0].len(), len);
        let reply = only(name);
        assert_eq!((reply.kind, reply.payload.len()), (kind, 0));
    }
}

#[test]
fn a_status_is_an_empty_acknowledgement_then_the_answer() {
    for state in STATES {
        let wire = fixture(&format!("status_{state}.response.bin"));
        let [ack, reply] = messages(&wire).try_into().unwrap();
        let ack = Message::decode(&ack, KEY).unwrap();
        assert_eq!((ack.kind, ack.payload.len()), (client::ACK, 0));
        let request = only(&format!("status_{state}.request.bin"));
        assert_eq!(ack.seq, request.seq);

        let message = Message::decode(&reply, KEY).unwrap();
        assert_eq!(message.kind, client::RPC);
        assert_ne!(message.seq, request.seq, "the vacuum uses its own");
        assert!(wire.ends_with(&message.encode(KEY)), "re-encodes exactly");

        let json = recorded(state);
        let id = json["id"].as_u64().unwrap() as u32;
        assert_eq!(
            answer(&message.payload, id).unwrap(),
            Some(json["result"].clone())
        );
        assert_eq!(answer(&message.payload, id + 1).unwrap(), None);
    }
}

#[test]
fn what_each_recorded_state_says() {
    assert_eq!(status("docked").to_string(), "docked, battery 100%");
    let words = STATES.map(|s| status(s).word());
    assert_eq!(words, ["docked", "cleaning", "returning", "emptying_bin"]);
    let cleaning = status("cleaning");
    assert!(cleaning.cleaning && cleaning.state == 18);
    let done = cleaning.progress.unwrap();
    assert!((1..=93).contains(&done));
    assert_eq!(
        cleaning.to_string(),
        format!("cleaning, battery {}%, {done}% done", cleaning.battery)
    );
    let returning = status("returning").to_string();
    assert!(
        returning.starts_with("returning to the dock, battery "),
        "{returning}"
    );
    assert!(!returning.contains("done"));
    let emptying = status("emptying").to_string();
    assert!(
        emptying.starts_with("emptying the bin, battery "),
        "{emptying}"
    );
}

#[test]
fn on_the_dock_but_not_full_is_charging() {
    let mut result = recorded("docked")["result"].clone();
    result[0]["battery"] = json!(75);
    let status = parse_status(&result).unwrap();
    assert_eq!(status.to_string(), "charging, battery 75%");
    assert_eq!(status.word(), "charging");
}

#[test]
fn errors_and_unseen_states_show_their_numbers() {
    let mut result = recorded("docked")["result"].clone();
    result[0]["state"] = json!(12);
    result[0]["error_code"] = json!(5);
    result[0]["dock_error_status"] = json!(38);
    assert_eq!(
        parse_status(&result).unwrap().to_string(),
        "error (state 12), battery 100%, error 5, dock error 38"
    );
    assert_eq!(state_name(10), "paused (state 10)");
    assert_eq!(state_name(7777), "state 7777");
    for (code, word) in [
        (10, "paused"),
        (23, "washing_the_mop"),
        (7777, "state_7777"),
    ] {
        result[0]["state"] = json!(code);
        assert_eq!(parse_status(&result).unwrap().word(), word);
    }
}

#[test]
fn a_status_without_its_fields_is_an_error() {
    for bad in [json!([]), json!("ok"), json!([{ "state": 8 }]), Value::Null] {
        assert!(parse_status(&bad).is_err(), "{bad}");
    }
}

#[test]
fn damaged_messages_are_errors() {
    let good = messages(&fixture("status_docked.response.bin"))[1].clone();
    let error = |body: &[u8]| Message::decode(body, KEY).unwrap_err().to_string();
    // Cut short anywhere, it's an error or an empty message, never a panic.
    for len in 0..good.len() {
        assert!(Message::decode(&good[..len], KEY).map_or(true, |m| m.payload.is_empty()));
    }
    let mut flipped = good.clone();
    flipped[100] ^= 1;
    assert!(error(&flipped).contains("checksum"));

    let with_crc = |mut body: Vec<u8>| {
        body.truncate(body.len() - 4);
        body.extend(crc32fast::hash(&body).to_be_bytes());
        body
    };
    let mut wrong_len = good.clone();
    wrong_len[18] ^= 1;
    assert!(error(&with_crc(wrong_len)).contains("payload length"));

    let mut l01 = good.clone();
    l01[..3].copy_from_slice(b"L01");
    assert!(error(&l01).contains("not 1.0"));

    let err = Message::decode(&good, "fedcba9876543210").unwrap_err();
    assert!(err.to_string().contains("key right"), "{err}");
}
