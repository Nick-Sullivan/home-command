//! What AWS IoT Core does at the edges the relay relies on, written down
//! the same way whatever is asked: real IoT Core (`hub remote observe`, on
//! the hub) or the fake the tests use (`hub/tests/support/fake_iot.rs`).
//!
//! Real IoT Core's answers are kept in
//! `hub/tests/fixtures/iot/observed.json`, and a test checks the fake gives
//! the same ones, so the fake can't drift from what was seen.
//!
//! Each step speaks MQTT 3.1.1 by hand over its own TLS connection, as
//! the certificate the hub's probe uses (a thing that's already
//! registered), so that every refusal and every way of closing shows up
//! instead of being hidden by an MQTT library's retries. Publishes go to
//! `hc/<hub>/t/<thing>/observe/x/up`: the policy allows them, but the hub's
//! subscription (`+/+/up`) doesn't match them, so the hub never sees them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::BytesMut;
use rumqttc::{
    ConnAck, Connect, ConnectReturnCode, Packet, PubAck, Publish, QoS, SubAck, Subscribe,
    SubscribeReasonCode,
};
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

/// AWS IoT's protocol name for MQTT with client certificates on port 443.
pub const ALPN: &[u8] = b"x-amzn-mqtt-ca";

/// IoT Core's largest message (its documented limit, 128 KB).
pub const MAX_MESSAGE: usize = 128 * 1024;

/// How long to wait for an answer before calling it silence.
const WAIT: Duration = Duration::from_secs(5);

pub type Identity = (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>);

/// Where IoT Core (or the fake) is, and how to trust it.
pub struct Target {
    pub host: String,
    pub port: u16,
    pub roots: RootCertStore,
}

pub struct Setup {
    pub target: Target,
    pub hub_id: String,
    /// A registered certificate (the probe's) and its thing name.
    pub thing: Identity,
    pub thing_name: String,
    /// A certificate from the hub CA that IoT Core has never seen, to see
    /// just-in-time provisioning. Real IoT Core keeps it as a new thing.
    pub new_certificate: Option<(Identity, String)>,
}

/// One step and what came back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub step: String,
    pub outcome: String,
    /// How long it took; not compared, as it differs run to run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_ms: Option<u64>,
    /// What else was seen that varies run to run; not compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Runs every step against `setup`'s target, in order.
