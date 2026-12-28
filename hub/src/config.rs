//! Hub configuration: `config/hub.toml`, the one file that describes a home:
//! its devices, their logins and their passwords. A password can instead come
//! from an environment variable (`password_env`, `key_env`).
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
    /// Roborock vacuums, read-only. One for now (the API serves one).
    #[serde(default)]
    pub roborock: Vec<RoborockVacuum>,
    /// Garage doors watched through a camera. One for now, on the Meross
    /// door.
    #[serde(default)]
    pub vision: Vec<VisionDoor>,
    #[serde(default)]
    pub api: ApiConfig,
    #[serde(default)]
    pub hub: HubConfig,
    #[serde(default)]
    pub deploy: DeployConfig,
    #[serde(default)]
    pub remote: RemoteConfig,
}

/// The relay that reaches the hub from outside the home (AWS IoT Core). Off
/// unless `endpoint` is set; `terraform/remote/apply.ps1` sets it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RemoteConfig {
    /// The AWS account's IoT data endpoint, e.g.
    /// `abc123-ats.iot.ap-southeast-2.amazonaws.com`.
    pub endpoint: Option<String>,
    /// 443 (with ALPN, open on almost every network) or 8883.
    pub port: u16,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            endpoint: None,
            port: 443,
        }
    }
}

/// Where a Pi gets its releases. The hub doesn't use it: the Pi's updater
/// (`deploy/pi/update.sh`) reads it from this file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DeployConfig {
    /// The GitHub repo whose releases the Pi installs, as `owner/name`.
    pub repo: Option<String>,
}

/// The hub itself.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HubConfig {
    /// What the app shows when it finds this hub; the computer's name if
    /// unset.
    pub name: Option<String>,
}

/// The hub's API for the app, and where it finds go2rtc.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ApiConfig {
    /// Plain HTTP with no certificates, for the Pi's status page and
    /// updater. Must be on localhost.
    pub listen: String,
    /// HTTPS for paired phones (each shows its certificate); `0.0.0.0`
    /// makes it reachable on the LAN.
    pub listen_tls: String,
    /// go2rtc's API, kept on localhost.
    pub go2rtc: String,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8080".into(),
            listen_tls: "0.0.0.0:8443".into(),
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
            cams.sort_by_key(|&(_, cam)| cam.channel);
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
    pub password: Option<String>,
    /// Environment variable holding the password, if `password` is unset.
    #[serde(default = "default_password_env")]
    pub password_env: String,
    /// RTSP port, for the camera streams go2rtc pulls.
    #[serde(default = "default_rtsp_port")]
    pub rtsp_port: u16,
    /// Camera name → channel (1-based, as in RTSP `channel=`), or a table
    /// with options. Channels not listed are still watched, named
    /// `<device>-ch<N>`.
    #[serde(default)]
    pub cameras: BTreeMap<String, Camera>,
}

