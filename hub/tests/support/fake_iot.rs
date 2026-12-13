//! A fake AWS IoT Core on localhost, for the relay's tests: MQTT 3.1.1 over
//! TLS with client certificates, on a port that behaves like IoT Core's 443
//! (ALPN `x-amzn-mqtt-ca`).
//!
//! It copies what real IoT Core was seen doing, as recorded by
//! `hub remote observe` in `fixtures/iot/observed.json`; a test runs the same
//! steps against the fake and needs the same answers. What it copies:
//! - TLS goes through without a client certificate, but CONNECT then gets
//!   the connection closed. A certificate from an unknown CA fails TLS.
//! - Without the ALPN, nothing answers (443 is HTTPS then).
//! - Just-in-time provisioning: a new certificate from a CA registered with
//!   it gets a thing named after its id (the hex SHA-256 of its DER) and
//!   the phone policy. Its connections are dropped until that's done, which
//!   took about two seconds (its first two tries, a second apart).
//! - The policies are the ones Terraform gives AWS, read from
//!   `terraform/remote/policies/`, evaluated with IoT's variables and `*`
//!   wildcards (MQTT's `+` and `#` are plain characters to a policy).
//! - Connecting a second time with a client id drops the first connection.
//! - The largest message is 128 KB; QoS 2 isn't supported.
//! - Every refusal closes the connection, with no answer: connecting as a
//!   client id the policy doesn't allow, subscribing or publishing where it
//!   doesn't (no SUBACK failure code), QoS 2, or a message too large.
//!
//! What IoT Core only documents, so the fake does it only when asked
//! ([`Options::chaos`]): delivering a QoS 1 message twice, or out of order.

#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::BytesMut;
use hub::relay::observe::{ALPN, MAX_MESSAGE};
use rumqttc::{
    ConnAck, ConnectReturnCode, Packet, PubAck, Publish, QoS, SubAck, SubscribeReasonCode,
};
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::WebPkiClientVerifier;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

/// The account the fake's policies are filled in with.
const IOT_ARN: &str = "arn:aws:iot:ap-southeast-2:000000000000";

/// How long a new certificate takes to register, its connections dropped
/// meanwhile (real IoT Core: a little under two seconds).
const REGISTRATION: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Default)]
pub struct Options {
    /// Deliver some QoS 1 messages twice and some out of order, as IoT
    /// Core's documentation says it may. From this seed, so a failure
    /// repeats.
    pub chaos: Option<u64>,
}

/// Which of Terraform's policies.
#[derive(Clone, Copy)]
pub enum Policy {
    Hub,
    Phone,
}

pub struct FakeIot {
    pub addr: SocketAddr,
    /// Trusts the fake's own server certificate (for `127.0.0.1`).
    pub roots: RootCertStore,
    /// The same, as PEM, for clients outside Rust (the app's tests).
    pub server_ca_pem: String,
    state: Arc<State>,
}

struct State {
    hub_id: String,
    options: Options,
    /// Certificate id to what's registered for it.
    certificates: Mutex<HashMap<String, Registered>>,
    /// Connected clients, by client id.
    clients: Mutex<HashMap<String, Client>>,
    next_connection: AtomicU64,
}

#[derive(Clone)]
struct Registered {
    thing: String,
    policy: Value,
    /// Until then its connections are still dropped (just-in-time
    /// provisioning).
    ready_at: Instant,
}

struct Client {
    connection: u64,
    out: mpsc::UnboundedSender<Packet>,
    kick: Arc<Notify>,
    /// Granted filters.
    subscriptions: Vec<String>,
    vars: Vars,
    policy: Value,
}

/// IoT's policy variables for one connection.
#[derive(Clone)]
struct Vars {
    client_id: String,
    /// `iot:Connection.Thing.ThingName`: the client id, when a thing by
    /// that name is attached to the certificate.
    thing_name: String,
    attached: bool,
}

