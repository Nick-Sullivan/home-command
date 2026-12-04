//! Parsers against replies recorded from the real MSG100 in
//! `tests/fixtures/meross/garage/` (see the README there).

use std::time::Duration;

use hub::meross::client::{MerossError, parse_reply};
use hub::meross::door::{DoorState, Position, parse_state, parse_system_all, parse_travel};

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/meross/garage/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The JSON body of a recorded `curl -i` reply.
fn body(name: &str) -> String {
    let text = fixture(name);
    let (head, body) = text.split_once("\r\n\r\n").expect("headers then body");
    // Exactly what the device sends: HTTP/1.1, Connection: close, no length.
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert!(head.contains("Connection: close"), "{head}");
    assert!(!head.contains("Content-Length"), "{head}");
    body.to_string()
}

#[test]
fn system_all_gives_model_firmware_and_the_closed_door() {
    let payload = parse_reply(
        &body("system_all_closed.response.txt"),
        "Appliance.System.All",
        "GET",
    )
    .unwrap();
    let info = parse_system_all(&payload);
    assert_eq!(info.model.as_deref(), Some("msg100"));
    assert_eq!(info.hardware.as_deref(), Some("7.0.0"));
    assert_eq!(info.firmware.as_deref(), Some("7.1.2"));
    assert_eq!(
        info.uuid.as_deref(),
        Some("00000000000000000000000000000001")
    );
    assert_eq!(
        info.doors,
        [DoorState {
            channel: 0,
            position: Position::Closed,
            changed_at: 1795986084
        }]
    );
}

#[test]
fn garage_door_state_agrees() {
    let payload = parse_reply(
        &body("door_state_closed.response.txt"),
        "Appliance.GarageDoor.State",
        "GET",
    )
    .unwrap();
    let doors = parse_state(&payload);
    assert_eq!(doors.len(), 1);
    assert_eq!(doors[0].position, Position::Closed);
    assert_eq!(doors[0].changed_at, 1795986084);
}

#[test]
fn travel_times_are_thirty_seconds() {
    let payload = parse_reply(
        &body("door_config.response.txt"),
        "Appliance.GarageDoor.Config",
        "GET",
    )
    .unwrap();
    assert_eq!(
        parse_travel(&payload),
        Some((Duration::from_secs(30), Duration::from_secs(30)))
    );
}

#[test]
fn sign_error_is_a_key_error() {
    let err = parse_reply(
        &body("sign_error.response.txt"),
        "Appliance.System.All",
        "GET",
    )
    .unwrap_err();
    assert!(matches!(err, MerossError::Sign), "{err}");
}

#[test]
fn a_reply_to_something_else_is_rejected() {
    let err = parse_reply(
        &body("door_state_closed.response.txt"),
        "Appliance.System.All",
        "GET",
    )
    .unwrap_err();
    assert!(matches!(err, MerossError::Reply(_)), "{err}");
}

/// The real SETACK reports where the door was *before* the pulse, which is
/// why the driver polls rather than trusting it.
#[test]
fn set_ack_reports_the_position_before_the_pulse() {
    for (name, sent, before) in [
        ("set_open", 1, Position::Closed),
        ("set_close", 0, Position::Open),
    ] {
        let request: serde_json::Value =
            serde_json::from_str(&fixture(&format!("{name}.request.json"))).unwrap();
        assert_eq!(request["payload"]["state"]["open"], sent, "{name}");
        let payload = parse_reply(
            &body(&format!("{name}.response.txt")),
            "Appliance.GarageDoor.State",
            "SET",
        )
        .unwrap();
        assert_eq!(parse_state(&payload)[0].position, before, "{name}");
        assert_eq!(payload["state"]["execute"], 1, "{name}");
    }
}

#[test]
fn system_all_sees_the_open_door() {
    let payload = parse_reply(
        &body("system_all_open.response.txt"),
        "Appliance.System.All",
        "GET",
    )
    .unwrap();
    assert_eq!(
        parse_system_all(&payload).doors,
        [DoorState {
            channel: 0,
            position: Position::Open,
            changed_at: 1796356535
        }]
    );
}

#[test]
fn ability_lists_garage_door_namespaces() {
    let payload = parse_reply(
        &body("system_ability.response.txt"),
        "Appliance.System.Ability",
        "GET",
    )
    .unwrap();
    for ns in ["Appliance.GarageDoor.State", "Appliance.GarageDoor.Config"] {
        assert!(payload["ability"].get(ns).is_some(), "{ns}");
    }
}