/// One camera: a channel on a Dahua device. In hub.toml either a bare
/// channel (`front = 1`) or a table
/// (`garage = { channel = 3, restamp = true, preload = true }`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "CameraEntry")]
pub struct Camera {
    /// 1-based, as in RTSP `channel=`.
    pub channel: u32,
    /// go2rtc streams it, so it can be watched. Off for offline cameras: the
    /// app then lists them as not live.
    pub video: bool,
    /// Restamp each frame with its arrival time (through ffmpeg, video
    /// copied). For cameras that repeat RTP timestamps between keyframes,
    /// which freezes WebRTC players.
    pub restamp: bool,
    /// Keep the stream running so watching it starts fast.
    pub preload: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CameraEntry {
    Channel(u32),
    Options(CameraOptions),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraOptions {
    channel: u32,
    #[serde(default = "yes")]
    video: bool,
    #[serde(default)]
    restamp: bool,
    #[serde(default)]
    preload: bool,
}

impl From<CameraEntry> for Camera {
    fn from(entry: CameraEntry) -> Self {
        match entry {
            CameraEntry::Channel(channel) => Camera {
                channel,
                video: true,
                restamp: false,
                preload: false,
            },
            CameraEntry::Options(o) => Camera {
                channel: o.channel,
                video: o.video,
                restamp: o.restamp,
                preload: o.preload,
            },
        }
    }
}

fn yes() -> bool {
    true
}

fn default_rtsp_port() -> u16 {
    554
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
    pub key: Option<String>,
    /// Environment variable holding the device key, if `key` is unset.
    #[serde(default = "default_key_env")]
    pub key_env: String,
    /// The opener's channel; 0 on a single-door MSG100.
    #[serde(default)]
    pub channel: u32,
    /// The camera that shows this door (a camera name from `[[dahua]]`).
    /// The app shows it on the door's screen.
    pub camera: Option<String>,
    /// Other cameras the app shows above it, e.g. the driveway's.
    #[serde(default)]
    pub more_cameras: Vec<String>,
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
    /// The camera that shows what this light lights (a camera name from
    /// `[[dahua]]`). The app shows it on the Lights screen.
    pub camera: Option<String>,
}

impl KasaPlug {
    pub fn addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// A Roborock vacuum, over its local protocol.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoborockVacuum {
    /// Short name, e.g. `vacuum`.
    pub name: String,
    pub host: String,
    #[serde(default = "default_roborock_port")]
    pub port: u16,
    /// The local key: 16 characters, once from the Roborock account.
    pub key: Option<String>,
    /// Environment variable holding the local key, if `key` is unset.
    #[serde(default = "default_roborock_key_env")]
    pub key_env: String,
    /// Roborock's own ID for it, which it broadcasts. Only for the app, to
    /// open the Roborock app on this vacuum.
    pub duid: Option<String>,
}

impl RoborockVacuum {
    pub fn addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub fn resolve_key(&self) -> Result<String> {
        let key = match &self.key {
            Some(k) => k.clone(),
            None => std::env::var(&self.key_env).with_context(|| {
                format!(
                    "{}: set the {} environment variable (or `key` in hub.toml)",
                    self.name, self.key_env
                )
            })?,
        };
        if key.len() != 16 {
            bail!(
                "{}: the key has {} characters, not 16",
                self.name,
                key.len()
            );
        }
        Ok(key)
    }
}

/// A garage door watched through a camera: where the door is in that
/// camera's picture, in substream pixels (352x288). Measured in
/// `vision-lab/` (see its README).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisionDoor {
    /// The door (a `[[meross]]` name); its sensor is the cross-check.
    pub door: String,
    /// The camera that shows it (a camera name from `[[dahua]]`).
    pub camera: String,
    /// Column ranges `[x0, x1)` that see only the door.
    pub strips: Vec<[usize; 2]>,
    /// Rows `[y0, y1)` the door's bottom edge travels, fully open to closed.
    pub edge_rows: [usize; 2],
    /// Rows `[y0, y1)` of door measured for movement.
    pub shift_rows: [usize; 2],
    /// An edge at or above this row is the door fully open.
    pub top: f64,
    /// An edge lost at or below this row was the door reaching the floor.
    pub bottom: f64,
    /// Rows of panel travel from closed to fully open.
    pub full_travel: f64,
    /// Record the camera whenever the door moves, in clips of at most this
    /// many minutes (kept on the hub; `vision-lab/pull.ps1` fetches them).
    /// Unset: no recording.
    pub record_minutes: Option<u32>,
}

impl VisionDoor {
    pub fn framing(&self) -> crate::vision::Framing {
        crate::vision::Framing {
            strips: self.strips.iter().map(|&[a, b]| (a, b)).collect(),
            edge_rows: (self.edge_rows[0], self.edge_rows[1]),
            shift_rows: (self.shift_rows[0], self.shift_rows[1]),
            top: self.top,
            bottom: self.bottom,
            full_travel: self.full_travel,
        }
    }

