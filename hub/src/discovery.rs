//! Lets the app find the hub on the home network: the hub advertises
//! `_homecommand._tcp` over mDNS/DNS-SD (Bonjour) with its API port.
//!
//! Only addresses a phone on the Wi-Fi could reach are advertised. This
//! laptop also has Tailscale (100.64/10) and WSL/Hyper-V adapters, which are
//! left out; the app still checks each address it's given before using it.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};

use anyhow::{Context, Result, bail};
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use tracing::{info, warn};

pub const SERVICE_TYPE: &str = "_homecommand._tcp.local.";

/// Version of the app API this hub serves, so the app can tell. 2: HTTPS
/// with client certificates, and the `ca` record.
pub const API_VERSION: &str = "2";

/// Adapter names that are virtual networks a phone can't reach.
const VIRTUAL_ADAPTERS: &[&str] = &[
    "vethernet",
    "wsl",
    "hyper-v",
    "tailscale",
    "docker",
    "virtualbox",
    "vmware",
    "zerotier",
    "veth",
    "br-",
];

/// The IPv4 addresses worth advertising, from `(adapter name, address)`
/// pairs: private LAN ranges, on adapters that aren't virtual.
pub fn lan_addrs(interfaces: &[(String, IpAddr)]) -> Vec<Ipv4Addr> {
    let mut addrs: Vec<Ipv4Addr> = interfaces
        .iter()
        .filter(|(name, _)| {
            let name = name.to_ascii_lowercase();
            !VIRTUAL_ADAPTERS.iter().any(|v| name.contains(v))
        })
        .filter_map(|(_, ip)| match ip {
            IpAddr::V4(v4) if v4.is_private() => Some(*v4),
            _ => None,
        })
        .collect();
    addrs.sort();
    addrs.dedup();
    addrs
}

/// What the hub advertises. `name` is what the app shows; `ca` is the
/// fingerprint of the hub's CA, so a paired phone can tell its own hub.
pub fn service_info(name: &str, ca: &str, addrs: &[Ipv4Addr], port: u16) -> Result<ServiceInfo> {
    let host = format!("{}.local.", dns_label(name));
    let properties = HashMap::from([
        ("api".to_string(), API_VERSION.to_string()),
        ("name".to_string(), name.to_string()),
        ("ca".to_string(), ca.to_string()),
    ]);
    let ips: Vec<IpAddr> = addrs.iter().map(|a| IpAddr::V4(*a)).collect();
    ServiceInfo::new(SERVICE_TYPE, name, &host, ips.as_slice(), port, properties)
        .context("building the mDNS service record")
}

/// `My Hub!` → `my-hub`: a valid single DNS label for the host record.
fn dns_label(name: &str) -> String {
    let label: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let label = label.trim_matches('-');
    if label.is_empty() {
        "home-command-hub".into()
    } else {
        label.chars().take(63).collect()
    }
}

/// This computer's name, as a default hub name.
pub fn default_name() -> String {
    pick_name([
        std::env::var("COMPUTERNAME").ok(),
        std::env::var("HOSTNAME").ok(),
        // systemd services on Linux get no HOSTNAME variable.
        std::fs::read_to_string("/etc/hostname").ok(),
    ])
}

/// The first non-blank candidate, trimmed, or `Home hub`.
fn pick_name(candidates: impl IntoIterator<Item = Option<String>>) -> String {
    candidates
        .into_iter()
        .flatten()
        .map(|n| n.trim().to_string())
        .find(|n| !n.is_empty())
        .unwrap_or_else(|| "Home hub".into())
}

/// A running advertisement; withdrawn by [`Advertiser::stop`].
pub struct Advertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

/// This computer's addresses a phone on the Wi-Fi could reach.
pub fn local_lan_addrs() -> Result<Vec<Ipv4Addr>> {
    let interfaces: Vec<(String, IpAddr)> = if_addrs::get_if_addrs()
        .context("listing network adapters")?
        .into_iter()
        .filter(|i| !i.is_loopback() && i.is_oper_up())
        .map(|i| (i.name.clone(), i.ip()))
        .collect();
    let addrs = lan_addrs(&interfaces);
    if addrs.is_empty() {
        bail!("no LAN address (adapters: {interfaces:?})");
    }
    Ok(addrs)
}