impl FakeIot {
    /// IoT Core for the hub `hub_id`, with its CA `hub_ca_der` registered
    /// for just-in-time provisioning (as `terraform/remote/iot.tf` does).
    pub async fn start(hub_id: &str, hub_ca_der: &[u8], options: Options) -> Self {
        let (server_ca_pem, server_config) = server_config(hub_ca_der);
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(
                rustls::pki_types::pem::PemObject::from_pem_slice(server_ca_pem.as_bytes())
                    .map(|c: CertificateDer| c.to_vec())
                    .unwrap(),
            ))
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(State {
            hub_id: hub_id.into(),
            options,
            certificates: Default::default(),
            clients: Default::default(),
            next_connection: AtomicU64::new(1),
        });
        let acceptor = TlsAcceptor::from(Arc::new(server_config));
        let serving = state.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                tokio::spawn(serving.clone().serve(tcp, acceptor.clone()));
            }
        });
        Self {
            addr,
            roots,
            server_ca_pem,
            state,
        }
    }

    /// Registers a certificate as `thing` with `policy`, active: what
    /// Terraform does for the hub's relay certificate.
    pub fn register(&self, cert_der: &[u8], thing: &str, policy: Policy) {
        self.state.certificates.lock().unwrap().insert(
            hub::relay::certs::thing_name(cert_der),
            Registered {
                thing: thing.into(),
                policy: self.state.policy(policy),
                ready_at: Instant::now(),
            },
        );
    }

    /// The things registered so far (by Terraform or on first connection).
    pub fn things(&self) -> Vec<String> {
        let mut things: Vec<String> = self
            .state
            .certificates
            .lock()
            .unwrap()
            .values()
            .map(|r| r.thing.clone())
            .collect();
        things.sort();
        things
    }

    /// Whether `client_id` is connected.
    pub fn connected(&self, client_id: &str) -> bool {
        self.state.clients.lock().unwrap().contains_key(client_id)
    }

    /// `client_id`'s current connection (a number that changes each time
    /// it logs in) and the filters it has subscribed to on it.
    pub fn session(&self, client_id: &str) -> Option<(u64, Vec<String>)> {
        self.state
            .clients
            .lock()
            .unwrap()
            .get(client_id)
            .map(|c| (c.connection, c.subscriptions.clone()))
    }

    /// Drops `client_id`'s connection, as IoT Core does now and then.
    pub fn drop_client(&self, client_id: &str) {
        if let Some(c) = self.state.clients.lock().unwrap().get(client_id) {
            c.kick.notify_one();
        }
    }
}

/// The fake's own CA and server certificate, and a TLS config that needs a
/// client certificate from the hub CA and offers IoT Core's ALPN.
fn server_config(hub_ca_der: &[u8]) -> (String, rustls::ServerConfig) {
    let ca_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Fake IoT Core CA");
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::new(ca_params, ca_key);

    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.subject_alt_names = vec![rcgen::SanType::IpAddress([127, 0, 0, 1].into())];
    let cert = params.signed_by(&key, &issuer).unwrap();

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut client_roots = RootCertStore::empty();
    client_roots
        .add(CertificateDer::from(hub_ca_der.to_vec()))
        .unwrap();
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(client_roots), provider.clone())
            .allow_unauthenticated()
            .build()
            .unwrap();
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![cert.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
        .unwrap();
    config.alpn_protocols = vec![ALPN.to_vec()];
    (ca.pem(), config)
}

