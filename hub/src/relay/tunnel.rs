//! The hub's end of the relay's tunnels: each session a phone opens becomes
//! a TCP connection to the hub's own HTTPS listener, with bytes copied both
//! ways as [`Frame`]s.
//!
//! The tunnel never looks inside: the phone does TLS with its certificate
//! straight to the listener, so pairing and revocation work as on the LAN,
//! and the relay only ever carries ciphertext.
//!
//! This part knows nothing of MQTT; [`super::mqtt`] feeds it [`Incoming`]
//! frames and sends its [`Outgoing`] ones.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::frame::{Frame, Kind, MAX_DATA, Reorder};

/// One session: the phone's MQTT client id and its name for the session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub client: String,
    pub session: String,
}

/// A frame from a phone.
#[derive(Debug)]
pub struct Incoming {
    pub key: SessionKey,
    pub payload: Bytes,
}

/// A frame for a phone.
#[derive(Debug)]
pub struct Outgoing {
    pub key: SessionKey,
    pub frame: Frame,
}

#[derive(Debug, Clone)]
pub struct TunnelOptions {
    /// The hub's HTTPS listener, on localhost.
    pub target: SocketAddr,
    /// A session with no traffic either way for this long is closed.
    pub idle: Duration,
    /// A session missing a frame for this long is closed: it was lost.
    pub gap: Duration,
    /// More sessions than this at once are refused.
    pub max_sessions: usize,
    /// A closed session's frames are ignored for this long, so a late one
    /// can't open it again.
    pub forget_closed: Duration,
}

impl TunnelOptions {
    pub fn new(target: SocketAddr) -> Self {
        Self {
            target,
            idle: Duration::from_secs(30),
            gap: Duration::from_secs(5),
            max_sessions: 8,
            forget_closed: Duration::from_secs(120),
        }
    }
}

/// Runs until `incoming` closes. Every session ends with a close frame to
/// the phone.
pub async fn run(
    mut incoming: mpsc::Receiver<Incoming>,
    outgoing: mpsc::Sender<Outgoing>,
    options: TunnelOptions,
) {
    let mut sessions: HashMap<SessionKey, mpsc::Sender<Frame>> = HashMap::new();
    let mut closed: HashMap<SessionKey, Instant> = HashMap::new();
    let (done_tx, mut done) = mpsc::channel::<SessionKey>(16);
    loop {
        let message = tokio::select! {
            message = incoming.recv() => match message {
                Some(m) => m,
                None => break,
            },
            Some(key) = done.recv() => {
                sessions.remove(&key);
                closed.insert(key, Instant::now());
                continue;
            }
        };
        let Some(frame) = Frame::decode(&message.payload) else {
            debug!(client = %message.key.client, "dropped a message that isn't a frame");
            continue;
        };
        let key = message.key;
        if let Some(session) = sessions.get(&key) {
            // A full queue means the hub's side is stuck; dropping the frame
            // ends the session through its gap timeout.
            if session.try_send(frame).is_err() {
                warn!(client = %key.client, session = %key.session, "session's queue is full");
            }
            continue;
        }
        closed.retain(|_, at| at.elapsed() < options.forget_closed);
        if closed.contains_key(&key) || frame.kind == Kind::Close {
            continue;
        }
        if sessions.len() >= options.max_sessions {
            warn!(client = %key.client, "too many relay sessions; refused one");
            let _ = outgoing
                .send(Outgoing {
                    key: key.clone(),
                    frame: Frame::close(0),
                })
                .await;
            closed.insert(key, Instant::now());
            continue;
        }
        info!(client = %key.client, session = %key.session, "relay session opened");
        let (tx, rx) = mpsc::channel(Reorder::LIMIT * 2);
        let _ = tx.try_send(frame);
        sessions.insert(key.clone(), tx);
        let outgoing = outgoing.clone();
        let done = done_tx.clone();
        let options = options.clone();
        tokio::spawn(async move {
            let reason = session(&key, rx, &outgoing, &options).await;
            debug!(client = %key.client, session = %key.session, reason, "relay session closed");
            let _ = done.send(key).await;
        });
    }
}

