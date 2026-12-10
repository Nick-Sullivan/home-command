//! Hub configuration: `config/hub.toml`, with device passwords from the
//! environment so they never need to be in a file.
//!
//! A Dahua *device* is one IP address: an NVR (many cameras, one per
//! channel) or a standalone camera (channel 1). Cameras are named channels
//! on a device.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub dahua: Vec<DahuaDevice>,
    /// Meross garage door openers. One for now (the API serves one door).
    #[serde(default)]
    pub meross: Vec<MerossDoor>,
    /// Kasa smart plugs, each switching a light.
    #[serde(default)]
    pub kasa: Vec<KasaPlug>,
    #[serde(default)]
    pub api: ApiConfig,
    #[serde(default)]
    pub hub: HubConfig,
}

/// The hub itself.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HubConfig {
    /// What the app shows when it finds this hub; the computer's name if
    /// unset.
    pub name: Option<String>,
}

/// The hub's HTTP API for the app, and where it finds go2rtc.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ApiConfig {
    /// Address to serve on; `0.0.0.0` makes it reachable on the LAN.
    pub listen: String,
    /// go2rtc's API, kept on localhost.
    pub go2rtc: String,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            listen: "0.0.0.0:8080".into(),
            go2rtc: "http://127.0.0.1:1984".into(),
        }
    }
}

impl Config {
    /// Named cameras across all devices, in device then channel order.
    pub fn camera_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for device in &self.dahua {
            let mut cams: Vec<_> = device.cameras.iter().collect();
            cams.sort_by_key(|&(_, ch)| *ch);
            names.extend(cams.into_iter().map(|(name, _)| name.clone()));
        }
        names
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DahuaDevice {
    /// Short name, e.g. `nvr`.
    pub name: String,
    /// IP or hostname on the LAN.
    pub host: String,
    #[serde(default = "default_http_port")]
    pub port: u16,
    pub user: String,
    /// Prefer `password_env`; this is only for a local, gitignored hub.toml.
    pub password: Option<String>,
    /// Environment variable holding the password.
    #[serde(default = "default_password_env")]
    pub password_env: String,
    /// Camera name → channel (1-based, as in RTSP `channel=`). Channels not
    /// listed are still watched, named `<device>-ch<N>`.
    #[serde(default)]
    pub cameras: BTreeMap<String, u32>,
}

/// A Meross garage door opener (MSG100), over its local HTTP API.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MerossDoor {
    /// Short name, e.g. `garage_door`.
    pub name: String,
    pub host: String,
    #[serde(default = "default_http_port")]
    pub port: u16,
    /// Prefer `key_env`; this is only for a local, gitignored hub.toml.
    pub key: Option<String>,
    /// Environment variable holding the device key.
    #[serde(default = "default_key_env")]
    pub key_env: String,
    /// The opener's channel; 0 on a single-door MSG100.
    #[serde(default)]
    pub channel: u32,
    /// The camera that shows this door (a camera name from `[[dahua]]`).
    /// The app shows it on the door's screen.
    pub camera: Option<String>,
}

impl MerossDoor {
    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    pub fn resolve_key(&self) -> Result<String> {
        if let Some(k) = &self.key {
            return Ok(k.clone());
        }
        std::env::var(&self.key_env).with_context(|| {
            format!(
                "{}: set the {} environment variable (or `key` in hub.toml)",
                self.name, self.key_env
            )
        })
    }
}

/// A Kasa smart plug (e.g. HS110) switching a light, over its local
/// protocol. No credentials: the plug has no login.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KasaPlug {
    /// Short name, e.g. `driveway_lights`.
    pub name: String,
    pub host: String,
    #[serde(default = "default_kasa_port")]
    pub port: u16,
}

