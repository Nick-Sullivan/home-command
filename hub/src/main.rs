use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use futures_util::StreamExt;
use reqwest::header;
use tokio::io::AsyncWriteExt;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use hub::api::ApiState;
use hub::config::Config;
use hub::dahua::events::{
    DahuaEvent, StreamParser, attach_path, boundary_from_content_type, parse_part,
};
use hub::dahua::watch::{WatchOptions, watch};
use hub::dahua::{self, DahuaClient};
use hub::discovery;
use hub::events::EventBus;
use hub::kasa::{self, KasaClient};
use hub::meross::{self, MerossClient, Position};
use hub::pairing::{self, HubCa, Pairing};
use hub::roborock::{self, RoborockClient};

#[derive(Parser)]
#[command(about = "home_command hub")]
struct Cli {
    /// Path to hub.toml.
    #[arg(
        long,
        global = true,
        default_value = "config/hub.toml",
        env = "HUB_CONFIG"
    )]
    config: PathBuf,
    /// Where the hub keeps what it makes itself: its CA and the paired
    /// phones.
    #[arg(long, global = true, default_value = "state", env = "HUB_STATE")]
    state: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Talk to one Dahua device (NVR or camera). `<target>` is a device name
    /// from hub.toml, or a camera name (which picks its device and channel).
    Dahua {
        #[command(subcommand)]
        command: DahuaCommand,
    },
    /// Talk to the Meross garage door opener. `<door>` is its name from
    /// hub.toml.
    Meross {
        #[command(subcommand)]
        command: MerossCommand,
    },
    /// Talk to a Kasa smart plug. `<plug>` is its name from hub.toml.
    Kasa {
        #[command(subcommand)]
        command: KasaCommand,
    },
    /// Read a Roborock vacuum. `<vacuum>` is its name from hub.toml.
    Roborock {
        #[command(subcommand)]
        command: RoborockCommand,
    },
    /// The garage door seen through its camera (`[[vision]]` in hub.toml).
    Vision {
        #[command(subcommand)]
        command: VisionCommand,
    },
    /// Run the hub: watch every configured device and log events.
    Run,
    /// Let a phone pair: shows a QR code for the app to scan, then waits
    /// for the phone. The code works once, for 10 minutes. The hub must be
    /// running.
    Pair {
        /// What the hub calls the phone, e.g. `nick-pixel`. Pairing a name
        /// again replaces that phone.
        name: String,
    },
    /// List the paired phones.
    Phones,
    /// Take a phone off the paired list: the hub refuses it from its next
    /// request.
    Unpair { name: String },
    /// Write go2rtc's camera list (streams and preload) from hub.toml, for
    /// go2rtc's `-c`. It contains the camera passwords.
    Go2rtcConfig {
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Reaching the hub from outside the home, through AWS IoT Core.
    Remote {
        #[command(subcommand)]
        command: RemoteCommand,
    },
}

#[derive(Subcommand)]
enum RemoteCommand {
    /// Print, as JSON, what terraform/remote needs from this hub: its id,
    /// its CA, the CA's verification certificate for the AWS account's
    /// registration code, and the hub's relay certificate (made with its key
    /// the first time). Certificates only, nothing secret.
    /// terraform/remote/apply.ps1 runs it.
    Certs {
        /// From `aws iot get-registration-code`.
        #[arg(long)]
        registration_code: String,
    },
    /// Check the relay end to end: log in to AWS IoT with a test
    /// certificate from the hub CA, open a tunnel to the hub and ask its
    /// /api/health. The hub must be running with [remote] set. Only reads.
    Probe,
    /// Try what the tests' fake IoT Core copies (refusals, limits, how
    /// connections end) against real AWS IoT, as the probe's certificate,
    /// and write what happened as JSON. Copy it to
    /// hub/tests/fixtures/iot/observed.json; a test holds the fake to it.
    /// Its messages never reach the hub.
    Observe {
        /// Where to write the JSON.
        #[arg(long, default_value = "observed.json")]
        output: std::path::PathBuf,
        /// Also log in with a brand-new certificate from the hub CA, to see
        /// just-in-time provisioning. AWS keeps it as a new thing (named in
        /// the output), like a newly paired phone.
        #[arg(long)]
        new_certificate: bool,
    },
}

