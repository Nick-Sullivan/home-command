//! Records the door's camera whenever the door moves, or seems to: footage
//! to improve the [`super::Detector`] with (`vision-lab/pull.ps1` fetches
//! it).
//!
//! The camera's substream is copied, not decoded, by an ffmpeg of its own.
//! The last minute is always in memory, so a clip starts before the move
//! that triggered it, even one the detector noticed late or that only the
//! opener's sensor noticed, at its end. Nothing touches the disk until a
//! clip is finished.
//!
//! A clip is a folder like the ones `vision-lab/record.ps1` makes
//! (`sub.mkv`, `meross.csv`), plus `camera.csv`: what the live detector said
//! at the time.

use std::collections::VecDeque;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::{mpsc, watch};
use tracing::{info, warn};

use super::State;
use super::mkv::{Cluster, Splitter};
use super::source::record_args;
use super::watch::VisionStatus;
use crate::events::HubEvent;
use crate::meross::Position;
use crate::meross::watch::DoorStatus;

/// A clip being written; renamed once it's whole.
const PARTIAL: &str = ".partial";

/// Times are in seconds.
#[derive(Debug, Clone)]
pub struct RecordOptions {
    pub ffmpeg: PathBuf,
    /// Video kept from before the trigger.
    pub lead: f64,
    /// A clip ends once the door has been at rest this long.
    pub settle: f64,
    /// The longest clip, lead included.
    pub max: f64,
    /// The oldest clips are deleted to keep them all within this many bytes.
    pub max_bytes: u64,
    /// No video for this long restarts ffmpeg.
    pub stall: Duration,
}

impl RecordOptions {
    pub fn new(max_minutes: u32) -> Self {
        Self {
            ffmpeg: super::ffmpeg(),
            lead: 60.0,
            settle: 30.0,
            max: f64::from(max_minutes) * 60.0,
            max_bytes: 500_000_000,
            stall: Duration::from_secs(10),
        }
    }
}

/// A finished clip.
#[derive(Debug, PartialEq)]
pub struct Clip {
    /// Its first frame, Unix seconds.
    pub start: f64,
    pub video: Vec<u8>,
    pub sensor_csv: String,
    pub camera_csv: String,
}

struct Active {
    /// The clip's start: the trigger, less the lead.
    from: f64,
    /// The last trigger or change of the camera's state.
    touched: f64,
}

/// Decides what to keep. Every `t` is Unix seconds.
struct Recorder {
    lead: f64,
    settle: f64,
    max: f64,
    header: Vec<u8>,
    clusters: VecDeque<Cluster>,
    sensor: VecDeque<(f64, Option<Position>)>,
    camera: VecDeque<(f64, VisionStatus)>,
    position: Option<Position>,
    moving: bool,
    active: Option<Active>,
}

impl Recorder {
    fn new(opts: &RecordOptions) -> Self {
        Self {
            lead: opts.lead,
            settle: opts.settle,
            max: opts.max,
            header: Vec::new(),
            clusters: VecDeque::new(),
            sensor: VecDeque::new(),
            camera: VecDeque::new(),
            position: None,
            moving: false,
            active: None,
        }
    }

    /// A new video stream: the old one's pieces don't go with it, so a clip
    /// being recorded ends here.
    fn restart(&mut self, header: Vec<u8>) -> Option<Clip> {
        let clip = self.finish();
        self.clusters.clear();
        self.header = header;
        clip
    }

    fn cluster(&mut self, cluster: Cluster) {
        // ffmpeg can stamp the very first frame 0.
        if cluster.start <= 0.0 || (self.clusters.is_empty() && !cluster.keyframe) {
            return;
        }
        self.clusters.push_back(cluster);
    }

    /// The sensor was polled.
    fn sensor(&mut self, t: f64, position: Option<Position>) {
        self.sensor.push_back((t, position));
    }

    /// The detector read a frame.
    fn camera(&mut self, t: f64, status: VisionStatus) {
        self.camera.push_back((t, status));
    }

    fn event(&mut self, t: f64, event: &HubEvent) {
        match event {
            HubEvent::GarageDoorCamera { state, .. } => {
                self.moving = matches!(state, State::Opening | State::Closing);
                if self.moving {
                    self.trigger(t);
                } else if let Some(active) = &mut self.active {
                    active.touched = t;
                }
            }
            // The first reading isn't a change.
            HubEvent::GarageDoor { state, .. }
                if self.position.replace(*state).is_some_and(|p| p != *state) =>
            {
                self.trigger(t);
            }
            _ => {}
        }
    }