impl KasaPlug {
    pub fn addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

fn default_kasa_port() -> u16 {
    9999
}

fn default_key_env() -> String {
    "MEROSS_KEY".into()
}

fn default_http_port() -> u16 {
    80
}

fn default_password_env() -> String {
    "DAHUA_PASS".into()
}

/// What a name on the command line refers to.
#[derive(Debug)]
pub struct Target<'a> {
    pub device: &'a DahuaDevice,
    /// Set when the name was a camera rather than a device.
    pub channel: Option<u32>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| {
            format!(
                "reading {} (copy config/hub.example.toml to get started)",
                path.display()
            )
        })?;
        Self::parse(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let config: Config = toml::from_str(text)?;
        let mut names = HashSet::new();
        for device in &config.dahua {
            if !names.insert(device.name.as_str()) {
                bail!("name {:?} is used twice", device.name);
            }
            let mut channels = HashSet::new();
            for (camera, &channel) in &device.cameras {
                if !names.insert(camera.as_str()) {
                    bail!("name {camera:?} is used twice");
                }
                if channel == 0 {
                    bail!("camera {camera:?}: channels start at 1");
                }
                if !channels.insert(channel) {
                    bail!("{}: channel {channel} is named twice", device.name);
                }
            }
        }
        for door in &config.meross {
            if !names.insert(door.name.as_str()) {
                bail!("name {:?} is used twice", door.name);
            }
        }
        for plug in &config.kasa {
            if !names.insert(plug.name.as_str()) {
                bail!("name {:?} is used twice", plug.name);
            }
        }
        if config.meross.len() > 1 {
            bail!("only one [[meross]] garage door is supported for now");
        }
        let cameras = config.camera_names();
        for door in &config.meross {
            if let Some(camera) = &door.camera
                && !cameras.contains(camera)
            {
                bail!(
                    "{}: no camera named {camera:?}; cameras: {cameras:?}",
                    door.name
                );
            }
        }
        Ok(config)
    }

    /// The garage door with this name.
    pub fn door(&self, name: &str) -> Result<&MerossDoor> {
        if let Some(door) = self.meross.iter().find(|d| d.name == name) {
            return Ok(door);
        }
        let known: Vec<_> = self.meross.iter().map(|d| &d.name).collect();
        bail!("no garage door named {name:?}; configured: {known:?}")
    }

    /// The Kasa plug with this name.
    pub fn plug(&self, name: &str) -> Result<&KasaPlug> {
        if let Some(plug) = self.kasa.iter().find(|p| p.name == name) {
            return Ok(plug);
        }
        let known: Vec<_> = self.kasa.iter().map(|p| &p.name).collect();
        bail!("no plug named {name:?}; configured: {known:?}")
    }

    /// Resolves a device name or a camera name.
    pub fn target(&self, name: &str) -> Result<Target<'_>> {
        for device in &self.dahua {
            if device.name == name {
                return Ok(Target {
                    device,
                    channel: None,
                });
            }
            if let Some(&channel) = device.cameras.get(name) {
                return Ok(Target {
                    device,
                    channel: Some(channel),
                });
            }
        }
        let known: Vec<_> = self
            .dahua
            .iter()
            .flat_map(|d| std::iter::once(&d.name).chain(d.cameras.keys()))
            .collect();
        bail!("no device or camera named {name:?}; configured: {known:?}")
    }
}

impl DahuaDevice {
    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    pub fn resolve_password(&self) -> Result<String> {
        if let Some(p) = &self.password {
            return Ok(p.clone());
        }
        std::env::var(&self.password_env).with_context(|| {
            format!(
                "{}: set the {} environment variable (or `password` in hub.toml)",
                self.name, self.password_env
            )
        })
    }