/// Copies one session to and from a new connection to `options.target`
/// until either side closes, then sends the phone a close. Returns why it
/// ended.
async fn session(
    key: &SessionKey,
    mut frames: mpsc::Receiver<Frame>,
    outgoing: &mpsc::Sender<Outgoing>,
    options: &TunnelOptions,
) -> &'static str {
    let mut next_out = 0u32;
    let send = async |frame: Frame| {
        outgoing
            .send(Outgoing {
                key: key.clone(),
                frame,
            })
            .await
            .is_ok()
    };
    let stream = match tokio::time::timeout(
        Duration::from_secs(5),
        TcpStream::connect(options.target),
    )
    .await
    {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            warn!(target = %options.target, %e, "relay can't reach the hub's own listener");
            send(Frame::close(0)).await;
            return "listener unreachable";
        }
        Err(_) => {
            send(Frame::close(0)).await;
            return "listener timed out";
        }
    };
    let _ = stream.set_nodelay(true);
    let (mut read, mut write) = stream.into_split();
    let mut reorder = Reorder::default();
    let mut buf = vec![0u8; MAX_DATA];
    let mut idle_until = Instant::now() + options.idle;
    let mut gap_since: Option<Instant> = None;

    let reason = loop {
        let deadline = match gap_since {
            Some(since) => idle_until.min(since + options.gap),
            None => idle_until,
        };
        tokio::select! {
            frame = frames.recv() => {
                let Some(frame) = frame else { break "hub stopping" };
                idle_until = Instant::now() + options.idle;
                let ready = match reorder.push(frame) {
                    Ok(r) => r,
                    Err(_) => break "too many frames lost",
                };
                let mut phone_closed = false;
                for f in ready {
                    match f.kind {
                        Kind::Data => {
                            if write.write_all(&f.data).await.is_err() {
                                phone_closed = true;
                                break;
                            }
                        }
                        Kind::Close => {
                            phone_closed = true;
                            break;
                        }
                    }
                }
                if phone_closed {
                    break "phone closed";
                }
                gap_since = match (reorder.waiting(), gap_since) {
                    (true, Some(since)) => Some(since),
                    (true, None) => Some(Instant::now()),
                    (false, _) => None,
                };
            }
            n = read.read(&mut buf) => {
                let n = match n {
                    Ok(0) | Err(_) => break "hub closed",
                    Ok(n) => n,
                };
                idle_until = Instant::now() + options.idle;
                if !send(Frame::data(next_out, Bytes::copy_from_slice(&buf[..n]))).await {
                    break "relay stopping";
                }
                next_out += 1;
            }
            _ = tokio::time::sleep_until(deadline) => {
                break if gap_since.is_some_and(|s| s + options.gap <= Instant::now()) {
                    "a frame was lost"
                } else {
                    "idle"
                };
            }
        }
    };
    send(Frame::close(next_out)).await;
    reason
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    /// A listener that echoes everything back, standing in for the hub's.
    async fn echo() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let (mut r, mut w) = s.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        addr
    }

    fn key(session: &str) -> SessionKey {
        SessionKey {
            client: "phone".into(),
            session: session.into(),
        }
    }

    struct Tunnel {
        to_hub: mpsc::Sender<Incoming>,
        from_hub: mpsc::Receiver<Outgoing>,
    }

    impl Tunnel {
        async fn start(options: TunnelOptions) -> Self {
            let (to_hub, incoming) = mpsc::channel(64);
            let (outgoing, from_hub) = mpsc::channel(64);
            tokio::spawn(run(incoming, outgoing, options));
            Self { to_hub, from_hub }
        }

        async fn send(&self, session: &str, frame: Frame) {
            self.to_hub
                .send(Incoming {
                    key: key(session),
                    payload: frame.encode(),
                })
                .await
                .unwrap();
        }

        async fn next(&mut self) -> Outgoing {
            tokio::time::timeout(Duration::from_secs(5), self.from_hub.recv())
                .await
                .expect("a frame from the hub")
                .unwrap()
        }

        /// The data the hub sends back on `session` until it has `len` bytes.
        async fn read(&mut self, session: &str, len: usize) -> Vec<u8> {
            let mut got = Vec::new();
            while got.len() < len {
                let out = self.next().await;
                assert_eq!(out.key, key(session));
                assert_eq!(out.frame.kind, Kind::Data);
                got.extend_from_slice(&out.frame.data);
            }
            got
        }
    }

    #[tokio::test]
    async fn bytes_arrive_in_order_once_despite_reordering_and_duplicates() {
        let mut t = Tunnel::start(TunnelOptions::new(echo().await)).await;
        t.send("s", Frame::data(1, &b"world"[..])).await;
        t.send("s", Frame::data(0, &b"hello "[..])).await;
        t.send("s", Frame::data(0, &b"hello "[..])).await;
        assert_eq!(t.read("s", 11).await, b"hello world");
        t.send("s", Frame::close(2)).await;
        let out = t.next().await;
        assert_eq!(out.frame.kind, Kind::Close);
        // A late frame for the closed session doesn't open it again.
        t.send("s", Frame::data(1, &b"late"[..])).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(300), t.from_hub.recv())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn sessions_are_separate_and_idle_ones_close() {
        let mut options = TunnelOptions::new(echo().await);
        options.idle = Duration::from_millis(300);
        let mut t = Tunnel::start(options).await;
        t.send("a", Frame::data(0, &b"aaa"[..])).await;
        assert_eq!(t.read("a", 3).await, b"aaa");
        t.send("b", Frame::data(0, &b"bb"[..])).await;
        assert_eq!(t.read("b", 2).await, b"bb");
        // Both go quiet and are closed, each after its own data.
        let mut closed = [t.next().await, t.next().await];
        closed.sort_by(|x, y| x.key.session.cmp(&y.key.session));
        assert_eq!(closed[0].key, key("a"));
        assert_eq!(closed[0].frame, Frame::close(1));
        assert_eq!(closed[1].key, key("b"));
        assert_eq!(closed[1].frame, Frame::close(1));
    }

    #[tokio::test]
    async fn a_lost_frame_closes_the_session() {
        let mut options = TunnelOptions::new(echo().await);
        options.gap = Duration::from_millis(200);
        let mut t = Tunnel::start(options).await;
        t.send("s", Frame::data(0, &b"x"[..])).await;
        assert_eq!(t.read("s", 1).await, b"x");
        t.send("s", Frame::data(2, &b"z"[..])).await; // 1 never comes
        assert_eq!(t.next().await.frame, Frame::close(1));
    }

    #[tokio::test]
    async fn too_many_sessions_are_refused() {
        let mut options = TunnelOptions::new(echo().await);
        options.max_sessions = 1;
        let mut t = Tunnel::start(options).await;
        t.send("a", Frame::data(0, &b"a"[..])).await;
        assert_eq!(t.read("a", 1).await, b"a");
        t.send("b", Frame::data(0, &b"b"[..])).await;
        let out = t.next().await;
        assert_eq!((out.key, out.frame), (key("b"), Frame::close(0)));
    }

    #[tokio::test]
    async fn an_unreachable_listener_closes_the_session() {
        // Bound then dropped: nothing listens there.
        let addr = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap();
        let mut t = Tunnel::start(TunnelOptions::new(addr)).await;
        t.send("s", Frame::data(0, &b"x"[..])).await;
        assert_eq!(t.next().await.frame, Frame::close(0));
    }
}