    fn trigger(&mut self, t: f64) {
        let from = t - self.lead;
        self.active
            .get_or_insert(Active { from, touched: t })
            .touched = t;
    }

    /// Call about once a second: ends the clip when it's time, and forgets
    /// what's too old to be in one.
    fn tick(&mut self, t: f64) -> Option<Clip> {
        let done = self.active.as_ref().is_some_and(|a| {
            let settled = !self.moving && t - a.touched >= self.settle;
            // The clock was set back: `t` is no use for telling.
            settled || t - a.from >= self.max || t < a.from
        });
        let clip = if done { self.finish() } else { None };
        if self.active.is_none() {
            self.forget_before(t - self.lead);
        }
        clip
    }

    fn forget_before(&mut self, from: f64) {
        // From the last keyframe at or before `from`.
        let first = self
            .clusters
            .iter()
            .rposition(|c| c.keyframe && c.start <= from)
            .unwrap_or(0);
        self.clusters.drain(..first);
        // Stamped later than now: the clock was set back.
        if self
            .clusters
            .front()
            .is_some_and(|c| c.start > from + self.lead + 60.0)
        {
            self.clusters.clear();
        }
        // The last sensor reading from before still holds at the start.
        let first = self.sensor.partition_point(|&(t, _)| t <= from);
        self.sensor.drain(..first.saturating_sub(1));
        let first = self.camera.partition_point(|&(t, _)| t < from);
        self.camera.drain(..first);
    }

    fn finish(&mut self) -> Option<Clip> {
        let from = self.active.take()?.from;
        self.forget_before(from);
        let start = self.clusters.front()?.start;
        let mut video = self.header.clone();
        for c in &self.clusters {
            video.extend_from_slice(&c.bytes);
        }
        let mut sensor_csv = String::from("unix_time,position\n");
        for (t, position) in &self.sensor {
            let position = position.map_or("error".into(), |p| p.to_string());
            let _ = writeln!(sensor_csv, "{t:.3},{position}");
        }
        let mut camera_csv = String::from("unix_time,state,travel,open_percent,dx,dy\n");
        for (t, s) in &self.camera {
            let percent = s.open_percent.map_or(String::new(), |p| p.to_string());
            let (dx, dy) = s.offset;
            let _ = writeln!(
                camera_csv,
                "{t:.3},{},{:.1},{percent},{dx:.1},{dy:.1}",
                s.state, s.travel
            );
        }
        Some(Clip {
            start,
            video,
            sensor_csv,
            camera_csv,
        })
    }
}

/// Writes the clip to its own folder in `dir`, named by its start (Unix
/// seconds), then deletes the oldest clips beyond `max_bytes`.
fn save(dir: &Path, clip: &Clip, max_bytes: u64) -> Result<PathBuf> {
    let partial = dir.join(PARTIAL);
    if partial.exists() {
        // Left by a hub that stopped while writing.
        std::fs::remove_dir_all(&partial)?;
    }
    std::fs::create_dir_all(&partial)?;
    std::fs::write(partial.join("sub.mkv"), &clip.video)?;
    std::fs::write(partial.join("meross.csv"), &clip.sensor_csv)?;
    std::fs::write(partial.join("camera.csv"), &clip.camera_csv)?;
    let folder = dir.join(format!("{}", clip.start as u64));
    std::fs::rename(&partial, &folder)?;
    delete_oldest(dir, max_bytes)?;
    Ok(folder)
}

fn delete_oldest(dir: &Path, max_bytes: u64) -> Result<()> {
    let mut clips = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        // Only what `save` made.
        let Some(start) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u64>().ok())
        else {
            continue;
        };
        let mut size = 0;
        for file in std::fs::read_dir(entry.path())? {
            size += file?.metadata()?.len();
        }
        clips.push((start, size, entry.path()));
    }
    clips.sort();
    let mut total: u64 = clips.iter().map(|c| c.1).sum();
    for (_, size, path) in clips {
        if total <= max_bytes {
            break;
        }
        std::fs::remove_dir_all(&path)?;
        info!(clip = %path.display(), "deleted the oldest door recording to make room");
        total -= size;
    }
    Ok(())
}

enum Video {
    /// A new stream, with its header.
    Started(Vec<u8>),
    Cluster(Cluster),
}

