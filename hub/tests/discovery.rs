//! The hub's advertisement, seen by a separate mDNS browser on this machine,
//! as the app's browser sees it on the network. Uses the real LAN adapter
//! (multicast), so it needs one; it touches no other device.

use std::time::{Duration, Instant};

use hub::discovery::{Advertiser, SERVICE_TYPE};
use mdns_sd::{ServiceDaemon, ServiceEvent};

#[test]
fn a_browser_finds_the_hub_then_sees_it_go() {
    // Unique, so a hub running for real doesn't confuse the test.
    let name = format!("test-hub-{}", std::process::id());
    let advertiser = Advertiser::start(&name, "ca-fingerprint", 18080).expect("advertising");

    let browser = ServiceDaemon::new().unwrap();
    let events = browser.browse(SERVICE_TYPE).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let found = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(ServiceEvent::ServiceResolved(s)) if s.get_fullname().starts_with(&name) => {
                break s;
            }
            Ok(_) => continue,
            Err(_) => panic!("hub not found within 10s"),
        }
    };
    assert_eq!(found.get_port(), 18080);
    assert_eq!(found.get_property_val_str("api"), Some("2"));
    assert_eq!(found.get_property_val_str("ca"), Some("ca-fingerprint"));
    assert_eq!(found.get_property_val_str("name"), Some(name.as_str()));
    let addrs = found.get_addresses_v4();
    assert!(!addrs.is_empty());
    // Never the Tailscale (100.64/10) range.
    assert!(addrs.iter().all(|a| a.octets()[0] != 100), "{addrs:?}");

    // Stopping says goodbye, so the app drops the hub promptly.
    advertiser.stop();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(ServiceEvent::ServiceRemoved(_, full)) if full.starts_with(&name) => break,
            Ok(_) => continue,
            Err(_) => panic!("hub not withdrawn within 10s"),
        }
    }
    let _ = browser.shutdown();
}
