//! The client and watcher against a fake camera on localhost: Digest auth
//! handshakes, and the event stream dropping and coming back.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use hub::config::Config;
use hub::dahua::watch::{WatchOptions, watch};
use hub::dahua::{DahuaClient, DahuaError};
use hub::events::{EventBus, HubEvent};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

// Exactly what the real NVR sent (no spaces after commas; the door station adds them).
const CHALLENGE: &str = "HTTP/1.0 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"Login to NVR000000000001\",qop=\"auth\",nonce=\"390479982\",opaque=\"1159138146\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";

/// The door station's challenge (spaces after commas, long opaque).
const VTO_CHALLENGE: &str = "HTTP/1.0 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"Login to VTO000000000001\", qop=\"auth\", nonce=\"229259195\", opaque=\"16592d01f2794f129993e54f29937124397f94e9\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";

/// The real NVR's event stream response headers.
const STREAM_HEADERS: &str = "HTTP/1.0 200 OK\r\nCache-Control: no-cache\r\nPragma: no-cache\r\nExpires: Thu, 01 Dec 2099 16:00:00 GMT\r\nConnection: close\r\nContent-Type: multipart/x-mixed-replace; boundary=myboundary\r\n\r\n";

async fn read_request(sock: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = sock.read(&mut byte).await.unwrap();
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&byte[..n]);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn ok(body: &str) -> String {
    format!(
        "HTTP/1.0 200 OK\r\nConnection: close\r\nContent-Type: text/plain;charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// Serves one connection per request (closing after each response), calling
/// `respond` with the request number and text.
async fn fake_camera<F>(respond: F) -> (String, Arc<AtomicUsize>)
where
    F: Fn(usize, &str) -> String + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let req = read_request(&mut sock).await;
            let n = seen.fetch_add(1, Ordering::SeqCst);
            let resp = respond(n, &req);
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });
    (url, count)
}

fn auth_header(req: &str) -> Option<&str> {
    req.lines()
        .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
}

