//! The phone's end of the relay, in Rust: for `hub remote probe` and the
//! tests. The app has its own in Kotlin (`HubRelay.kt`) that speaks the same
//! frames.
//!
//! [`RelayClient::open`] gives a byte stream to the hub's HTTPS listener;
//! do TLS over it as over a TCP connection.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::{mpsc, oneshot};
use tracing::debug;

use super::frame::{Frame, Kind, MAX_DATA, Reorder};

type Sessions = Arc<Mutex<HashMap<String, mpsc::Sender<Frame>>>>;

pub struct RelayClient {
    client: AsyncClient,
    hub_id: String,
    client_id: String,
    sessions: Sessions,
    next: AtomicU32,
    /// The MQTT loop, stopped when the client is dropped (otherwise it
    /// would log in again forever, under the same client id).
    eventloop: tokio::task::JoinHandle<()>,
}

impl Drop for RelayClient {
    fn drop(&mut self) {
        self.eventloop.abort();
    }
}

impl RelayClient {
    /// Connects as `client_id` and subscribes to its replies. With
    /// just-in-time provisioning, IoT Core drops a new certificate's
    /// connections while it registers it (its first two, a second apart, when
    /// last seen), so this tries `attempts` times, a second apart.
    pub async fn connect(
        options: MqttOptions,
        hub_id: &str,
        client_id: &str,
        attempts: u32,
    ) -> Result<Self> {
        let (client, mut eventloop) = AsyncClient::new(options, 64);
        let sessions: Sessions = Default::default();
        let (ready_tx, ready) = oneshot::channel::<Result<()>>();
        let filter = format!("hc/{hub_id}/t/{client_id}/+/down");
        let routes = sessions.clone();
        let subscriber = client.clone();
        let eventloop = tokio::spawn(async move {
            let mut ready_tx = Some(ready_tx);
            let mut failures = 0;
            loop {
                match eventloop.poll().await {
                    Ok(Event::Incoming(Packet::ConnAck(_))) => {
                        let _ = subscriber.subscribe(&filter, QoS::AtLeastOnce).await;
                    }
                    Ok(Event::Incoming(Packet::SubAck(_))) => {
                        if let Some(tx) = ready_tx.take() {
                            let _ = tx.send(Ok(()));
                        }
                    }
                    Ok(Event::Incoming(Packet::Publish(p))) => {
                        let session = p.topic.rsplit('/').nth(1).unwrap_or_default();
                        let route = routes.lock().expect("sessions").get(session).cloned();
                        if let (Some(route), Some(frame)) = (route, Frame::decode(&p.payload)) {
                            let _ = route.try_send(frame);
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        failures += 1;
                        debug!(%e, failures, "relay client connection failed");
                        if ready_tx.is_some() && failures >= attempts {
                            let _ = ready_tx
                                .take()
                                .expect("checked")
                                .send(Err(anyhow::anyhow!("{e}")));
                            return;
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        });
        tokio::time::timeout(Duration::from_secs(30), ready)
            .await
            .context("the relay didn't answer in 30 s")?
            .context("relay client stopped")?
            .context("connecting to the relay")?;
        Ok(Self {
            client,
            hub_id: hub_id.into(),
            client_id: client_id.into(),
            sessions,
            next: AtomicU32::new(0),
            eventloop,
        })
    }

    /// A new session: bytes written to the stream reach the hub's listener,
    /// and its replies can be read back. The stream ends when the hub
    /// closes the session.
    pub fn open(&self) -> DuplexStream {
        let session = format!("s{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (ours, theirs) = tokio::io::duplex(4 * MAX_DATA);
        let (tx, mut frames) = mpsc::channel(Reorder::LIMIT * 2);
        self.sessions
            .lock()
            .expect("sessions")
            .insert(session.clone(), tx);
        let topic = format!("hc/{}/t/{}/{session}/up", self.hub_id, self.client_id);
        let client = self.client.clone();
        let sessions = self.sessions.clone();
        tokio::spawn(async move {
            let (mut read, mut write) = tokio::io::split(ours);
            let mut reorder = Reorder::default();
            let mut next_out = 0u32;
            let mut buf = vec![0u8; MAX_DATA];
            let mut reading = true;
            loop {
                tokio::select! {
                    n = read.read(&mut buf), if reading => {
                        let frame = match n {
                            Ok(0) | Err(_) => {
                                reading = false;
                                Frame::close(next_out)
                            }
                            Ok(n) => Frame::data(next_out, Bytes::copy_from_slice(&buf[..n])),
                        };
                        next_out += 1;
                        if client
                            .publish_bytes(topic.clone(), QoS::AtLeastOnce, false, frame.encode())
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    frame = frames.recv() => {
                        let Some(frame) = frame else { break };
                        let Ok(ready) = reorder.push(frame) else { break };
                        let mut done = false;
                        for f in ready {
                            match f.kind {
                                Kind::Data => {
                                    if write.write_all(&f.data).await.is_err() {
                                        done = true;
                                    }
                                }
                                Kind::Close => done = true,
                            }
                        }
                        if done {
                            break;
                        }
                    }
                }
            }
            let _ = write.shutdown().await;
            sessions.lock().expect("sessions").remove(&session);
        });
        theirs
    }
}

/// A client certificate chain and its PKCS#8 key.
pub type Identity = (
    Vec<rustls::pki_types::CertificateDer<'static>>,
    rustls::pki_types::PrivateKeyDer<'static>,
);

/// One HTTPS request over `stream`, with TLS that trusts only `ca_der` and
/// shows `identity` if given; `body` is JSON if not empty. Returns the
/// status code and body. Plain HTTP/1.1 with `Connection: close`: enough
/// for a probe and the tests.
pub async fn request<S>(
    stream: S,
    ca_der: &[u8],
    identity: Option<Identity>,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Result<(u16, String)>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(rustls::pki_types::CertificateDer::from(ca_der.to_vec()))?;
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots);
    let config = match identity {
        Some((chain, key)) => builder.with_client_auth_cert(chain, key)?,
        None => builder.with_no_client_auth(),
    };
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    // The hub's certificate names hub.local; the CA is what identifies it.
    let name = rustls::pki_types::ServerName::try_from("hub.local")?;
    let mut tls = connector.connect(name, stream).await.context("TLS")?;
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: hub.local\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    if !body.is_empty() {
        head.push_str("Content-Type: application/json\r\n");
    }
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    tls.write_all(head.as_bytes()).await?;
    tls.write_all(body.as_bytes()).await?;
    tls.flush().await?;
    let mut reply = Vec::new();
    // The hub closes after replying; a TLS close without close_notify is
    // fine here, the body is complete.
    let _ = tls.read_to_end(&mut reply).await;
    let reply = String::from_utf8_lossy(&reply);
    let Some((head, body)) = reply.split_once("\r\n\r\n") else {
        bail!("no HTTP reply");
    };
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .context("bad HTTP status line")?;
    // axum sends fixed-length bodies for JSON; chunked would need decoding.
    Ok((status, body.to_string()))
}
