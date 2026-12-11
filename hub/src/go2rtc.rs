//! go2rtc's camera list, generated from hub.toml so a home is described in
//! one file. `config/go2rtc.yaml` holds go2rtc's own settings (ports, the
//! ffmpeg preset); this adds `streams` and `preload`.
//!
//! Written as JSON, which go2rtc's YAML parser also reads. It contains the
//! camera passwords, so keep it out of the repo and off the SD card
//! (`hub go2rtc-config`, deploy/pi/go2rtc.service).

use anyhow::{Context, Result};
use reqwest::Url;
use serde_json::{Map, Value, json};

use crate::config::{Config, DahuaDevice};

/// `{"streams": {...}, "preload": {...}}` for every camera with video on.
/// Each stream is the camera's substream (`subtype=1`), named as in hub.toml.
pub fn streams(config: &Config) -> Result<Value> {
    let mut streams = Map::new();
    let mut preload = Map::new();
    for device in &config.dahua {
        let password = device.resolve_password()?;
        for (name, cam) in &device.cameras {
            if !cam.video {
                continue;
            }
            let url = rtsp_url(device, &password, cam.channel)?;
            let source = if cam.restamp {
                // `rtsp/wallclock` is the ffmpeg input preset in go2rtc.yaml.
                format!("ffmpeg:{url}#input=rtsp/wallclock#video=copy")
            } else {
                url.to_string()
            };
            streams.insert(name.clone(), Value::String(source));
            if cam.preload {
                preload.insert(name.clone(), Value::String("video".into()));
            }
        }
    }
    Ok(json!({ "streams": streams, "preload": preload }))
}

/// The low-res substream of one channel, with the login percent-encoded.
fn rtsp_url(device: &DahuaDevice, password: &str, channel: u32) -> Result<Url> {
    let mut url = Url::parse(&format!(
        "rtsp://{}:{}/cam/realmonitor?channel={channel}&subtype=1",
        device.host, device.rtsp_port
    ))
    .with_context(|| format!("{}: bad host {:?}", device.name, device.host))?;
    url.set_username(&device.user)
        .and_then(|()| url.set_password(Some(password)))
        .map_err(|()| anyhow::anyhow!("{}: can't put a login in the URL", device.name))?;
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_follow_the_camera_options() {
        let config = Config::parse(
            r#"
            [[dahua]]
            name = "nvr"
            host = "192.168.1.20"
            user = "hub"
            password = "p@ss:w/rd"

            [dahua.cameras]
            front = 1
            garage = { channel = 3, restamp = true, preload = true }
            shed = { channel = 6, video = false }
            "#,
        )
        .unwrap();
        let base = "rtsp://hub:p%40ss%3Aw%2Frd@192.168.1.20:554/cam/realmonitor";
        assert_eq!(
            streams(&config).unwrap(),
            json!({
                "streams": {
                    "front": format!("{base}?channel=1&subtype=1"),
                    "garage": format!(
                        "ffmpeg:{base}?channel=3&subtype=1#input=rtsp/wallclock#video=copy"
                    ),
                },
                "preload": { "garage": "video" },
            })
        );
    }

    #[test]
    fn a_missing_password_is_an_error() {
        let config = Config::parse(
            "[[dahua]]\nname='nvr'\nhost='h'\nuser='u'\n\
             password_env='HUB_TEST_UNSET_PASSWORD'\ncameras={a=1}",
        )
        .unwrap();
        let err = format!("{:#}", streams(&config).unwrap_err());
        assert!(err.contains("HUB_TEST_UNSET_PASSWORD"), "{err}");
    }

    #[test]
    fn rtsp_port_is_configurable() {
        let config = Config::parse(
            "[[dahua]]\nname='cam'\nhost='192.168.1.21'\nuser='u'\npassword='p'\n\
             rtsp_port=10554\ncameras={porch=1}",
        )
        .unwrap();
        let s = streams(&config).unwrap();
        assert_eq!(
            s["streams"]["porch"],
            "rtsp://u:p@192.168.1.21:10554/cam/realmonitor?channel=1&subtype=1"
        );
    }
}