impl State {
    /// One of Terraform's policy templates, filled in for this hub.
    fn policy(&self, which: Policy) -> Value {
        let file = match which {
            Policy::Hub => "hub.json.tftpl",
            Policy::Phone => "phone.json.tftpl",
        };
        let path = format!(
            "{}/../terraform/remote/policies/{file}",
            env!("CARGO_MANIFEST_DIR")
        );
        let template = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let text = template
            .replace("${iot_arn}", IOT_ARN)
            .replace("${topics}", &format!("hc/{}/t", self.hub_id))
            .replace("${hub_thing}", &hub::relay::certs::client_id(&self.hub_id))
            // Terraform's escape for IoT's own variables.
            .replace("$${", "${");
        assert!(
            !text.contains("${") || text.contains("${iot:"),
            "{path}: a template variable the fake doesn't fill in"
        );
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    async fn serve(self: Arc<Self>, tcp: TcpStream, acceptor: TlsAcceptor) {
        // A certificate from an unknown CA fails here, in TLS.
        let Ok(mut tls) = acceptor.accept(tcp).await else {
            return;
        };
        let (_, conn) = tls.get_ref();
        if conn.alpn_protocol() != Some(ALPN) {
            // Without the ALPN, 443 isn't MQTT: nothing answers.
            let mut sink = [0u8; 4096];
            while let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_secs(60), tls.read(&mut sink)).await
                && n > 0
            {}
            return;
        }
        let Some(cert) = conn
            .peer_certificates()
            .and_then(|c| c.first())
            .map(|c| c.to_vec())
        else {
            // No certificate: closed once CONNECT arrives.
            let mut first = [0u8; 1];
            let _ = tokio::time::timeout(Duration::from_secs(10), tls.read(&mut first)).await;
            return;
        };
        let id = hub::relay::certs::thing_name(&cert);
        let registered = self.certificates.lock().unwrap().get(&id).cloned();
        let Some(registered) = registered else {
            // Just-in-time provisioning: register it, and drop this
            // connection.
            self.certificates.lock().unwrap().insert(
                id.clone(),
                Registered {
                    thing: id,
                    policy: self.policy(Policy::Phone),
                    ready_at: Instant::now() + REGISTRATION,
                },
            );
            return;
        };
        if Instant::now() < registered.ready_at {
            // Still registering.
            return;
        }
        self.serve_mqtt(tls, registered).await;
    }

    async fn serve_mqtt(self: Arc<Self>, tls: TlsStream<TcpStream>, registered: Registered) {
        let (read, write) = tokio::io::split(tls);
        let mut reader = Reader {
            read,
            buf: BytesMut::new(),
        };
        let (out, outgoing) = mpsc::unbounded_channel::<Packet>();
        tokio::spawn(write_loop(write, outgoing, self.options.chaos));

        let Some(Packet::Connect(connect)) = reader.next(Duration::from_secs(10)).await else {
            return;
        };
        let attached = connect.client_id == registered.thing;
        let vars = Vars {
            client_id: connect.client_id.clone(),
            thing_name: if attached {
                registered.thing.clone()
            } else {
                connect.client_id.clone()
            },
            attached,
        };
        let resource = format!("{IOT_ARN}:client/{}", connect.client_id);
        if !allowed(&registered.policy, "iot:Connect", &resource, &vars) {
            // Refused: closed without a CONNACK.
            return;
        }
        let connection = self.next_connection.fetch_add(1, Ordering::Relaxed);
        let kick = Arc::new(Notify::new());
        let previous = self.clients.lock().unwrap().insert(
            connect.client_id.clone(),
            Client {
                connection,
                out: out.clone(),
                kick: kick.clone(),
                subscriptions: Vec::new(),
                vars: vars.clone(),
                policy: registered.policy.clone(),
            },
        );
        // The same client id again: the older connection goes.
        if let Some(previous) = previous {
            previous.kick.notify_one();
        }
        let _ = out.send(Packet::ConnAck(ConnAck::new(
            ConnectReturnCode::Success,
            false,
        )));

        // IoT Core closes a connection silent for 1.5 keep-alives.
        let silence = if connect.keep_alive == 0 {
            Duration::from_secs(24 * 60 * 60)
        } else {
            Duration::from_millis(u64::from(connect.keep_alive) * 1500)
        };
        loop {
            let packet = tokio::select! {
                p = reader.next(silence) => p,
                _ = kick.notified() => None,
            };
            let Some(packet) = packet else { break };
            match packet {
                Packet::Subscribe(s) => {
                    let refused = s.filters.iter().any(|f| {
                        let resource = format!("{IOT_ARN}:topicfilter/{}", f.path);
                        f.qos == QoS::ExactlyOnce
                            || !allowed(&registered.policy, "iot:Subscribe", &resource, &vars)
                    });
                    if refused {
                        // No SUBACK with a failure code: the connection is
                        // closed.
                        break;
                    }
                    let mut codes = Vec::new();
                    for f in &s.filters {
                        codes.push(SubscribeReasonCode::Success(f.qos));
                        if let Some(c) = self.clients.lock().unwrap().get_mut(&connect.client_id) {
                            c.subscriptions.push(f.path.clone());
                        }
                    }
                    let _ = out.send(Packet::SubAck(SubAck::new(s.pkid, codes)));
                }
                Packet::Publish(p) => {
                    let resource = format!("{IOT_ARN}:topic/{}", p.topic);
                    if p.payload.len() > MAX_MESSAGE
                        || p.qos == QoS::ExactlyOnce
                        || !allowed(&registered.policy, "iot:Publish", &resource, &vars)
                    {
                        // Refused: the connection is closed.
                        break;
                    }
                    if p.qos == QoS::AtLeastOnce {
                        let _ = out.send(Packet::PubAck(PubAck::new(p.pkid)));
                    }
                    self.route(&p);
                }
                Packet::PingReq => {
                    let _ = out.send(Packet::PingResp);
                }
                Packet::Disconnect => break,
                // PUBACKs for what it delivered; nothing is resent.
                _ => {}
            }
        }
        let mut clients = self.clients.lock().unwrap();
        if clients
            .get(&connect.client_id)
            .is_some_and(|c| c.connection == connection)
        {
            clients.remove(&connect.client_id);
        }
        // Dropping `out` ends the writer, which closes the connection.
    }