pub async fn observe(setup: &Setup) -> Vec<Observation> {
    let mut seen = Vec::new();
    let mut note = |step: &str, outcome: String, started: Instant| {
        tracing::info!(step, %outcome, "observed");
        seen.push(Observation {
            step: step.into(),
            outcome,
            took_ms: Some(started.elapsed().as_millis() as u64),
            note: None,
        });
    };
    let thing = &setup.thing_name;
    let own_up = format!("hc/{}/t/{thing}/observe/x/up", setup.hub_id);
    let own_down = format!("hc/{}/t/{thing}/+/down", setup.hub_id);
    let other_up = format!("hc/{}/t/someone-else/observe/up", setup.hub_id);
    let other_down = format!("hc/{}/t/someone-else/+/down", setup.hub_id);

    // TLS itself.
    let t = Instant::now();
    note(
        "no client certificate",
        connect(&setup.target, None, true, thing).await.1,
        t,
    );
    let t = Instant::now();
    note(
        "no ALPN",
        connect(&setup.target, Some(&setup.thing), false, thing)
            .await
            .1,
        t,
    );

    // Who may connect.
    let t = Instant::now();
    note(
        "connect as its own thing",
        connect(&setup.target, Some(&setup.thing), true, thing)
            .await
            .1,
        t,
    );
    let t = Instant::now();
    note(
        "connect as another client id",
        connect(
            &setup.target,
            Some(&setup.thing),
            true,
            &format!("{thing}-other"),
        )
        .await
        .1,
        t,
    );

    // Subscribing and publishing, each on a fresh connection.
    for (step, packet) in [
        (
            "subscribe to its own replies",
            subscribe(&own_down, QoS::AtLeastOnce),
        ),
        ("subscribe at QoS 2", subscribe(&own_down, QoS::ExactlyOnce)),
        (
            "subscribe to another's replies",
            subscribe(&other_down, QoS::AtLeastOnce),
        ),
        ("publish to its own topic", publish(&own_up, 5)),
        ("publish at QoS 0", {
            let mut p = Publish::new(&own_up, QoS::AtMostOnce, vec![1u8; 5]);
            p.pkid = 0;
            Packet::Publish(p)
        }),
        ("publish to another's topic", publish(&other_up, 5)),
        ("publish the largest message", publish(&own_up, MAX_MESSAGE)),
        (
            "publish a larger message",
            publish(&own_up, MAX_MESSAGE + 1),
        ),
    ] {
        let t = Instant::now();
        let outcome = match connect(&setup.target, Some(&setup.thing), true, thing).await {
            (Some(mut conn), _) => {
                let answer = conn.ask(&packet).await;
                // Still connected afterwards?
                let after = if answer == "closed" || answer.starts_with("tls") {
                    String::new()
                } else {
                    format!(", then ping: {}", conn.ask(&Packet::PingReq).await)
                };
                format!("{answer}{after}")
            }
            (None, outcome) => format!("didn't connect: {outcome}"),
        };
        note(step, outcome, t);
    }

    // The same client id twice.
    let t = Instant::now();
    let outcome = match connect(&setup.target, Some(&setup.thing), true, thing).await {
        (Some(mut first), _) => {
            let (_second, second) = connect(&setup.target, Some(&setup.thing), true, thing).await;
            let first_then = first.next().await;
            format!("second: {second}; first: {first_then}")
        }
        (None, outcome) => format!("didn't connect: {outcome}"),
    };
    note("connect twice as the same client id", outcome, t);

    // Just-in-time provisioning: a new certificate's first connection, then
    // tries a second apart until one is let in.
    if let Some((identity, name)) = &setup.new_certificate {
        let t = Instant::now();
        let (_, first) = connect(&setup.target, Some(identity), true, name).await;
        // How many tries it takes varies with AWS's timing, so it's only a
        // note; the outcome says how a refused try ends and that one gets
        // in later.
        let mut outcome = format!("first: {first}");
        let mut let_in = None;
        for attempt in 2..=10 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let (_, again) = connect(&setup.target, Some(identity), true, name).await;
            if again == "connack accepted" {
                let_in = Some(attempt);
                outcome.push_str("; later: connack accepted");
                break;
            }
            if again != first {
                outcome.push_str(&format!("; then: {again}"));
            }
        }
        if let_in.is_none() {
            outcome.push_str("; never let in");
        }
        note("a new certificate's first connections", outcome, t);
        if let (Some(last), Some(attempt)) = (seen.last_mut(), let_in) {
            last.note = Some(format!("let in on try {attempt}, a second apart"));
        }
    }
    seen
}

/// Compares only steps and outcomes, not timings.
pub fn same(a: &[Observation], b: &[Observation]) -> bool {
    let strip = |o: &[Observation]| {
        o.iter()
            .map(|o| (o.step.clone(), o.outcome.clone()))
            .collect::<Vec<_>>()
    };
    strip(a) == strip(b)
}

fn subscribe(filter: &str, qos: QoS) -> Packet {
    let mut s = Subscribe::new(filter, qos);
    s.pkid = 1;
    Packet::Subscribe(s)
}

fn publish(topic: &str, size: usize) -> Packet {
    // A close frame's kind byte first, in case it ever reached a hub.
    let mut payload = vec![0u8; size];
    payload[0] = 1;
    let mut p = Publish::new(topic, QoS::AtLeastOnce, payload);
    p.pkid = 1;
    Packet::Publish(p)
}

/// TLS, then CONNECT as `client_id`. Gives the connection if IoT Core
/// accepted it, and what happened either way.
async fn connect(
    target: &Target,
    identity: Option<&Identity>,
    alpn: bool,
    client_id: &str,
) -> (Option<Conn>, String) {
    let mut conn = match Conn::open(target, identity, alpn).await {
        Ok(conn) => conn,
        Err(outcome) => return (None, outcome),
    };
    let mut connect = Connect::new(client_id);
    connect.keep_alive = 60;
    connect.clean_session = true;
    let answer = conn.ask(&Packet::Connect(connect)).await;
    if answer == "connack accepted" {
        (Some(conn), answer)
    } else {
        (None, answer)
    }
}

