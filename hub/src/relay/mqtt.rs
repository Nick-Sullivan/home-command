//! The hub's connection to the relay: one MQTT connection to AWS IoT Core,
//! kept open, that carries [`super::tunnel`]'s frames.
//!
//! Topics, per hub (`<hub>` is [`crate::pairing::HubCa::id`]):
//! - `hc/<hub>/t/<client>/<session>/up`: phone to hub. The hub subscribes to
//!   all of them.
//! - `hc/<hub>/t/<client>/<session>/down`: hub to phone.
//!
//! `<client>` is the phone's MQTT client id, which IoT Core's policy ties to
//! the phone's certificate, so one phone can't read another's replies.
//!
//! A clean session each time: nothing queues for the hub while it's
//! offline, so nothing old arrives when it's back.

use std::sync::Arc;
use std::time::Duration;

use rumqttc::{
    AsyncClient, Event, MqttOptions, Packet, QoS, SubscribeReasonCode, TlsConfiguration, Transport,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use super::frame::MAX_DATA;
use super::observe::ALPN;
use super::tunnel::{self, Incoming, Outgoing, SessionKey, TunnelOptions};
use crate::events::{EventBus, HubEvent};

/// The device name the relay's online/offline events use, as on the status
/// page.
pub const DEVICE: &str = "relay";

/// Room for a full frame plus MQTT's own header.
const MAX_PACKET: usize = MAX_DATA + 1024;

/// The topic every phone's frames arrive on.
pub fn up_filter(hub_id: &str) -> String {
    format!("hc/{hub_id}/t/+/+/up")
}

fn down_topic(hub_id: &str, key: &SessionKey) -> String {
    format!("hc/{hub_id}/t/{}/{}/down", key.client, key.session)
}

/// The session an `up` topic belongs to, if it's one of this hub's.
fn parse_up(hub_id: &str, topic: &str) -> Option<SessionKey> {
    let parts: Vec<&str> = topic.split('/').collect();
    match parts[..] {
        ["hc", hub, "t", client, session, "up"]
            if hub == hub_id && !client.is_empty() && !session.is_empty() =>
        {
            Some(SessionKey {
                client: client.into(),
                session: session.into(),
            })
        }
        _ => None,
    }
}

/// MQTT options for AWS IoT: TLS with the hub's relay certificate on
/// `port` (443 with ALPN, or 8883).
pub fn aws_options(
    endpoint: &str,
    port: u16,
    client_id: &str,
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> anyhow::Result<MqttOptions> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    tls_options(endpoint, port, port == 443, roots, client_id, chain, key)
}

/// MQTT over TLS to `host`, trusting `roots`, with IoT Core's ALPN if
/// `alpn`: [`aws_options`], or the tests' fake IoT Core.
pub fn tls_options(
    host: &str,
    port: u16,
    alpn: bool,
    roots: rustls::RootCertStore,
    client_id: &str,
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> anyhow::Result<MqttOptions> {
    // ring, as everywhere else in the hub.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_client_auth_cert(chain, key)?;
    if alpn {
        tls.alpn_protocols = vec![ALPN.to_vec()];
    }
    let mut options = MqttOptions::new(client_id, host, port);
    options.set_transport(Transport::tls_with_config(TlsConfiguration::Rustls(
        Arc::new(tls),
    )));
    Ok(configure(options))
}

/// The settings every relay connection uses, whatever its transport.
pub fn configure(mut options: MqttOptions) -> MqttOptions {
    options.set_keep_alive(Duration::from_secs(60));
    options.set_clean_session(true);
    options.set_max_packet_size(MAX_PACKET, MAX_PACKET);
    options
}

/// Keeps the relay connected and the tunnel running, until the runtime
/// stops. Publishes [`DEVICE`] online/offline on `bus`.
pub async fn run(hub_id: String, options: MqttOptions, tunnel: TunnelOptions, bus: EventBus) {
    let (client, mut eventloop) = AsyncClient::new(options, 64);
    let (incoming_tx, incoming_rx) = mpsc::channel::<Incoming>(256);
    let (outgoing_tx, mut outgoing_rx) = mpsc::channel::<Outgoing>(256);
    tokio::spawn(tunnel::run(incoming_rx, outgoing_tx, tunnel));

    let publisher = client.clone();
    let hub = hub_id.clone();
    tokio::spawn(async move {
        while let Some(out) = outgoing_rx.recv().await {
            let topic = down_topic(&hub, &out.key);
            // Waits only for the event loop to take it; if the connection
            // is down, the frame is lost and the session times out.
            if let Err(e) = publisher
                .publish_bytes(topic, QoS::AtLeastOnce, false, out.frame.encode())
                .await
            {
                debug!(%e, "relay publish failed");
            }
        }
    });

    let mut online = false;
    // Logged in, waiting for the SUBACK.
    let mut subscribing = false;
    let mut backoff = Duration::from_secs(1);
    loop {
        match eventloop.poll().await {
            Ok(Event::Incoming(Packet::ConnAck(_))) => {
                // A clean session forgets subscriptions: subscribe each time.
                subscribing = true;
                if let Err(e) = client.subscribe(up_filter(&hub_id), QoS::AtLeastOnce).await {
                    warn!(%e, "relay subscribe failed");
                }
            }
            Ok(Event::Incoming(Packet::SubAck(ack)))
                if ack.return_codes.contains(&SubscribeReasonCode::Failure) =>
            {
                // Other brokers answer a refusal like this; IoT Core closes
                // the connection instead (below).
                subscribing = false;
                warn!(filter = %up_filter(&hub_id), "the relay refused the hub's subscription (check its IoT policy)");
                bus.publish(HubEvent::DeviceOffline {
                    device: DEVICE.into(),
                    reason: "subscription refused".into(),
                });
                online = false;
            }
            // Online once phones' frames can arrive.
            Ok(Event::Incoming(Packet::SubAck(_))) => {
                info!(hub = %hub_id, "relay connected");
                subscribing = false;
                online = true;
                backoff = Duration::from_secs(1);
                bus.publish(HubEvent::DeviceOnline {
                    device: DEVICE.into(),
                });
            }
            Ok(Event::Incoming(Packet::Publish(p))) => {
                let Some(key) = parse_up(&hub_id, &p.topic) else {
                    debug!(topic = %p.topic, "relay message on an unexpected topic");
                    continue;
                };
                if incoming_tx
                    .send(Incoming {
                        key,
                        payload: p.payload,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Ok(_) => {}
            Err(e) => {
                if online {
                    warn!(%e, "relay disconnected");
                    bus.publish(HubEvent::DeviceOffline {
                        device: DEVICE.into(),
                        reason: e.to_string(),
                    });
                    online = false;
                } else if subscribing {
                    // How IoT Core refuses a subscription: it closes the
                    // connection, with no SUBACK.
                    warn!(%e, filter = %up_filter(&hub_id), "the relay closed the connection when the hub subscribed (check its IoT policy)");
                } else {
                    debug!(%e, retry_in = ?backoff, "relay connect failed");
                }
                subscribing = false;
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_topics_are_parsed_for_this_hub_only() {
        assert_eq!(
            parse_up("abc", "hc/abc/t/phone1/s1/up"),
            Some(SessionKey {
                client: "phone1".into(),
                session: "s1".into()
            })
        );
        for other in [
            "hc/xyz/t/phone1/s1/up",
            "hc/abc/t/phone1/s1/down",
            "hc/abc/t/phone1/up",
            "hc/abc/t//s1/up",
            "hc/abc/t/phone1/s1/up/more",
        ] {
            assert_eq!(parse_up("abc", other), None, "{other}");
        }
    }

    #[test]
    fn replies_go_to_the_sessions_down_topic() {
        let key = SessionKey {
            client: "phone1".into(),
            session: "s1".into(),
        };
        assert_eq!(down_topic("abc", &key), "hc/abc/t/phone1/s1/down");
        assert_eq!(up_filter("abc"), "hc/abc/t/+/+/up");
    }
}