    /// Delivers to every subscription that matches and may receive it.
    fn route(&self, p: &Publish) {
        let resource = format!("{IOT_ARN}:topic/{}", p.topic);
        for client in self.clients.lock().unwrap().values() {
            if !client
                .subscriptions
                .iter()
                .any(|f| filter_matches(f, &p.topic))
            {
                continue;
            }
            if !allowed(&client.policy, "iot:Receive", &resource, &client.vars) {
                continue;
            }
            let mut copy = Publish::new(&p.topic, p.qos, p.payload.clone());
            copy.pkid = 0;
            let _ = client.out.send(Packet::Publish(copy));
        }
    }
}

struct Reader {
    read: ReadHalf<TlsStream<TcpStream>>,
    buf: BytesMut,
}

impl Reader {
    /// The next packet; `None` if the connection ended, broke the protocol,
    /// or stayed silent for `silence`.
    async fn next(&mut self, silence: Duration) -> Option<Packet> {
        loop {
            match Packet::read(&mut self.buf, usize::MAX) {
                Ok(p) => return Some(p),
                Err(rumqttc::Error::InsufficientBytes(_)) => {}
                Err(_) => return None,
            }
            let mut chunk = [0u8; 16 * 1024];
            match tokio::time::timeout(silence, self.read.read(&mut chunk)).await {
                Ok(Ok(n)) if n > 0 => self.buf.extend_from_slice(&chunk[..n]),
                _ => return None,
            }
        }
    }
}