impl Advertiser {
    /// Advertises `name` on `port` on every LAN adapter, with the hub CA's
    /// fingerprint `ca`.
    pub fn start(name: &str, ca: &str, port: u16) -> Result<Self> {
        let addrs = local_lan_addrs().context("nothing to advertise on")?;

        let daemon = ServiceDaemon::new().context("starting mDNS")?;
        // Only answer on the LAN adapters, so the phone never hears about
        // the Tailscale or WSL addresses.
        daemon.disable_interface(IfKind::All)?;
        daemon.enable_interface(
            addrs
                .iter()
                .map(|a| IfKind::Addr(IpAddr::V4(*a)))
                .collect::<Vec<_>>(),
        )?;
        let service = service_info(name, ca, &addrs, port)?;
        let fullname = service.get_fullname().to_string();
        daemon.register(service).context("advertising over mDNS")?;
        info!(%name, ?addrs, port, service = SERVICE_TYPE, "advertising");
        Ok(Self { daemon, fullname })
    }

    /// Withdraws the advertisement, so the app stops offering this hub.
    pub fn stop(self) {
        if let Ok(done) = self.daemon.unregister(&self.fullname) {
            // Wait briefly for the goodbye packets to go out.
            let _ = done.recv_timeout(std::time::Duration::from_secs(1));
        }
        if let Err(e) = self.daemon.shutdown() {
            warn!(%e, "mDNS shutdown");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(name: &str, ip: &str) -> (String, IpAddr) {
        (name.into(), ip.parse().unwrap())
    }

    #[test]
    fn only_real_lan_addresses_are_advertised() {
        // This laptop's adapters, as seen on 2026-11-29.
        let interfaces = [
            iface("Wi-Fi", "192.168.1.10"),
            iface("Tailscale", "100.64.0.1"),
            iface("vEthernet (WSL (Hyper-V firewall))", "172.20.0.1"),
            iface("Wi-Fi", "fe80::1"),
            iface("Ethernet", "10.0.0.5"),
            iface("Some VPN", "203.0.113.7"),
        ];
        assert_eq!(
            lan_addrs(&interfaces),
            ["10.0.0.5", "192.168.1.10"].map(|a| a.parse::<Ipv4Addr>().unwrap())
        );
    }

    #[test]
    fn the_record_carries_type_port_and_txt() {
        let addrs = ["192.168.1.10".parse().unwrap()];
        let info = service_info("LAPTOP", "ca-fingerprint", &addrs, 8443).unwrap();
        assert_eq!(info.get_type(), SERVICE_TYPE);
        assert_eq!(info.get_fullname(), "LAPTOP._homecommand._tcp.local.");
        assert_eq!(info.get_hostname(), "laptop.local.");
        assert_eq!(info.get_port(), 8443);
        assert_eq!(info.get_property_val_str("api"), Some("2"));
        assert_eq!(info.get_property_val_str("name"), Some("LAPTOP"));
        assert_eq!(info.get_property_val_str("ca"), Some("ca-fingerprint"));
    }

    #[test]
    fn host_labels_are_dns_safe() {
        assert_eq!(dns_label("Someone's Hub!"), "someone-s-hub");
        assert_eq!(dns_label("!!!"), "home-command-hub");
    }

    #[test]
    fn the_default_name_falls_back_to_etc_hostname() {
        let s = |v: &str| Some(v.to_string());
        assert_eq!(pick_name([s("LAPTOP"), None, None]), "LAPTOP");
        // Under systemd: no env vars, /etc/hostname ends in a newline.
        assert_eq!(pick_name([None, None, s("homehub\n")]), "homehub");
        assert_eq!(pick_name([s(" "), None, s("")]), "Home hub");
    }
}
