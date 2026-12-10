//! The Kasa codec and sysinfo parsing against the real HS110 captures in
//! `fixtures/kasa/driveway/`.

#[path = "support/fake_kasa.rs"]
mod fake_kasa;

use fake_kasa::fixture;
use hub::kasa::KasaError;
use hub::kasa::client::{decrypt, frame, method_reply};
use hub::kasa::plug::{SysInfo, parse_sysinfo};
use serde_json::{Value, json};

#[test]
fn our_request_is_byte_for_byte_the_captured_one() {
    // What `KasaClient::call("system", "get_sysinfo", {})` sends.
    let body = json!({ "system": { "get_sysinfo": {} } }).to_string();
    assert_eq!(frame(body.as_bytes()), fixture("sysinfo_off.request.bin"));
}

#[test]
fn the_reply_bytes_decode_to_the_json_fixture() {
    let wire = fixture("sysinfo_off.response.bin");
    let len = u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize;
    assert_eq!(wire.len(), 4 + len, "length prefix covers the whole reply");
    assert_eq!(decrypt(&wire[4..]), fixture("sysinfo_off.response.json"));
}

#[test]
fn sysinfo_of_the_hs110_with_the_lights_off() {
    let reply: Value = serde_json::from_slice(&fixture("sysinfo_off.response.json")).unwrap();
    let info = parse_sysinfo(&method_reply(&reply, "system", "get_sysinfo").unwrap()).unwrap();
    assert_eq!(
        info,
        SysInfo {
            model: Some("HS110(AU)".into()),
            hardware: Some("2.0".into()),
            firmware: Some("1.5.7 Build 191125 Rel.104256".into()),
            alias: Some("Driveway Lights".into()),
            on: false,
        }
    );
}

#[test]
fn the_real_switch_replies_and_the_lights_on() {
    for name in ["set_on.response.json", "set_off.response.json"] {
        let reply: Value = serde_json::from_slice(&fixture(name)).unwrap();
        assert!(method_reply(&reply, "system", "set_relay_state").is_ok());
    }
    let reply: Value = serde_json::from_slice(&fixture("sysinfo_on.response.json")).unwrap();
    let info = parse_sysinfo(&method_reply(&reply, "system", "get_sysinfo").unwrap()).unwrap();
    assert!(info.on);
}

#[test]
fn a_multi_outlet_plug_is_refused_plainly() {
    let strip = json!({ "model": "KP400(AU)", "children": [{"state": 1}, {"state": 0}] });
    let err = parse_sysinfo(&strip).unwrap_err();
    assert!(err.to_string().contains("several outlets"), "{err}");
}

#[test]
fn the_error_reply_is_a_device_error() {
    let reply: Value =
        serde_json::from_slice(&fixture("unknown_method.sample.response.json")).unwrap();
    assert!(matches!(
        method_reply(&reply, "system", "get_foo"),
        Err(KasaError::Device { code: -2, .. })
    ));
}
