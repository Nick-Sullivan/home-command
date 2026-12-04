//! Parsers against recorded camera responses in `tests/fixtures/dahua/`.
//! `*.sample.*` files are written from Dahua's documented format; real
//! captures (via `dahua events --record`) should sit alongside them.

use hub::dahua::encode;
use hub::dahua::events::{DahuaEvent, StreamParser, boundary_from_content_type, parse_part};
use hub::dahua::info::DeviceInfo;

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/dahua/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A recording is the Content-Type line, then the raw stream bytes.
fn recording(name: &str) -> (String, Vec<u8>) {
    let bytes = fixture(name);
    let nl = bytes.iter().position(|&b| b == b'\n').unwrap();
    let content_type = String::from_utf8(bytes[..nl].to_vec()).unwrap();
    let boundary = boundary_from_content_type(&content_type).unwrap();
    (boundary, bytes[nl + 1..].to_vec())
}

fn parse_in_chunks(boundary: &str, stream: &[u8], chunk: usize) -> Vec<DahuaEvent> {
    let mut parser = StreamParser::new(boundary);
    stream
        .chunks(chunk)
        .flat_map(|c| parser.push(c))
        .flat_map(|part| parse_part(&part))
        .collect()
}

fn ev(code: &str, action: &str) -> DahuaEvent {
    DahuaEvent::Event {
        code: code.into(),
        action: action.into(),
        index: 0,
        data: None,
    }
}

#[test]
fn event_stream_sample_parses_in_order() {
    let (boundary, stream) = recording("event_stream.sample.bin");
    let events = parse_in_chunks(&boundary, &stream, stream.len());
    assert_eq!(events.len(), 5, "{events:#?}");
    assert_eq!(events[0], DahuaEvent::Heartbeat);
    assert_eq!(events[1], ev("VideoMotion", "Start"));
    let DahuaEvent::Event { code, data, .. } = &events[2] else {
        panic!("{:?}", events[2])
    };
    assert_eq!(code, "CrossLineDetection");
    assert!(
        data.as_deref()
            .unwrap()
            .contains("\"Direction\" : \"A->B\"")
    );
    assert_eq!(events[3], ev("VideoMotion", "Stop"));
    assert_eq!(events[4], DahuaEvent::Heartbeat);
}

#[test]
fn event_stream_parses_the_same_however_the_network_splits_it() {
    let (boundary, stream) = recording("event_stream.sample.bin");
    let whole = parse_in_chunks(&boundary, &stream, stream.len());
    // Includes splits inside the boundary, headers and Content-Length bodies.
    for chunk in [1, 2, 3, 7, 13, 64] {
        assert_eq!(
            parse_in_chunks(&boundary, &stream, chunk),
            whole,
            "chunk size {chunk}"
        );
    }
}

#[test]
fn parts_without_content_length_are_split_on_the_boundary() {
    let stream = b"--myboundary\r\nContent-Type: text/plain\r\n\r\nCode=VideoMotion;action=Start;index=1\r\n\r\n--myboundary\r\nContent-Type: text/plain\r\n\r\nHeartbeat\r\n--myboundary\r\n";
    let events = parse_in_chunks("myboundary", stream, 5);
    assert_eq!(
        events,
        vec![
            DahuaEvent::Event {
                code: "VideoMotion".into(),
                action: "Start".into(),
                index: 1,
                data: None
            },
            DahuaEvent::Heartbeat,
        ]
    );
}

#[test]
fn an_overstated_content_length_does_not_swallow_the_next_part() {
    let stream = b"--myboundary\r\nContent-Length: 500\r\n\r\nHeartbeat\r\n--myboundary\r\nContent-Length: 36\r\n\r\nCode=VideoMotion;action=Stop;index=0\r\n";
    let events = parse_in_chunks("myboundary", stream, stream.len());
    assert_eq!(
        events,
        vec![DahuaEvent::Heartbeat, ev("VideoMotion", "Stop")]
    );
}