#[derive(Subcommand)]
enum VisionCommand {
    /// Score the detector on the recorded, labelled clips (made with
    /// vision-lab/record.ps1). Fails if the total over every clip is worse
    /// than last time (vision-lab/baseline.json).
    Eval {
        /// Clip names; every labelled clip if none.
        names: Vec<String>,
        /// Where the clips are.
        #[arg(long, default_value = "vision-lab/data")]
        data: PathBuf,
        /// Print every frame's reading for this clip.
        #[arg(long)]
        dump: Option<String>,
        /// The last accepted scores.
        #[arg(long, default_value = "vision-lab/baseline.json")]
        baseline: PathBuf,
        /// Take these scores into the baseline. Refused if the total is
        /// worse. Scores every clip.
        #[arg(long, conflicts_with = "names")]
        accept: bool,
    },
    /// Print the door's state as the camera sees it, live, until Ctrl+C.
    /// Needs go2rtc running. Only reads.
    Watch,
}

#[derive(Subcommand)]
enum RoborockCommand {
    /// What it's doing, its battery, and any error. Only reads.
    State { vacuum: String },
}

#[derive(Subcommand)]
enum KasaCommand {
    /// Model, firmware and the name set in the Kasa app.
    Info { plug: String },
    /// On or off.
    State { plug: String },
    /// Switch it on, then read it back.
    On { plug: String },
    /// Switch it off, then read it back.
    Off { plug: String },
}

#[derive(Subcommand)]
enum MerossCommand {
    /// Model, firmware and uuid. A quick check that the key works.
    Info { door: String },
    /// Open or closed, and when it last changed.
    State { door: String },
    /// Open the door: one command, then wait for it to get there.
    Open {
        door: String,
        /// Don't ask first.
        #[arg(long)]
        yes: bool,
    },
    /// Close the door: one command, then wait for it to get there.
    Close {
        door: String,
        /// Don't ask first.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum DahuaCommand {
    /// Model, serial and firmware. A quick check that auth works.
    Info { target: String },
    /// Channel numbers and the titles set on the device.
    Channels { target: String },
    /// Codec, resolution and fps of each stream; warns about H.265.
    Codecs { target: String },
    /// Save a JPEG snapshot of one channel.
    Snapshot {
        target: String,
        /// Channel, when `target` is a device rather than a camera.
        #[arg(short, long)]
        channel: Option<u32>,
        #[arg(short, long, default_value = "snapshot.jpg")]
        output: PathBuf,
    },
    /// Attach to the event stream and print events until Ctrl+C.
    Events {
        target: String,
        /// Also write the raw stream bytes here, for test fixtures.
        #[arg(long)]
        record: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let cli = Cli::parse();
    let config = Config::load(&cli.config)?;
    match cli.command {
        Command::Dahua { command } => run_dahua(&config, command).await,
        Command::Meross { command } => run_meross(&config, command).await,
        Command::Kasa { command } => run_kasa(&config, command).await,
        Command::Roborock { command } => run_roborock(&config, command).await,
        Command::Vision { command } => run_vision(&config, command).await,
        Command::Run => run_hub(&config, &cli.state).await,
        Command::Pair { name } => pair(&config, &cli.state, &name).await,
        Command::Phones => list_phones(&cli.state),
        Command::Unpair { name } => unpair(&cli.state, &name),
        Command::Go2rtcConfig { output } => write_go2rtc_config(&config, &output),
        Command::Remote { command } => run_remote(&config, &cli.state, command).await,
    }
}

async fn run_remote(
    config: &Config,
    state_dir: &std::path::Path,
    command: RemoteCommand,
) -> Result<()> {
    let ca = HubCa::load(state_dir)?;
    match command {
        RemoteCommand::Certs { registration_code } => {
            let certs = hub::relay::certs::for_aws(state_dir, &ca, registration_code.trim())?;
            println!("{}", serde_json::to_string_pretty(&certs)?);
            Ok(())
        }
        RemoteCommand::Probe => probe_relay(config, state_dir, &ca).await,
        RemoteCommand::Observe {
            output,
            new_certificate,
        } => observe_relay(config, state_dir, &ca, &output, new_certificate).await,
    }
}

async fn observe_relay(
    config: &Config,
    state_dir: &std::path::Path,
    ca: &HubCa,
    output: &std::path::Path,
    new_certificate: bool,
) -> Result<()> {
    use hub::relay::{certs, observe};
    use rustls::pki_types::pem::PemObject;
    let Some(endpoint) = &config.remote.endpoint else {
        bail!("no [remote] endpoint in hub.toml: run terraform/remote/apply.ps1");
    };
    let (chain, key, thing_name) = certs::probe_identity(state_dir, ca)?;
    let new_certificate = if new_certificate {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let pem = ca.sign_relay("observe", &key)?;
        let cert = rustls::pki_types::CertificateDer::from_pem_slice(pem.as_bytes())?;
        let name = certs::thing_name(&cert);
        let key = rustls::pki_types::PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes())?;
        println!("New certificate: AWS will keep it as thing {name}");
        Some(((vec![cert, ca.cert_der().to_vec().into()], key), name))
    } else {
        None
    };
    let setup = observe::Setup {
        // 443 with ALPN, as the hub and the app use it.
        target: observe::Target {
            host: endpoint.clone(),
            port: 443,
            roots: rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            },
        },
        hub_id: ca.id(),
        thing: (chain, key),
        thing_name,
        new_certificate,
    };
    let seen = observe::observe(&setup).await;
    std::fs::write(output, serde_json::to_string_pretty(&seen)? + "\n")
        .with_context(|| format!("writing {}", output.display()))?;
    for o in &seen {
        println!("{}: {}", o.step, o.outcome);
    }
    println!("Written to {}", output.display());
    Ok(())
}

