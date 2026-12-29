//! What the hub API tests share: starting a server on localhost, and a hub
//! with cameras but no devices.

#![allow(dead_code)]

use hub::api::{ApiState, serve};
use tokio::net::TcpListener;

/// Starts `app` on a free localhost port and returns its base URL.
pub async fn start(app: axum::Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// The hub API on a free port, with `go2rtc` as its video service.
pub async fn hub(go2rtc: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = ApiState::new(
        ["front", "garage", "alfresco"].map(String::from).to_vec(),
        go2rtc,
    );
    tokio::spawn(async move { serve(listener, state).await.unwrap() });
    url
}

/// A URL where nothing listens.
pub async fn nowhere() -> String {
    let addr = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    format!("http://{addr}")
}