    /// The camera name for a 1-based channel.
    pub fn camera_name(&self, channel: u32) -> String {
        self.cameras
            .iter()
            .find(|&(_, &ch)| ch == channel)
            .map(|(name, _)| name.clone())
            .unwrap_or_else(|| format!("{}-ch{channel}", self.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NVR: &str = r#"
        [[dahua]]
        name = "nvr"
        host = "192.168.1.20"
        user = "hub"
        cameras = { garage = 1, driveway = 3 }
    "#;

    #[test]
    fn defaults_fill_in_optional_fields() {
        let config = Config::parse(NVR).unwrap();
        let nvr = &config.dahua[0];
        assert_eq!(nvr.port, 80);
        assert_eq!(nvr.password_env, "DAHUA_PASS");
        assert_eq!(nvr.base_url(), "http://192.168.1.20:80");
    }

    #[test]
    fn names_resolve_to_a_device_or_a_camera_channel() {
        let config = Config::parse(NVR).unwrap();
        let t = config.target("nvr").unwrap();
        assert_eq!((t.device.name.as_str(), t.channel), ("nvr", None));
        let t = config.target("driveway").unwrap();
        assert_eq!((t.device.name.as_str(), t.channel), ("nvr", Some(3)));
        let err = config.target("porch").unwrap_err().to_string();
        assert!(err.contains("garage") && err.contains("nvr"), "{err}");
    }

    #[test]
    fn api_defaults_and_camera_order() {
        let config = Config::parse(NVR).unwrap();
        assert_eq!(config.api.listen, "0.0.0.0:8080");
        assert_eq!(config.api.go2rtc, "http://127.0.0.1:1984");
        // Channel order, not alphabetical: garage is 1, driveway is 3.
        assert_eq!(config.camera_names(), ["garage", "driveway"]);
    }

    #[test]
    fn unnamed_channels_get_a_default_name() {
        let config = Config::parse(NVR).unwrap();
        let nvr = &config.dahua[0];
        assert_eq!(nvr.camera_name(1), "garage");
        assert_eq!(nvr.camera_name(2), "nvr-ch2");
    }

    #[test]
    fn meross_door_defaults_and_unique_names() {
        let config = Config::parse(&format!(
            "{NVR}\n[[meross]]\nname = 'garage_door'\nhost = '192.168.1.30'"
        ))
        .unwrap();
        let door = config.door("garage_door").unwrap();
        assert_eq!(door.base_url(), "http://192.168.1.30:80");
        assert_eq!((door.key_env.as_str(), door.channel), ("MEROSS_KEY", 0));
        assert!(config.door("garage").is_err());

        // `garage` is already a camera.
        let clash = format!("{NVR}\n[[meross]]\nname = 'garage'\nhost = 'h'");
        let err = format!("{:#}", Config::parse(&clash).unwrap_err());
        assert!(err.contains("used twice"), "{err}");

        let two = "[[meross]]\nname='a'\nhost='h'\n[[meross]]\nname='b'\nhost='h'";
        let err = format!("{:#}", Config::parse(two).unwrap_err());
        assert!(err.contains("only one"), "{err}");
    }

    #[test]
    fn kasa_plug_defaults_and_unique_names() {
        let config = Config::parse(&format!(
            "{NVR}\n[[kasa]]\nname = 'driveway_lights'\nhost = '192.168.1.40'"
        ))
        .unwrap();
        let plug = config.plug("driveway_lights").unwrap();
        assert_eq!(plug.addr(), "192.168.1.40:9999");
        assert!(config.plug("porch").is_err());

        let clash = format!("{NVR}\n[[kasa]]\nname = 'garage'\nhost = 'h'");
        let err = format!("{:#}", Config::parse(&clash).unwrap_err());
        assert!(err.contains("used twice"), "{err}");
    }

    #[test]
    fn a_door_names_one_of_the_cameras() {
        let door = |camera: &str| {
            Config::parse(&format!(
                "{NVR}\n[[meross]]\nname = 'garage_door'\nhost = 'h'\ncamera = '{camera}'"
            ))
        };
        let config = door("garage").unwrap();
        assert_eq!(config.meross[0].camera.as_deref(), Some("garage"));
        let err = format!("{:#}", door("porch").unwrap_err());
        assert!(err.contains("no camera named \"porch\""), "{err}");
    }

    #[test]
    fn bad_configs_are_rejected() {
        for (bad, why) in [
            (
                "[[dahua]]\nname='a'\nhost='h'\nuser='u'\n[[dahua]]\nname='a'\nhost='h2'\nuser='u'",
                "used twice",
            ),
            (
                "[[dahua]]\nname='nvr'\nhost='h'\nuser='u'\ncameras={nvr=1}",
                "used twice",
            ),
            (
                "[[dahua]]\nname='n'\nhost='h'\nuser='u'\ncameras={a=1,b=1}",
                "named twice",
            ),
            (
                "[[dahua]]\nname='n'\nhost='h'\nuser='u'\ncameras={a=0}",
                "start at 1",
            ),
            ("[[cameras]]\nname='old'", "unknown field"),
        ] {
            let err = format!("{:#}", Config::parse(bad).unwrap_err());
            assert!(err.contains(why), "{bad:?}: {err}");
        }
    }
}