async fn probe_relay(config: &Config, state_dir: &std::path::Path, ca: &HubCa) -> Result<()> {
    use hub::relay::{certs, client, mqtt};
    let Some(endpoint) = &config.remote.endpoint else {
        bail!("no [remote] endpoint in hub.toml: run terraform/remote/apply.ps1");
    };
    let (chain, key, client_id) = certs::probe_identity(state_dir, ca)?;
    let hub_id = ca.id();
    println!("Connecting to {endpoint} as {client_id}...");
    let started = std::time::Instant::now();
    let options = mqtt::aws_options(endpoint, config.remote.port, &client_id, chain, key)?;
    // A new certificate's connections are dropped while IoT Core registers
    // it: two tries, a second apart, when last seen.
    let relay = client::RelayClient::connect(options, &hub_id, &client_id, 5).await?;
    println!("Connected in {:?}. Asking the hub...", started.elapsed());
    let asked = std::time::Instant::now();
    let (status, body) = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        client::request(
            relay.open(),
            ca.cert_der(),
            None,
            "GET",
            "/api/health",
            &[],
            "",
        ),
    )
    .await
    .context("no answer through the relay in 20 s: is the hub running with [remote] set?")??;
    println!(
        "The hub answered {status} {} in {:?}, through the relay.",
        body.trim(),
        asked.elapsed()
    );
    if status != 200 {
        bail!("expected 200");
    }
    Ok(())
}

fn write_go2rtc_config(config: &Config, output: &std::path::Path) -> Result<()> {
    let text = serde_json::to_string_pretty(&hub::go2rtc::streams(config)?)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600); // it holds the camera passwords
    }
    let mut file = options
        .open(output)
        .with_context(|| format!("writing {}", output.display()))?;
    std::io::Write::write_all(&mut file, text.as_bytes())?;
    Ok(())
}

fn vision_door(config: &Config) -> Result<&hub::config::VisionDoor> {
    config
        .vision
        .first()
        .context("no [[vision]] door in hub.toml (see config/hub.example.toml)")
}

async fn run_vision(config: &Config, command: VisionCommand) -> Result<()> {
    let door = vision_door(config)?;
    match command {
        VisionCommand::Eval {
            names,
            data,
            dump,
            baseline,
            accept,
        } => {
            let framing = door.framing();
            tokio::task::spawn_blocking(move || {
                eval_clips(&framing, &data, names, dump, &baseline, accept)
            })
            .await?
        }
        VisionCommand::Watch => watch_vision(config, door).await,
    }
}

fn eval_clips(
    framing: &hub::vision::Framing,
    data: &std::path::Path,
    names: Vec<String>,
    dump: Option<String>,
    baseline_path: &std::path::Path,
    accept: bool,
) -> Result<()> {
    use hub::vision::baseline::Baseline;
    use hub::vision::eval::{evaluate_all, labelled};
    let every = names.is_empty();
    let names = if every { labelled(data)? } else { names };
    if names.is_empty() {
        bail!("no labelled clips in {}", data.display());
    }
    let baseline = Baseline::load(baseline_path)?;
    let ffmpeg = hub::vision::ffmpeg();
    let (scores, dumped) = evaluate_all(data, &names, &ffmpeg, framing, dump.as_deref())?;
    if dump.is_some() {
        println!("  secs state     travel open     dx     dy sensor");
        print!("{}", String::from_utf8_lossy(&dumped));
    }
    for score in &scores {
        let failed = if score.passes() { "" } else { "FAILED, " };
        let was = match baseline.was(score) {
            Some(was) => format!("was {was:.1}"),
            None => "new".into(),
        };
        println!("{score}\n    {failed}{:.1} points, {was}", score.points());
    }
    if let Some(t) = baseline.totals(&scores) {
        println!("total {:.2}, was {:.2}", t.now, t.was);
    }
    if !every {
        return Ok(());
    }
    if accept {
        baseline.accept(&scores)?.save(baseline_path)?;
        println!("saved to {}", baseline_path.display());
        Ok(())
    } else {
        baseline.check(&scores)
    }
}