/// Copies the camera's stream for as long as anyone listens, restarting
/// ffmpeg when it stops.
async fn read_video(url: String, opts: RecordOptions, out: mpsc::Sender<Video>) {
    let mut backoff = Duration::from_secs(2);
    while !out.is_closed() {
        match copy_stream(&url, &opts, &out, &mut backoff).await {
            Ok(()) => return,
            Err(e) => warn!("recording the door's camera stopped: {e:#}"),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

/// `Ok` once nobody listens.
async fn copy_stream(
    url: &str,
    opts: &RecordOptions,
    out: &mpsc::Sender<Video>,
    backoff: &mut Duration,
) -> Result<()> {
    let mut child = Command::new(&opts.ffmpeg)
        .args(record_args(url))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("starting {}", opts.ffmpeg.display()))?;
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut splitter = Splitter::default();
    let mut started = false;
    let mut buf = vec![0; 64 * 1024];
    loop {
        let n = tokio::time::timeout(opts.stall, stdout.read(&mut buf))
            .await
            .context("no video from the camera")??;
        if n == 0 {
            bail!("ffmpeg stopped");
        }
        for cluster in splitter.push(&buf[..n])? {
            if !started {
                started = true;
                *backoff = Duration::from_secs(2);
                let header = splitter.header().to_vec();
                if out.send(Video::Started(header)).await.is_err() {
                    return Ok(());
                }
            }
            if out.send(Video::Cluster(cluster)).await.is_err() {
                return Ok(());
            }
        }
    }
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Runs until the task is dropped, saving clips in `dir`. `events` must be
/// subscribed before the door's watchers start, so the sensor's first
/// reading isn't taken for a change.
pub async fn record(
    url: String,
    dir: PathBuf,
    mut events: broadcast::Receiver<HubEvent>,
    mut sensor: watch::Receiver<DoorStatus>,
    mut camera: watch::Receiver<VisionStatus>,
    opts: RecordOptions,
) {
    let mut recorder = Recorder::new(&opts);
    let (tx, mut video) = mpsc::channel(16);
    let reader = read_video(url, opts.clone(), tx);
    tokio::pin!(reader);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let clip = tokio::select! {
            () = &mut reader => return,
            Some(v) = video.recv() => match v {
                Video::Started(header) => recorder.restart(header),
                Video::Cluster(cluster) => {
                    recorder.cluster(cluster);
                    None
                }
            },
            event = events.recv() => match event {
                Ok(event) => {
                    recorder.event(unix_now(), &event);
                    None
                }
                Err(RecvError::Lagged(_)) => None,
                Err(RecvError::Closed) => return,
            },
            Ok(()) = sensor.changed() => {
                let s = *sensor.borrow_and_update();
                recorder.sensor(unix_now(), s.position.filter(|_| s.online));
                None
            }
            Ok(()) = camera.changed() => {
                let s = *camera.borrow_and_update();
                recorder.camera(unix_now(), s);
                None
            }
            _ = tick.tick() => recorder.tick(unix_now()),
        };
        let Some(clip) = clip else { continue };
        let (dir, max_bytes) = (dir.clone(), opts.max_bytes);
        let saved = tokio::task::spawn_blocking(move || save(&dir, &clip, max_bytes)).await;
        match saved {
            Ok(Ok(folder)) => info!(clip = %folder.display(), "recorded the garage door"),
            Ok(Err(e)) => warn!("couldn't save the garage door recording: {e:#}"),
            Err(e) => warn!("couldn't save the garage door recording: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: f64 = 1_797_000_000.0;

    /// A recorder fed a cluster a second (a keyframe every other one), a
    /// tick a second and a sensor poll every 5 s.
    struct Sim {
        recorder: Recorder,
        now: f64,
        clips: Vec<(f64, Clip)>,
    }

    impl Sim {
        fn new() -> Self {
            let mut recorder = Recorder::new(&RecordOptions::new(5));
            recorder.restart(b"H".to_vec());
            Self {
                recorder,
                now: 0.0,
                clips: Vec::new(),
            }
        }

        fn run_to(&mut self, end: f64) {
            while self.now < end {
                let t = T0 + self.now;
                self.recorder.cluster(Cluster {
                    start: t,
                    keyframe: self.now % 2.0 == 0.0,
                    bytes: vec![b'c'],
                });
                if self.now % 5.0 == 0.0 {
                    self.recorder.sensor(t, self.recorder.position);
                }
                self.recorder.camera(t, VisionStatus::default());
                if let Some(clip) = self.recorder.tick(t) {
                    self.clips.push((self.now, clip));
                }
                self.now += 1.0;
            }
        }

        fn camera(&mut self, at: f64, state: State) {
            self.run_to(at);
            let door = "garage_door".into();
            self.recorder
                .event(T0 + at, &HubEvent::GarageDoorCamera { door, state });
        }

        fn sensor(&mut self, at: f64, state: Position) {
            self.run_to(at);
            let door = "garage_door".into();
            self.recorder
                .event(T0 + at, &HubEvent::GarageDoor { door, state });
        }

        /// (first frame, when it ended) of each clip.
        fn spans(&self) -> Vec<(f64, f64)> {
            self.clips
                .iter()
                .map(|(end, c)| (c.start - T0, *end))
                .collect()
        }
    }

    #[test]
    fn an_open_and_the_close_soon_after_are_one_clip_with_the_minute_before() {
        let mut sim = Sim::new();
        sim.sensor(1.0, Position::Closed);
        sim.camera(200.0, State::Opening);
        sim.sensor(203.0, Position::Open);
        sim.camera(220.0, State::Open);
        sim.camera(245.0, State::Closing);
        sim.camera(265.0, State::Closed);
        sim.sensor(268.0, Position::Closed);
        sim.run_to(600.0);
        assert_eq!(sim.spans(), [(140.0, 298.0)]);
        let clip = &sim.clips[0].1;
        assert!(clip.video.starts_with(b"Hccc"));
        let sensor: Vec<&str> = clip.sensor_csv.lines().collect();
        assert_eq!(sensor[..2], ["unix_time,position", "1797000140.000,closed"]);
        assert_eq!(
            clip.camera_csv.lines().nth(1),
            Some("1797000140.000,unknown,0.0,,0.0,0.0")
        );
    }

    #[test]
    fn a_false_opening_is_recorded_and_ends_though_the_state_stays_wrong() {
        let mut sim = Sim::new();
        sim.sensor(1.0, Position::Closed);
        sim.camera(100.0, State::Opening);
        sim.camera(111.0, State::Open);
        sim.run_to(3600.0);
        assert_eq!(sim.spans(), [(40.0, 141.0)]);
    }

    #[test]
    fn a_close_only_the_sensor_saw_has_the_whole_move() {
        let mut sim = Sim::new();
        sim.sensor(1.0, Position::Open);
        // Moved from about 175 to 195.
        sim.sensor(200.0, Position::Closed);
        sim.run_to(400.0);
        assert_eq!(sim.spans(), [(140.0, 230.0)]);
    }

    #[test]
    fn nothing_is_recorded_while_the_door_is_still() {
        let mut sim = Sim::new();
        sim.camera(1.0, State::Closed);
        sim.sensor(3.0, Position::Closed);
        sim.camera(100.0, State::Unknown);
        sim.camera(105.0, State::Closed);
        sim.run_to(1000.0);
        assert!(sim.clips.is_empty());
        // Only the last minute is kept.
        assert!(sim.recorder.clusters.len() <= 63);
        assert!(sim.recorder.camera.len() <= 61);
        assert!(sim.recorder.sensor.len() <= 14);
    }

    #[test]
    fn a_state_stuck_on_opening_stops_at_the_longest() {
        let mut sim = Sim::new();
        sim.camera(100.0, State::Opening);
        sim.run_to(3600.0);
        assert_eq!(sim.spans(), [(40.0, 340.0)]);
    }

    #[test]
    fn a_new_stream_ends_the_clip_with_what_there_is() {
        let mut sim = Sim::new();
        sim.camera(100.0, State::Opening);
        sim.run_to(110.0);
        let clip = sim.recorder.restart(b"N".to_vec()).unwrap();
        assert_eq!(clip.start, T0 + 40.0);
        assert!(clip.video.starts_with(b"H"));
        assert!(sim.recorder.restart(b"N".to_vec()).is_none());
    }

    #[test]
    fn the_clock_set_back_doesnt_leave_old_video_behind() {
        let mut sim = Sim::new();
        sim.run_to(5000.0);
        sim.now = 0.0;
        sim.run_to(200.0);
        assert_eq!(sim.recorder.clusters.front().unwrap().start, T0 + 138.0);
    }

    #[test]
    fn clips_are_saved_whole_and_the_oldest_go_first() {
        let dir = std::env::temp_dir().join(format!("hub-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let clip = |start| Clip {
            start,
            video: vec![0; 1000],
            sensor_csv: "s".into(),
            camera_csv: "c".into(),
        };
        // Left half-written; and a folder that isn't a clip.
        std::fs::create_dir_all(dir.join(PARTIAL)).unwrap();
        std::fs::create_dir_all(dir.join("keep")).unwrap();
        for start in [999.9, 1000.5, 1100.2] {
            save(&dir, &clip(start), 2500).unwrap();
        }
        let mut left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["1000", "1100", "keep"]);
        let files = std::fs::read_dir(dir.join("1100")).unwrap().count();
        assert_eq!(files, 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