struct Conn {
    tls: TlsStream<TcpStream>,
    buf: BytesMut,
}

impl Conn {
    async fn open(
        target: &Target,
        identity: Option<&Identity>,
        alpn: bool,
    ) -> Result<Self, String> {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("tls setup: {e}"))?
            .with_root_certificates(target.roots.clone());
        let mut config = match identity {
            Some((chain, key)) => builder
                .with_client_auth_cert(chain.clone(), key.clone_key())
                .map_err(|e| format!("tls setup: {e}"))?,
            None => builder.with_no_client_auth(),
        };
        if alpn {
            config.alpn_protocols = vec![ALPN.to_vec()];
        }
        let tcp = tokio::time::timeout(
            WAIT,
            TcpStream::connect((target.host.as_str(), target.port)),
        )
        .await
        .map_err(|_| "tcp: no answer".to_string())?
        .map_err(|e| format!("tcp: {}", e.kind()))?;
        let name =
            ServerName::try_from(target.host.clone()).map_err(|e| format!("tls setup: {e}"))?;
        let tls = tokio::time::timeout(
            WAIT,
            TlsConnector::from(Arc::new(config)).connect(name, tcp),
        )
        .await
        .map_err(|_| "tls: no answer".to_string())?
        .map_err(|e| format!("tls: {}", io_outcome(&e)))?;
        Ok(Self {
            tls,
            buf: BytesMut::new(),
        })
    }

    /// Sends `packet` and says what came back.
    async fn ask(&mut self, packet: &Packet) -> String {
        let mut out = BytesMut::new();
        if let Err(e) = packet.write(&mut out, usize::MAX) {
            return format!("couldn't write: {e}");
        }
        if let Err(e) = self.tls.write_all(&out).await {
            return written_outcome(&e);
        }
        if let Err(e) = self.tls.flush().await {
            return written_outcome(&e);
        }
        self.next().await
    }

    /// The next packet, or how the connection ended, or silence.
    async fn next(&mut self) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            match Packet::read(&mut self.buf, usize::MAX) {
                Ok(packet) => return describe(&packet),
                Err(rumqttc::Error::InsufficientBytes(_)) => {}
                Err(e) => return format!("unreadable: {e}"),
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let mut chunk = [0u8; 4096];
            match tokio::time::timeout(left, self.tls.read(&mut chunk)).await {
                Err(_) => return "silence".into(),
                Ok(Ok(0)) => return "closed".into(),
                Ok(Ok(n)) => self.buf.extend_from_slice(&chunk[..n]),
                Ok(Err(e)) => return io_outcome(&e),
            }
        }
    }
}

fn describe(packet: &Packet) -> String {
    match packet {
        Packet::ConnAck(ConnAck { code, .. }) => match code {
            ConnectReturnCode::Success => "connack accepted".into(),
            other => format!("connack refused {other:?}"),
        },
        Packet::SubAck(SubAck { return_codes, .. }) => {
            let codes: Vec<String> = return_codes
                .iter()
                .map(|c| match c {
                    SubscribeReasonCode::Success(q) => format!("granted {}", *q as u8),
                    SubscribeReasonCode::Failure => "refused".into(),
                })
                .collect();
            format!("suback {}", codes.join(","))
        }
        Packet::PubAck(PubAck { .. }) => "puback".into(),
        Packet::PingResp => "pingresp".into(),
        Packet::Disconnect => "disconnect".into(),
        Packet::Publish(p) => format!("publish on {}", p.topic),
        other => format!("{other:?}"),
    }
}

/// A connection that ended while sending: often a reset, which is how a
/// close looks from the sender's side.
fn written_outcome(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset => "closed".into(),
        _ => io_outcome(e),
    }
}

fn io_outcome(e: &std::io::Error) -> String {
    if let Some(tls) = e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>()) {
        return match tls {
            rustls::Error::AlertReceived(alert) => format!("tls alert {alert:?}"),
            other => format!("tls error {other}"),
        };
    }
    match e.kind() {
        std::io::ErrorKind::UnexpectedEof
        | std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::BrokenPipe => "closed".into(),
        kind => format!("io {kind}"),
    }
}