/// Writes what the connection sends, numbering QoS 1 deliveries; with
/// chaos, repeats some and holds others back behind the next.
async fn write_loop(
    mut write: WriteHalf<TlsStream<TcpStream>>,
    mut outgoing: mpsc::UnboundedReceiver<Packet>,
    chaos: Option<u64>,
) {
    let mut pkid: u16 = 0;
    let mut rng = chaos.map(|seed| seed | 1);
    let mut held: Option<Packet> = None;
    loop {
        let next = if held.is_some() {
            // A held message goes out after the next one, or soon anyway.
            match tokio::time::timeout(Duration::from_millis(20), outgoing.recv()).await {
                Ok(p) => p,
                Err(_) => {
                    let mut bytes = BytesMut::new();
                    held.take().unwrap().write(&mut bytes, usize::MAX).unwrap();
                    if write.write_all(&bytes).await.is_err() || write.flush().await.is_err() {
                        return;
                    }
                    continue;
                }
            }
        } else {
            outgoing.recv().await
        };
        let Some(mut packet) = next else { break };
        let mut copies = 1;
        if let Packet::Publish(p) = &mut packet
            && p.qos == QoS::AtLeastOnce
        {
            pkid = pkid % u16::MAX + 1;
            p.pkid = pkid;
            if let Some(state) = rng.as_mut() {
                match xorshift(state) % 4 {
                    0 => copies = 2,
                    1 if held.is_none() => {
                        held = Some(packet);
                        continue;
                    }
                    _ => {}
                }
            }
        }
        let mut bytes = BytesMut::new();
        packet.write(&mut bytes, usize::MAX).unwrap();
        if let Some(h) = held.take() {
            h.write(&mut bytes, usize::MAX).unwrap();
        }
        for _ in 0..copies {
            if write.write_all(&bytes).await.is_err() || write.flush().await.is_err() {
                return;
            }
        }
    }
    let _ = write.shutdown().await;
}

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// Whether `policy` lets `action` on `resource`: some Allow matches and no
/// Deny does.
fn allowed(policy: &Value, action: &str, resource: &str, vars: &Vars) -> bool {
    let mut allow = false;
    for statement in policy["Statement"].as_array().expect("Statement") {
        let matches = |key: &str, value: &str| {
            list(&statement[key])
                .iter()
                .any(|pattern| glob(&substitute(pattern, vars), value))
        };
        if !matches("Action", action) || !matches("Resource", resource) {
            continue;
        }
        if !conditions_hold(&statement["Condition"], vars) {
            continue;
        }
        match statement["Effect"].as_str() {
            Some("Allow") => allow = true,
            Some("Deny") => return false,
            other => panic!("policy Effect {other:?}"),
        }
    }
    allow
}

fn list(value: &Value) -> Vec<String> {
    match value {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a
            .iter()
            .map(|v| v.as_str().expect("a string").to_string())
            .collect(),
        other => panic!("policy field {other}"),
    }
}

/// Only the condition Terraform's policies use; anything else is a test
/// failure, so the fake never quietly ignores one.
fn conditions_hold(condition: &Value, vars: &Vars) -> bool {
    let Some(condition) = condition.as_object() else {
        return true;
    };
    for (operator, tests) in condition {
        for (key, want) in tests.as_object().expect("condition") {
            match (operator.as_str(), key.as_str()) {
                ("Bool", "iot:Connection.Thing.IsAttached") => {
                    if want.as_str() != Some(if vars.attached { "true" } else { "false" }) {
                        return false;
                    }
                }
                other => panic!("the fake doesn't know the condition {other:?}"),
            }
        }
    }
    true
}

fn substitute(pattern: &str, vars: &Vars) -> String {
    let text = pattern
        .replace("${iot:Connection.Thing.ThingName}", &vars.thing_name)
        .replace("${iot:ClientId}", &vars.client_id);
    assert!(
        !text.contains("${"),
        "the fake doesn't know a variable in {pattern}"
    );
    text
}

/// IoT policy wildcards: `*` any run of characters, `?` any one.
fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// MQTT topic filters: `+` one level, `#` the rest.
fn filter_matches(filter: &str, topic: &str) -> bool {
    let mut levels = topic.split('/');
    for f in filter.split('/') {
        match (f, levels.next()) {
            ("#", _) => return true,
            ("+", Some(_)) => {}
            (f, Some(t)) if f == t => {}
            _ => return false,
        }
    }
    levels.next().is_none()
}

#[test]
fn wildcards() {
    assert!(glob("a/*/up", "a/b/c/up"));
    assert!(glob("a/+/down", "a/+/down"));
    assert!(!glob("a/+/down", "a/x/down"));
    assert!(glob("*", ""));
    assert!(filter_matches("hc/h/t/+/+/up", "hc/h/t/p/s/up"));
    assert!(!filter_matches("hc/h/t/+/+/up", "hc/h/t/p/observe/x/up"));
    assert!(filter_matches("a/#", "a/b/c"));
}