    fn check(&self) -> Result<()> {
        use crate::vision::frame::{H, W};
        let range = |what: &str, [a, b]: [usize; 2], max: usize, min_len: usize| {
            if a + min_len > b || b > max {
                bail!(
                    "vision {}: {what} [{a}, {b}] must be at least {min_len} wide and within 0..{max}",
                    self.door
                );
            }
            Ok(())
        };
        if self.strips.is_empty() {
            bail!("vision {}: needs at least one strip", self.door);
        }
        for &strip in &self.strips {
            range("strip", strip, W, 2)?;
        }
        range("edge_rows", self.edge_rows, H, 8)?;
        range("shift_rows", self.shift_rows, H, 2 * 8 + 2)?;
        if !(self.top < self.bottom && self.full_travel > 0.0) {
            bail!(
                "vision {}: top must be above bottom, and full_travel positive",
                self.door
            );
        }
        if self.record_minutes.is_some_and(|m| !(2..=30).contains(&m)) {
            bail!("vision {}: record_minutes must be 2 to 30", self.door);
        }
        Ok(())
    }
}

fn default_kasa_port() -> u16 {
    9999
}

fn default_roborock_port() -> u16 {
    58867
}

fn default_roborock_key_env() -> String {
    "ROBOROCK_KEY".into()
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
            for (camera, cam) in &device.cameras {
                let channel = cam.channel;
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
        for vacuum in &config.roborock {
            if !names.insert(vacuum.name.as_str()) {
                bail!("name {:?} is used twice", vacuum.name);
            }
            if vacuum.key.is_some() {
                vacuum.resolve_key()?;
            }
        }
        if config.meross.len() > 1 {
            bail!("only one [[meross]] garage door is supported for now");
        }
        if config.roborock.len() > 1 {
            bail!("only one [[roborock]] vacuum is supported for now");
        }
        let cameras = config.camera_names();
        let linked = config
            .meross
            .iter()
            .flat_map(|d| {
                let shown = d.camera.iter().chain(&d.more_cameras);
                shown.map(move |c| (&d.name, c))
            })
            .chain(
                config
                    .kasa
                    .iter()
                    .flat_map(|p| p.camera.iter().map(move |c| (&p.name, c))),
            );
        for (name, camera) in linked {
            if !cameras.contains(camera) {
                bail!("{name}: no camera named {camera:?}; cameras: {cameras:?}");
            }
        }
        if config.vision.len() > 1 {
            bail!("only one [[vision]] door is supported for now");
        }
        for v in &config.vision {
            if !config.meross.iter().any(|d| d.name == v.door) {
                bail!("vision: no [[meross]] door named {:?}", v.door);
            }
            if !cameras.contains(&v.camera) {
                bail!(
                    "vision {}: no camera named {:?}; cameras: {cameras:?}",
                    v.door,
                    v.camera
                );
            }
            v.check()?;
        }
        // It asks for no certificate, so anything that can reach it can
        // open the garage door.
        let local = config
            .api
            .listen
            .parse::<std::net::SocketAddr>()
            .with_context(|| format!("api.listen {:?}: expected ip:port", config.api.listen))?;
        if !local.ip().is_loopback() {
            bail!(
                "api.listen {:?} must be on localhost (127.0.0.1): it asks for no certificate. \
                 Phones use api.listen_tls.",
                config.api.listen
            );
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

    /// The Roborock vacuum with this name.
    pub fn vacuum(&self, name: &str) -> Result<&RoborockVacuum> {
        if let Some(vacuum) = self.roborock.iter().find(|v| v.name == name) {
            return Ok(vacuum);
        }
        let known: Vec<_> = self.roborock.iter().map(|v| &v.name).collect();
        bail!("no vacuum named {name:?}; configured: {known:?}")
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
            if let Some(cam) = device.cameras.get(name) {
                return Ok(Target {
                    device,
                    channel: Some(cam.channel),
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
            .find(|&(_, cam)| cam.channel == channel)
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
    fn the_deploy_repo_is_optional() {
        assert_eq!(Config::parse(NVR).unwrap().deploy.repo, None);
        let config = Config::parse("[deploy]\nrepo = \"someone/home-command\"").unwrap();
        assert_eq!(config.deploy.repo.as_deref(), Some("someone/home-command"));
    }

    #[test]
    fn api_defaults_and_camera_order() {
        let config = Config::parse(NVR).unwrap();
        assert_eq!(config.api.listen, "127.0.0.1:8080");
        assert_eq!(config.api.listen_tls, "0.0.0.0:8443");
        assert_eq!(config.api.go2rtc, "http://127.0.0.1:1984");
        // Channel order, not alphabetical: garage is 1, driveway is 3.
        assert_eq!(config.camera_names(), ["garage", "driveway"]);
    }

    #[test]
    fn plain_http_is_refused_off_localhost() {
        let err = Config::parse("[api]\nlisten = \"0.0.0.0:8080\"")
            .unwrap_err()
            .to_string();
        assert!(err.contains("localhost"), "{err}");
        Config::parse("[api]\nlisten = \"[::1]:8080\"").unwrap();
    }

    #[test]
    fn a_camera_is_a_channel_or_a_table() {
        let config = Config::parse(
            "[[dahua]]\nname='nvr'\nhost='h'\nuser='u'\n\
             cameras = { front = 1, garage = { channel = 3, restamp = true, preload = true }, \
             shed = { channel = 6, video = false } }",
        )
        .unwrap();
        let cams = &config.dahua[0].cameras;
        let cam = |channel, video, restamp, preload| Camera {
            channel,
            video,
            restamp,
            preload,
        };
        assert_eq!(cams["front"], cam(1, true, false, false));
        assert_eq!(cams["garage"], cam(3, true, true, true));
        assert_eq!(cams["shed"], cam(6, false, false, false));
        assert_eq!(config.dahua[0].rtsp_port, 554);
        assert_eq!(config.camera_names(), ["front", "garage", "shed"]);
        assert_eq!(config.target("garage").unwrap().channel, Some(3));
    }

    #[test]
    fn bad_camera_entries_are_rejected() {
        for bad in [
            // The same channel twice, once in each form.
            "cameras = { a = 2, b = { channel = 2 } }",
            // An option that doesn't exist.
            "cameras = { a = { channel = 1, hd = true } }",
            // A table without a channel.
            "cameras = { a = { video = false } }",
        ] {
            let text = format!("[[dahua]]\nname='nvr'\nhost='h'\nuser='u'\n{bad}");
            assert!(Config::parse(&text).is_err(), "{bad}");
        }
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
    fn roborock_defaults_key_length_and_unique_names() {
        let vacuum = |name: &str, key: &str| {
            Config::parse(&format!(
                "{NVR}\n[[roborock]]\nname = '{name}'\nhost = '192.168.1.150'\nkey = '{key}'"
            ))
        };
        let config = vacuum("vacuum", "0123456789abcdef").unwrap();
        let v = config.vacuum("vacuum").unwrap();
        assert_eq!(v.addr(), "192.168.1.150:58867");
        assert_eq!(v.key_env, "ROBOROCK_KEY");
        assert_eq!(v.duid, None);
        assert_eq!(v.resolve_key().unwrap(), "0123456789abcdef");
        assert!(config.vacuum("mop").is_err());

        let err = format!("{:#}", vacuum("vacuum", "short").unwrap_err());
        assert!(err.contains("5 characters, not 16"), "{err}");
        let err = format!("{:#}", vacuum("garage", "0123456789abcdef").unwrap_err());
        assert!(err.contains("used twice"), "{err}");

        let two = "[[roborock]]\nname='a'\nhost='h'\n[[roborock]]\nname='b'\nhost='h'";
        let err = format!("{:#}", Config::parse(two).unwrap_err());
        assert!(err.contains("only one"), "{err}");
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
    fn a_door_can_show_more_cameras() {
        let door = |more: &str| {
            Config::parse(&format!(
                "{NVR}\n[[meross]]\nname = 'garage_door'\nhost = 'h'\ncamera = 'garage'\n{more}"
            ))
        };
        assert!(door("").unwrap().meross[0].more_cameras.is_empty());
        let config = door("more_cameras = ['driveway']").unwrap();
        assert_eq!(config.meross[0].more_cameras, ["driveway"]);
        let err = format!("{:#}", door("more_cameras = ['porch']").unwrap_err());
        assert!(err.contains("no camera named \"porch\""), "{err}");
    }

    #[test]
    fn a_light_names_one_of_the_cameras() {
        let light = |camera: &str| {
            Config::parse(&format!(
                "{NVR}\n[[kasa]]\nname = 'driveway_lights'\nhost = 'h'\ncamera = '{camera}'"
            ))
        };
        let config = light("driveway").unwrap();
        assert_eq!(config.kasa[0].camera.as_deref(), Some("driveway"));
        let err = format!("{:#}", light("porch").unwrap_err());
        assert!(
            err.contains("driveway_lights: no camera named \"porch\""),
            "{err}"
        );
    }

    const VISION: &str = "[[meross]]\nname = 'garage_door'\nhost = 'h'\n\
        [[vision]]\ndoor = 'garage_door'\ncamera = 'garage'\n\
        strips = [[70, 115], [185, 260]]\nedge_rows = [115, 245]\nshift_rows = [110, 232]\n\
        top = 135\nbottom = 212\nfull_travel = 110\n";

    #[test]
    fn a_vision_door_gives_its_framing() {
        let config = Config::parse(&format!("{NVR}\n{VISION}")).unwrap();
        let f = config.vision[0].framing();
        assert_eq!(f.strips, [(70, 115), (185, 260)]);
        assert_eq!((f.edge_rows, f.shift_rows), ((115, 245), (110, 232)));
        assert_eq!((f.top, f.bottom, f.full_travel), (135.0, 212.0, 110.0));
        assert!(Config::parse(NVR).unwrap().vision.is_empty());
        assert_eq!(config.vision[0].record_minutes, None);
        let text = format!("{NVR}\n{VISION}record_minutes = 5\n");
        let config = Config::parse(&text).unwrap();
        assert_eq!(config.vision[0].record_minutes, Some(5));
    }

    #[test]
    fn bad_vision_doors_are_rejected() {
        for (from, to, why) in [
            (
                "door = 'garage_door'",
                "door = 'gate'",
                "no [[meross]] door",
            ),
            ("camera = 'garage'", "camera = 'porch'", "no camera named"),
            ("[185, 260]", "[185, 400]", "within 0..352"),
            (
                "edge_rows = [115, 245]",
                "edge_rows = [115, 300]",
                "within 0..288",
            ),
            (
                "shift_rows = [110, 232]",
                "shift_rows = [110, 115]",
                "at least 18",
            ),
            ("top = 135", "top = 220", "top must be above"),
            (
                "full_travel = 110",
                "full_travel = 110\nfps = 5",
                "unknown field",
            ),
            (
                "full_travel = 110",
                "full_travel = 110\nrecord_minutes = 1",
                "2 to 30",
            ),
        ] {
            let text = format!("{NVR}\n{}", VISION.replace(from, to));
            let err = format!("{:#}", Config::parse(&text).unwrap_err());
            assert!(err.contains(why), "{to}: {err}");
        }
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