/// The door's state from its camera, live, with the opener's sensor
/// alongside (both only read).
async fn watch_vision(config: &Config, door: &hub::config::VisionDoor) -> Result<()> {
    use hub::events::HubEvent;
    let meross_door = config.door(&door.door)?;
    let bus = EventBus::new();
    let mut printer = bus.subscribe();
    let sensor_events = bus.subscribe();
    tokio::spawn(meross::watch::watch(
        meross_door.name.clone(),
        meross_door.channel,
        std::sync::Arc::new(MerossClient::from_config(meross_door)?),
        bus.clone(),
        std::sync::Arc::new(tokio::sync::watch::Sender::new(Default::default())),
        meross::watch::WatchOptions::default(),
    ));
    tokio::spawn(hub::vision::watch::watch(
        door.door.clone(),
        hub::vision::source::restream_url(&door.camera),
        door.framing(),
        sensor_events,
        bus.clone(),
        std::sync::Arc::new(tokio::sync::watch::Sender::new(Default::default())),
        hub::vision::watch::WatchOptions::default(),
    ));
    let started = std::time::Instant::now();
    loop {
        tokio::select! {
            event = printer.recv() => match event {
                Ok(HubEvent::GarageDoorCamera { state, .. }) => {
                    println!("{:7.1}s camera: {state}", started.elapsed().as_secs_f64())
                }
                Ok(HubEvent::GarageDoor { state, .. }) => {
                    println!("{:7.1}s sensor: {state}", started.elapsed().as_secs_f64())
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return Ok(()),
            },
            _ = tokio::signal::ctrl_c() => return Ok(()),
        }
    }
}

async fn run_roborock(config: &Config, command: RoborockCommand) -> Result<()> {
    let RoborockCommand::State { vacuum } = command;
    let vacuum = config.vacuum(&vacuum)?;
    let status = RoborockClient::from_config(vacuum)?.status().await?;
    println!("{}: {status}", vacuum.name);
    Ok(())
}

async fn run_kasa(config: &Config, command: KasaCommand) -> Result<()> {
    let on_off = |on: bool| if on { "on" } else { "off" };
    match command {
        KasaCommand::Info { plug } => {
            let client = KasaClient::from_config(config.plug(&plug)?);
            let info = kasa::plug::sysinfo(&client).await?;
            let show = |v: Option<String>| v.unwrap_or_else(|| "?".into());
            println!("model:    {}", show(info.model));
            println!("hardware: {}", show(info.hardware));
            println!("firmware: {}", show(info.firmware));
            println!("alias:    {}", show(info.alias));
        }
        KasaCommand::State { plug } => {
            let plug = config.plug(&plug)?;
            let info = kasa::plug::sysinfo(&KasaClient::from_config(plug)).await?;
            println!("{}: {}", plug.name, on_off(info.on));
        }
        KasaCommand::On { plug } => switch(config, &plug, true).await?,
        KasaCommand::Off { plug } => switch(config, &plug, false).await?,
    }
    Ok(())
}

async fn switch(config: &Config, name: &str, on: bool) -> Result<()> {
    let plug = config.plug(name)?;
    let info = kasa::plug::set(&KasaClient::from_config(plug), on).await?;
    println!("{}: {}", plug.name, if info.on { "on" } else { "off" });
    Ok(())
}

async fn run_meross(config: &Config, command: MerossCommand) -> Result<()> {
    let (name, target, yes) = match command {
        MerossCommand::Info { door } => {
            let client = MerossClient::from_config(config.door(&door)?)?;
            let info = meross::door::system_all(&client).await?;
            let show = |v: Option<String>| v.unwrap_or_else(|| "?".into());
            println!("model:    {}", show(info.model));
            println!("hardware: {}", show(info.hardware));
            println!("firmware: {}", show(info.firmware));
            println!("uuid:     {}", show(info.uuid));
            return Ok(());
        }
        MerossCommand::State { door } => {
            let door = config.door(&door)?;
            let client = MerossClient::from_config(door)?;
            let state = meross::door::state(&client, door.channel).await?;
            let ago = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_secs()
                .saturating_sub(state.changed_at);
            println!(
                "{}: {} (changed {} min ago)",
                door.name,
                state.position,
                ago / 60
            );
            return Ok(());
        }
        MerossCommand::Open { door, yes } => (door, Position::Open, yes),
        MerossCommand::Close { door, yes } => (door, Position::Closed, yes),
    };
    let door = config.door(&name)?;
    let client = MerossClient::from_config(door)?;
    let verb = if target == Position::Open {
        "open"
    } else {
        "close"
    };
    if !yes {
        println!(
            "This will {verb} {} at {}. Check the doorway is clear. Type yes to go on:",
            door.name, door.host
        );
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if answer.trim() != "yes" {
            bail!("not confirmed; nothing sent");
        }
    }
    let outcome = meross::door::operate(
        &client,
        door.channel,
        target,
        &meross::door::OperateOptions::default(),
    )
    .await?;
    match outcome {
        meross::door::Outcome::AlreadyThere(_) => {
            println!("{} is already {target}; nothing sent", door.name)
        }
        meross::door::Outcome::Moved(_) => println!("{} is {target}", door.name),
    }
    Ok(())
}

async fn run_dahua(config: &Config, command: DahuaCommand) -> Result<()> {
    match command {
        DahuaCommand::Info { target } => {
            let client = DahuaClient::from_config(config.target(&target)?.device)?;
            let info = dahua::info::fetch(&client).await?;
            let show = |v: Option<String>| v.unwrap_or_else(|| "?".into());
            println!("type:     {}", show(info.device_type));
            println!("serial:   {}", show(info.serial));
            println!("firmware: {}", show(info.software_version));
        }
        DahuaCommand::Channels { target } => {
            let device = config.target(&target)?.device;
            let client = DahuaClient::from_config(device)?;
            for (channel, title) in dahua::channels::fetch(&client).await? {
                let name = device.camera_name(channel);
                println!("channel {channel:>2}  {title:<24} hub name: {name}");
            }
        }
        DahuaCommand::Codecs { target } => {
            let target = config.target(&target)?;
            let client = DahuaClient::from_config(target.device)?;
            let encode = dahua::encode::fetch(&client).await?;
            if encode.streams.is_empty() && encode.unavailable.is_empty() {
                bail!("device returned no Encode config");
            }
            for s in &encode.streams {
                let channel = s.channel_index + 1;
                if target.channel.is_some_and(|c| c != channel) {
                    continue;
                }
                let res = match (s.width, s.height) {
                    (Some(w), Some(h)) => format!("{w}x{h}"),
                    _ => "?".into(),
                };
                println!(
                    "{:<14} {:<4} {:<8} {:<10} {:>4} fps{}{}",
                    target.device.camera_name(channel),
                    s.name(),
                    s.compression,
                    res,
                    // Some firmware says "25.000000".
                    s.fps
                        .as_deref()
                        .and_then(|f| f.parse::<f32>().ok())
                        .map_or("?".into(), |f| f.to_string()),
                    if s.enabled { "" } else { "  (disabled)" },
                    if s.is_h265() && s.enabled {
                        "  <- H.265: switch to H.264"
                    } else {
                        ""
                    },
                );
            }
            let unavailable: Vec<_> = encode
                .unavailable
                .iter()
                .map(|i| i + 1)
                .filter(|ch| target.channel.is_none_or(|c| c == *ch))
                .map(|ch| target.device.camera_name(ch))
                .collect();
            if !unavailable.is_empty() {
                println!("no encode config (empty slot or camera unreachable): {unavailable:?}");
            }
        }
        DahuaCommand::Snapshot {
            target,
            channel,
            output,
        } => {
            let target = config.target(&target)?;
            let Some(channel) = channel.or(target.channel) else {
                bail!("{} is a device: pass --channel N", target.device.name);
            };
            let client = DahuaClient::from_config(target.device)?;
            let (content_type, bytes) = client.get_bytes(&dahua::snapshot_path(channel)).await?;
            if !bytes.starts_with(&[0xFF, 0xD8]) {
                bail!(
                    "device did not return a JPEG (content-type {:?}, {} bytes)",
                    content_type,
                    bytes.len()
                );
            }
            tokio::fs::write(&output, &bytes).await?;
            println!("saved {} ({} bytes)", output.display(), bytes.len());
        }
        DahuaCommand::Events { target, record } => {
            let client = DahuaClient::from_config(config.target(&target)?.device)?;
            stream_events(&client, record).await?;
        }
    }
    Ok(())
}

/// One attach, no reconnect: for watching and recording by hand.
async fn stream_events(client: &DahuaClient, record: Option<PathBuf>) -> Result<()> {
    let resp = client.get_stream(&attach_path(5)).await?;
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let boundary = boundary_from_content_type(&content_type).unwrap_or_else(|| "myboundary".into());
    let mut file = match &record {
        Some(path) => {
            let mut f = tokio::fs::File::create(path)
                .await
                .with_context(|| format!("creating {}", path.display()))?;
            // First line records the content type, so tests know the boundary.
            f.write_all(format!("{content_type}\n").as_bytes()).await?;
            Some(f)
        }
        None => None,
    };
    println!("attached (boundary {boundary:?}); Ctrl+C to stop");

    let mut parser = StreamParser::new(&boundary);
    let mut body = resp.bytes_stream();
    loop {
        let chunk = tokio::select! {
            c = body.next() => c,
            _ = tokio::signal::ctrl_c() => break,
        };
        let Some(chunk) = chunk else {
            println!("device closed the stream");
            break;
        };
        let chunk = chunk?;
        if let Some(f) = file.as_mut() {
            f.write_all(&chunk).await?;
        }
        for part in parser.push(&chunk) {
            for event in parse_part(&part) {
                match event {
                    DahuaEvent::Heartbeat => println!("  (heartbeat)"),
                    DahuaEvent::Event {
                        code,
                        action,
                        index,
                        data,
                    } => {
                        let data = data.map(|d| format!(" data={}", d.replace('\n', " ")));
                        println!("{code} {action} index={index}{}", data.unwrap_or_default());
                    }
                }
            }
        }
    }
    if let Some(mut f) = file {
        f.flush().await?;
        println!("recorded to {}", record.unwrap().display());
    }
    Ok(())
}

/// Starts the relay if hub.toml has a `[remote]` endpoint and the relay
/// certificate exists; returns whether it started. Without it the hub works
/// as before, on the LAN only.
fn start_relay(
    config: &Config,
    state_dir: &std::path::Path,
    pairing: &Pairing,
    tls_port: u16,
    bus: &EventBus,
) -> bool {
    use hub::relay::{certs, mqtt, tunnel};
    let Some(endpoint) = &config.remote.endpoint else {
        return false;
    };
    let ca = pairing.ca();
    let options = certs::identity(state_dir, ca).and_then(|(chain, key)| {
        mqtt::aws_options(
            endpoint,
            config.remote.port,
            &certs::client_id(&ca.id()),
            chain,
            key,
        )
    });
    let options = match options {
        Ok(o) => o,
        Err(e) => {
            warn!("the relay is off: {e:#}");
            return false;
        }
    };
    info!(%endpoint, hub = %ca.id(), "relay");
    // The phones' listener, on localhost unless it listens on one address.
    let ip = match config.api.listen_tls.parse::<std::net::SocketAddr>() {
        Ok(addr) if !addr.ip().is_unspecified() => addr.ip(),
        _ => std::net::Ipv4Addr::LOCALHOST.into(),
    };
    let target = std::net::SocketAddr::new(ip, tls_port);
    tokio::spawn(mqtt::run(
        ca.id(),
        options,
        tunnel::TunnelOptions::new(target),
        bus.clone(),
    ));
    true
}

async fn run_hub(config: &Config, state_dir: &std::path::Path) -> Result<()> {
    if config.dahua.is_empty()
        && config.meross.is_empty()
        && config.kasa.is_empty()
        && config.roborock.is_empty()
    {
        bail!("no devices configured");
    }
    let bus = EventBus::new();
    // Before any watcher starts, so no device's first event is missed.
    let board = hub::status::DeviceBoard::spawn(&bus);
    let mut log = bus.subscribe();
    tokio::spawn(async move {
        loop {
            match log.recv().await {
                Ok(event) => {
                    info!(event = %serde_json::to_string(&event).unwrap_or_default(), "hub event")
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    warn!(missed = n, "event logger fell behind")
                }
                Err(_) => break,
            }
        }
    });

    for device in &config.dahua {
        let client = DahuaClient::from_config(device)?;
        info!(device = %device.name, host = %device.host, cameras = ?device.cameras, "watching");
        tokio::spawn(watch(
            device.clone(),
            client,
            bus.clone(),
            WatchOptions::default(),
        ));
    }

    let ca = HubCa::load_or_create(state_dir)?;
    let listener = tokio::net::TcpListener::bind(&config.api.listen)
        .await
        .with_context(|| format!("serving the local API on {}", config.api.listen))?;
    let tls_listener = tokio::net::TcpListener::bind(&config.api.listen_tls)
        .await
        .with_context(|| format!("serving the app API on {}", config.api.listen_tls))?;
    let port = tls_listener.local_addr()?.port();
    info!(
        local = %config.api.listen,
        phones = %config.api.listen_tls,
        go2rtc = %config.api.go2rtc,
        ca = %ca.fingerprint(),
        "app API"
    );
    let tls_listener = hub::tls::TlsListener::new(tls_listener, ca.server_config()?)?;
    let pairing = std::sync::Arc::new(Pairing::new(state_dir.to_path_buf(), ca));
    let relay = start_relay(config, state_dir, &pairing, port, &bus);
    let mut state = ApiState::new(config.camera_names(), &config.api.go2rtc)
        .with_hub(hub::api::HubInfo {
            id: pairing.ca().id(),
            relay: relay.then(|| config.remote.endpoint.clone()).flatten(),
        })
        .with_status(hub::api::StatusSource {
            board,
            devices: config
                .dahua
                .iter()
                .map(|d| d.name.clone())
                .chain(config.meross.iter().map(|d| d.name.clone()))
                .chain(config.kasa.iter().map(|p| p.name.clone()))
                .chain(config.roborock.iter().map(|v| v.name.clone()))
                .chain(relay.then(|| hub::relay::mqtt::DEVICE.to_string()))
                .collect(),
            no_video: config
                .dahua
                .iter()
                .flat_map(|d| d.cameras.iter())
                .filter(|(_, cam)| !cam.video)
                .map(|(name, _)| name.clone())
                .collect(),
            started: std::time::Instant::now(),
        });
    if let Some(door) = config.meross.first() {
        let client = std::sync::Arc::new(MerossClient::from_config(door)?);
        let status = std::sync::Arc::new(tokio::sync::watch::Sender::new(Default::default()));
        // The camera's watcher first, so it hears the sensor's first reading.
        let vision = config.vision.iter().find(|v| v.door == door.name).map(|v| {
            let vision = std::sync::Arc::new(tokio::sync::watch::Sender::new(Default::default()));
            info!(door = %door.name, camera = %v.camera, "watching garage door through its camera");
            if let Some(minutes) = v.record_minutes {
                let dir = state_dir.join("recordings");
                info!(door = %door.name, dir = %dir.display(), minutes, "recording the garage door when it moves");
                tokio::spawn(hub::vision::record::record(
                    hub::vision::source::restream_url(&v.camera),
                    dir,
                    bus.subscribe(),
                    status.subscribe(),
                    vision.subscribe(),
                    hub::vision::record::RecordOptions::new(minutes),
                ));
            }
            tokio::spawn(hub::vision::watch::watch(
                door.name.clone(),
                hub::vision::source::restream_url(&v.camera),
                v.framing(),
                bus.subscribe(),
                bus.clone(),
                vision.clone(),
                hub::vision::watch::WatchOptions::default(),
            ));
            vision
        });
        info!(door = %door.name, host = %door.host, "watching garage door");
        tokio::spawn(meross::watch::watch(
            door.name.clone(),
            door.channel,
            client.clone(),
            bus.clone(),
            status.clone(),
            meross::watch::WatchOptions::default(),
        ));
        state = state.with_garage_door(hub::api::GarageDoor {
            name: door.name.clone(),
            channel: door.channel,
            camera: door.camera.clone(),
            more_cameras: door.more_cameras.clone(),
            client,
            status,
            vision,
            operate: meross::door::OperateOptions::default(),
            moves: Default::default(),
        });
    }
    for plug in &config.kasa {
        let client = std::sync::Arc::new(KasaClient::from_config(plug));
        let status = std::sync::Arc::new(tokio::sync::watch::Sender::new(Default::default()));
        info!(light = %plug.name, host = %plug.host, "watching light");
        tokio::spawn(kasa::watch::watch(
            plug.name.clone(),
            client.clone(),
            bus.clone(),
            status.clone(),
            kasa::watch::WatchOptions::default(),
        ));
        state = state.with_light(hub::api::Light {
            name: plug.name.clone(),
            camera: plug.camera.clone(),
            client,
            status,
        });
    }
    if let Some(vacuum) = config.roborock.first() {
        let status = std::sync::Arc::new(tokio::sync::watch::Sender::new(Default::default()));
        info!(vacuum = %vacuum.name, host = %vacuum.host, "watching vacuum");
        tokio::spawn(roborock::watch::watch(
            vacuum.name.clone(),
            RoborockClient::from_config(vacuum)?,
            bus.clone(),
            status.clone(),
            roborock::watch::WatchOptions::default(),
        ));
        state = state.with_vacuum(hub::api::Vacuum {
            name: vacuum.name.clone(),
            duid: vacuum.duid.clone(),
            status,
        });
    }
    let local_api = hub::api::serve(listener, state.clone());
    let phone_api = hub::api::serve_tls(tls_listener, state, pairing.clone());

    // So the app can find the hub; without it the address is typed in.
    let advertiser =
        match discovery::Advertiser::start(&hub_name(config), &pairing.ca().fingerprint(), port) {
            Ok(a) => Some(a),
            Err(e) => {
                warn!("not discoverable on the network: {e:#}");
                None
            }
        };

    let result = tokio::select! {
        result = local_api => result.context("local API stopped"),
        result = phone_api => result.context("app API stopped"),
        result = tokio::signal::ctrl_c() => result.map_err(Into::into),
    };
    info!("shutting down");
    if let Some(a) = advertiser {
        a.stop();
    }
    result
}

fn hub_name(config: &Config) -> String {
    config
        .hub
        .name
        .clone()
        .unwrap_or_else(discovery::default_name)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

async fn pair(config: &Config, state_dir: &std::path::Path, name: &str) -> Result<()> {
    pairing::check_phone_name(name)?;
    // The running hub answers the phone, so it must be up.
    let health = format!("http://{}/api/health", config.api.listen);
    let up = reqwest::Client::new()
        .get(&health)
        .timeout(std::time::Duration::from_secs(3))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());
    if !up {
        bail!("the hub isn't running (nothing at {health}): start it, then pair");
    }
    let ca = HubCa::load(state_dir)?;
    let port = config
        .api
        .listen_tls
        .parse::<std::net::SocketAddr>()
        .with_context(|| format!("api.listen_tls {:?}", config.api.listen_tls))?
        .port();
    let addresses: Vec<String> = discovery::local_lan_addrs()
        .unwrap_or_default()
        .iter()
        .map(|a| format!("{a}:{port}"))
        .collect();

    let started = unix_now();
    let waiting = pairing::start_waiting(state_dir, name, pairing::CODE_LIFETIME)?;
    let link = pairing::link(
        &hub_name(config),
        &ca.fingerprint(),
        &waiting.code,
        &addresses,
    );
    let qr = qrcode::QrCode::new(link.as_bytes()).context("making the QR code")?;
    // Light modules on a dark terminal: drawn inverted, so scanners see dark
    // on light.
    use qrcode::render::unicode::Dense1x2;
    let image = qr
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .quiet_zone(true)
        .build();
    println!("{image}");
    println!(
        "In Home Command, open Hub and scan this. It pairs one phone, as {name}, within 10 minutes."
    );
    println!("The link, for an emulator: {link}");
    println!("Waiting for the phone (Ctrl+C to stop)...");

    let paired = || -> Result<bool> {
        Ok(pairing::phones(state_dir)?
            .iter()
            .any(|p| p.name == name && p.paired_at >= started))
    };
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = tokio::signal::ctrl_c() => {
                pairing::stop_waiting(state_dir)?;
                bail!("stopped; the code no longer works");
            }
        }
        if paired()? {
            println!("Paired {name}.");
            return Ok(());
        }
        match pairing::waiting(state_dir)? {
            // The hub stops waiting once it pairs, so look again.
            None if paired()? => {
                println!("Paired {name}.");
                return Ok(());
            }
            None => bail!("the hub stopped waiting after too many wrong codes; nothing was paired"),
            Some(w) if w.code != waiting.code => {
                bail!("another pairing started; this code no longer works")
            }
            Some(w) if unix_now() >= w.expires_at => {
                pairing::stop_waiting(state_dir)?;
                bail!("the code expired; nothing was paired");
            }
            Some(_) => {}
        }
    }
}

fn list_phones(state_dir: &std::path::Path) -> Result<()> {
    let phones = pairing::phones(state_dir)?;
    if phones.is_empty() {
        println!("No phones are paired.");
    }
    let now = unix_now();
    for phone in phones {
        let days = now.saturating_sub(phone.paired_at) / 86_400;
        println!("{:<24} paired {days} days ago", phone.name);
    }
    Ok(())
}

fn unpair(state_dir: &std::path::Path, name: &str) -> Result<()> {
    if !pairing::remove_phone(state_dir, name)? {
        let known: Vec<_> = pairing::phones(state_dir)?
            .into_iter()
            .map(|p| p.name)
            .collect();
        bail!("no phone named {name:?}; paired: {known:?}");
    }
    println!("Unpaired {name}: the hub refuses it from its next request.");
    Ok(())
}