#[tokio::test]
async fn digest_challenge_is_answered_then_reused() {
    let (url, count) = fake_camera(|_, req| match auth_header(req) {
        None => CHALLENGE.to_string(),
        Some(auth) => {
            assert!(auth.contains("Digest "), "{auth}");
            assert!(auth.contains("username=\"hub\""), "{auth}");
            assert!(
                auth.contains("realm=\"Login to NVR000000000001\""),
                "{auth}"
            );
            ok(if auth.contains("nc=00000002") {
                "second"
            } else {
                "first"
            })
        }
    })
    .await;
    let client = DahuaClient::new(url, "hub", "secret");

    assert_eq!(client.get_text("/cgi-bin/a").await.unwrap(), "first");
    assert_eq!(count.load(Ordering::SeqCst), 2, "401 then authorised");

    // The cached challenge authenticates up front: no second 401.
    assert_eq!(client.get_text("/cgi-bin/b").await.unwrap(), "second");
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn wrong_password_is_a_clear_auth_error() {
    let (url, count) = fake_camera(|_, _| CHALLENGE.to_string()).await;
    let client = DahuaClient::new(url, "hub", "wrong");
    let err = client.get_text("/cgi-bin/a").await.unwrap_err();
    assert!(matches!(err, DahuaError::Auth), "{err:?}");
    assert_eq!(count.load(Ordering::SeqCst), 2, "gives up after one retry");
}

#[tokio::test]
async fn unreachable_camera_is_a_request_error() {
    // Bind then drop, so the port is very likely closed.
    let addr = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let client = DahuaClient::new(format!("http://{addr}"), "hub", "x");
    let err = client.get_text("/cgi-bin/a").await.unwrap_err();
    assert!(matches!(err, DahuaError::Request(_)), "{err:?}");
}

#[tokio::test]
async fn watcher_reports_events_then_offline_then_reconnects() {
    let part = "--myboundary\r\nContent-Type: text/plain\r\nContent-Length: 35\r\n\r\nCode=VideoLoss;action=Start;index=0\r\n";
    let (url, _) = fake_camera(move |n, _| {
        if n == 0 {
            // First attach: one motion event, then the camera hangs up.
            format!("{STREAM_HEADERS}{part}")
        } else {
            STREAM_HEADERS.to_string()
        }
    })
    .await;

    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let opts = WatchOptions {
        heartbeat: Duration::from_secs(1),
        probe_every: Duration::from_secs(60),
        probe_failures: 2,
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
    };
    let config = Config::parse(
        "[[dahua]]\nname = 'nvr'\nhost = 'unused'\nuser = 'hub'\ncameras = { garage = 1 }",
    )
    .unwrap();
    let task = tokio::spawn(watch(
        config.dahua[0].clone(),
        DahuaClient::new(url, "hub", "x"),
        bus.clone(),
        opts,
    ));

    let mut next = async || {
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("event within 5s")
            .unwrap()
    };
    let nvr = || HubEvent::DeviceOnline {
        device: "nvr".into(),
    };
    assert_eq!(next().await, nvr());
    // index=0 on the wire is channel 1, which hub.toml names `garage`.
    assert_eq!(
        next().await,
        HubEvent::CameraOffline {
            camera: "garage".into(),
            reason: "video loss".into()
        }
    );
    assert!(matches!(next().await, HubEvent::DeviceOffline { .. }));
    assert_eq!(next().await, nvr());
    task.abort();
}

#[tokio::test]
async fn door_station_challenge_format_is_answered_too() {
    let (url, _) = fake_camera(|_, req| match auth_header(req) {
        None => VTO_CHALLENGE.to_string(),
        Some(auth) => {
            assert!(
                auth.contains("realm=\"Login to VTO000000000001\""),
                "{auth}"
            );
            ok("ok")
        }
    })
    .await;
    let client = DahuaClient::new(url, "hub", "secret");
    assert_eq!(client.get_text("/cgi-bin/a").await.unwrap(), "ok");
}

/// Like the real NVR: the event stream stays open and silent (no heartbeats);
/// liveness comes from probe requests, which succeed while `alive` is set.
async fn silent_nvr(alive: Arc<std::sync::atomic::AtomicBool>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let alive = alive.clone();
            tokio::spawn(async move {
                let req = read_request(&mut sock).await;
                if req.contains("eventManager.cgi") {
                    let _ = sock.write_all(STREAM_HEADERS.as_bytes()).await;
                    // Hold the stream open, saying nothing.
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                } else if alive.load(Ordering::SeqCst) {
                    let _ = sock
                        .write_all(ok("result=2026-11-29 20:14:03").as_bytes())
                        .await;
                }
                // Not alive: drop the connection without answering.
            });
        }
    });
    url
}

#[tokio::test]
async fn silent_stream_stays_online_until_probes_fail() {
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let url = silent_nvr(alive.clone()).await;
    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let config = Config::parse("[[dahua]]\nname = 'nvr'\nhost = 'unused'\nuser = 'hub'").unwrap();
    let task = tokio::spawn(watch(
        config.dahua[0].clone(),
        DahuaClient::new(url, "hub", "x"),
        bus.clone(),
        WatchOptions {
            heartbeat: Duration::from_secs(5),
            probe_every: Duration::from_millis(50),
            probe_failures: 2,
            backoff_min: Duration::from_millis(50),
            backoff_max: Duration::from_millis(50),
        },
    ));

    async fn recv(
        rx: &mut tokio::sync::broadcast::Receiver<HubEvent>,
        secs: u64,
    ) -> Result<
        Result<HubEvent, tokio::sync::broadcast::error::RecvError>,
        tokio::time::error::Elapsed,
    > {
        tokio::time::timeout(Duration::from_secs(secs), rx.recv()).await
    }
    assert_eq!(
        recv(&mut rx, 5).await.unwrap().unwrap(),
        HubEvent::DeviceOnline {
            device: "nvr".into()
        }
    );
    // Many probe rounds of silence: still online.
    assert!(recv(&mut rx, 1).await.is_err(), "no events while silent");

    alive.store(false, Ordering::SeqCst);
    let event = recv(&mut rx, 5).await.unwrap().unwrap();
    assert!(
        matches!(&event, HubEvent::DeviceOffline { reason, .. } if reason.contains("not responding")),
        "{event:?}"
    );
    task.abort();
}