#[test]
fn several_events_in_one_part() {
    let events = parse_part(
        "Code=VideoMotion;action=Start;index=0\r\nCode=VideoMotion;action=Start;index=1",
    );
    assert_eq!(events.len(), 2);
}

#[test]
fn device_info_sample() {
    let sys = String::from_utf8(fixture("system_info.sample.txt")).unwrap();
    let sw = String::from_utf8(fixture("software_version.sample.txt")).unwrap();
    let info = DeviceInfo::from_bodies(&sys, &sw);
    assert_eq!(info.device_type.as_deref(), Some("IPC-HDW2431T-AS-S2"));
    assert_eq!(info.serial.as_deref(), Some("ABCD1234567890"));
    assert_eq!(
        info.software_version.as_deref(),
        Some("2.800.0000000.25.R,build:2021-03-18")
    );
}

#[test]
fn encode_sample_reports_streams_and_flags_h265() {
    let body = String::from_utf8(fixture("encode.sample.txt")).unwrap();
    let streams = encode::parse(&body).streams;
    assert_eq!(streams.len(), 3, "{streams:#?}");

    let main = &streams[0];
    assert_eq!((main.subtype, main.name()), (0, "main"));
    assert_eq!(main.compression, "H.265");
    assert_eq!((main.width, main.height), (Some(2688), Some(1520)));
    assert!(main.is_h265() && main.enabled);

    let sub1 = &streams[1];
    assert_eq!(sub1.name(), "sub1");
    assert!(!sub1.is_h265() && sub1.enabled);
    assert_eq!(sub1.fps.as_deref(), Some("15"));

    assert!(!streams[2].enabled);
}

#[test]
fn channel_titles_sample_in_channel_order() {
    let body = String::from_utf8(fixture("channel_title.sample.txt")).unwrap();
    assert_eq!(
        hub::dahua::channels::parse(&body),
        vec![
            (1, "Garage".to_string()),
            (2, "Driveway".to_string()),
            (3, "Back Yard".to_string()),
            (11, "CAM 11".to_string()),
        ]
    );
}

// ---- Captured from the real NVR (192.168.1.20, firmware 3.203.0000.0) ----

fn nvr_text(name: &str) -> String {
    String::from_utf8(fixture(&format!("nvr/{name}"))).unwrap()
}

#[test]
fn nvr_device_info() {
    let info = DeviceInfo::from_bodies(
        &nvr_text("system_info.txt"),
        &nvr_text("software_version.txt"),
    );
    assert_eq!(info.device_type.as_deref(), Some("NVR"));
    assert_eq!(info.serial.as_deref(), Some("NVR000000000001"));
    assert_eq!(info.software_version.as_deref(), Some("3.203.0000.0"));
}

#[test]
fn nvr_channel_titles() {
    let titles = hub::dahua::channels::parse(&nvr_text("channel_title.txt"));
    assert_eq!(titles.len(), 16);
    assert_eq!(titles[0], (1, "Front".to_string()));
    assert_eq!(titles[2], (3, "Garage".to_string()));
    assert_eq!(titles[7], (8, "Water Feature".to_string()));
}

#[test]
fn nvr_encode_reads_past_channels_with_only_an_error_id() {
    let config = encode::parse(&nvr_text("encode.txt"));
    // Channels 4 and 6 (Alfresco, Shed) and empty slots 9-16 return only
    // `ErrorId=0`; parsing must not stop at channel 4.
    assert_eq!(
        config.unavailable.iter().map(|i| i + 1).collect::<Vec<_>>(),
        vec![4, 6, 9, 10, 11, 12, 13, 14, 15, 16]
    );
    let mains: Vec<_> = config
        .streams
        .iter()
        .filter(|s| s.subtype == 0)
        .map(|s| s.channel_index + 1)
        .collect();
    assert_eq!(mains, vec![1, 2, 3, 5, 7, 8]);
    assert!(config.streams.iter().all(|s| !s.is_h265()));

    let front_main = &config.streams[0];
    assert_eq!(
        (front_main.width, front_main.height),
        (Some(2688), Some(1520))
    );
}
