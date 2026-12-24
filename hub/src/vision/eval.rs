//! Scores the [`Detector`] on clips recorded with `vision-lab/record.ps1`
//! and labelled in their `labels.csv`, with the same scorecard as the lab's
//! `evaluate.py`: per clip, the share of frames in the right state
//! (ignoring [`TOLERANCE`] either side of each labelled change), how often
//! the state changed against how often it should have, how long each change
//! took to show, and how far off the percentage was during moves, if the clip
//! has a `percent.csv` (`vision-lab/percent.py`). [`super::baseline`] compares
//! the scores with the best so far.
//!
//! The clips are personal footage and stay on the laptop
//! (`vision-lab/data/`, gitignored).

use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, bail};

use super::baseline;
use super::frame::{Gray, H, W};
use super::source::decode_args;
use super::{Detector, Framing, State};
use crate::meross::Position;

/// Seconds either side of a labelled change that aren't scored.
pub const TOLERANCE: f64 = 0.3;

/// Average points the percentage may be off by over a clip's moves.
pub const PERCENT_OFF: f64 = 12.0;

/// The labelled clips in `data`, by name.
pub fn labelled(data: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(data).with_context(|| format!("reading {}", data.display()))? {
        let dir = entry?.path();
        if dir.join("sub.mkv").exists() && dir.join("labels.csv").exists() {
            names.push(entry_name(&dir));
        }
    }
    names.sort();
    Ok(names)
}

fn entry_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A labelled stretch of a clip, in seconds from its first frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub state: String,
}

pub struct Clip {
    pub name: String,
    video: PathBuf,
    /// Each frame's arrival time, Unix seconds.
    pub times: Vec<f64>,
    /// The opener's sensor alongside: (Unix seconds, reading).
    pub sensor: Vec<(f64, Option<Position>)>,
    pub labels: Vec<Segment>,
    /// How far open the door is: (seconds from the first frame, percent).
    pub percent: Vec<(f64, f64)>,
    /// Hash of the label files.
    pub labels_hash: String,
}

impl Clip {
    pub fn load(data: &Path, name: &str, ffmpeg: &Path) -> Result<Self> {
        let dir = data.join(name);
        let video = dir.join("sub.mkv");
        Ok(Self {
            name: name.into(),
            times: frame_times(ffmpeg, &video)?,
            sensor: sensor_csv(&dir.join("meross.csv"))?,
            labels: labels_csv(&dir.join("labels.csv"))?,
            percent: percent_csv(&dir.join("percent.csv"))?,
            labels_hash: labels_hash(&dir)?,
            video,
        })
    }

    /// The sensor's last reading at `t`. Before the first, that one: a clip
    /// can start just ahead of it, and the live hub would have had one.
    pub fn sensor_at(&self, t: f64) -> Option<Position> {
        let mut state = self.sensor.first().and_then(|&(_, reading)| reading);
        for &(when, reading) in &self.sensor {
            if when > t {
                break;
            }
            state = reading;
        }
        state
    }

    /// The labelled percentage at `rel` s, while the door is moving.
    fn percent_at(&self, rel: f64) -> Option<f64> {
        let (state, _) = self.label_at(rel);
        if state != "opening" && state != "closing" {
            return None;
        }
        let i = self.percent.partition_point(|&(t, _)| t < rel - 0.001);
        self.percent.get(i).map(|&(_, p)| p)
    }

    /// The labelled state at `rel` s, and whether it's within TOLERANCE of a
    /// change.
    fn label_at(&self, rel: f64) -> (&str, bool) {
        let near = self.labels[1..]
            .iter()
            .any(|s| (rel - s.start).abs() < TOLERANCE);
        let state = self
            .labels
            .iter()
            .find(|s| s.start <= rel && rel < s.end)
            .or(self.labels.last())
            .map_or("", |s| s.state.as_str());
        (state, near)
    }
}

/// Arrival times from the container (record.ps1 keeps them absolute).
/// ffmpeg gives the first keyframe pts 0; it gets the next frame's time
/// minus one frame instead.
fn frame_times(ffmpeg: &Path, video: &Path) -> Result<Vec<f64>> {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-copyts", "-i"])
        .arg(video)
        .args([
            "-map", "0:v", "-c", "copy", "-copyts", "-f", "framecrc", "-",
        ])
        .stderr(Stdio::null())
        .output()
        .with_context(|| format!("running {}", ffmpeg.display()))?;
    if !out.status.success() {
        bail!("ffmpeg couldn't read {}", video.display());
    }
    let mut t: Vec<f64> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split(',').nth(1)?.trim().parse::<i64>().ok())
        .map(|ms| ms as f64 / 1000.0) // matroska: milliseconds
        .collect();
    if t.len() > 2 && t[0] == 0.0 {
        t[0] = t[1] - (t[2] - t[1]);
    }
    Ok(t)
}

fn sensor_csv(path: &Path) -> Result<Vec<(f64, Option<Position>)>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(text
        .lines()
        .skip(1)
        .filter_map(|line| {
            let (when, position) = line.split_once(',')?;
            let position = match position.trim() {
                "open" => Some(Position::Open),
                "closed" => Some(Position::Closed),
                _ => None,
            };
            Some((when.trim().parse().ok()?, position))
        })
        .collect())
}

/// `time_s,percent,...`; empty if the clip has none.
fn percent_csv(path: &Path) -> Result<Vec<(f64, f64)>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    text.lines()
        .skip(1)
        .map(|line| {
            let mut cols = line.split(',').map(|c| c.trim().parse::<f64>());
            match (cols.next(), cols.next()) {
                (Some(Ok(t)), Some(Ok(percent))) => Ok((t, percent)),
                _ => bail!("bad line {line:?} in {}", path.display()),
            }
        })
        .collect()
}

fn labels_hash(dir: &Path) -> Result<String> {
    let labels = std::fs::read_to_string(dir.join("labels.csv"))?;
    let percent = dir.join("percent.csv");
    let percent = if percent.exists() {
        std::fs::read_to_string(percent)?
    } else {
        String::new()
    };
    Ok(baseline::hash([labels.as_str(), percent.as_str()]))
}

/// `start_s,end_s,state,...`; notes (the last column) never hold commas.
fn labels_csv(path: &Path) -> Result<Vec<Segment>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    parse_labels(&text).with_context(|| format!("in {}", path.display()))
}

pub fn parse_labels(text: &str) -> Result<Vec<Segment>> {
    let mut segs = Vec::new();
    for line in text.lines().skip(1).filter(|l| !l.trim().is_empty()) {
        let cols: Vec<&str> = line.splitn(4, ',').collect();
        let [start, end, state, ..] = cols[..] else {
            bail!("bad line {line:?}");
        };
        segs.push(Segment {
            start: start.trim().parse()?,
            end: end.trim().parse()?,
            state: state.trim().into(),
        });
    }
    if segs.is_empty() {
        bail!("no labels");
    }
    Ok(segs)
}

/// Decoded frames, read from an ffmpeg child.
struct Decoder {
    child: Child,
    buf: Vec<u8>,
}

impl Decoder {
    fn start(ffmpeg: &Path, video: &Path) -> Result<Self> {
        let child = Command::new(ffmpeg)
            .args(decode_args(&video.to_string_lossy(), false))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            // It warns about every pair of frames with the same timestamp;
            // evaluate() notices if it stopped early.
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("running {}", ffmpeg.display()))?;
        Ok(Self {
            child,
            buf: vec![0; W * H * 3],
        })
    }
}

impl Iterator for Decoder {
    type Item = Gray;
    fn next(&mut self) -> Option<Gray> {
        let out = self.child.stdout.as_mut()?;
        out.read_exact(&mut self.buf).ok()?;
        Some(Gray::from_bgr(W, H, &self.buf))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug, Clone)]
pub struct Score {
    pub name: String,
    /// Hash of the labels it was scored against.
    pub labels: String,
    pub accuracy: f64,
    pub changes: usize,
    pub expected_changes: usize,
    /// Per labelled change: from, to, and how late it showed (`None`: never).
    pub latencies: Vec<(String, String, Option<f64>)>,
    /// Points the percentage was off by during moves: average and worst.
    pub percent_off: Option<(f64, f64)>,
    /// The same average, but a frame with no percentage counts as
    /// [`PERCENT_OFF`], so that not showing one isn't a gain.
    pub percent_cost: Option<f64>,
}

/// Points lost per second the changes show late, on average...
const LATE_COST: f64 = 5.0;
/// ...and per point the percentage is off by, on average.
const PERCENT_COST: f64 = 0.5;

impl Score {
    /// Every labelled change seen, no others, and the percentage about right.
    pub fn passes(&self) -> bool {
        self.changes == self.expected_changes
            && self.latencies.iter().all(|(_, _, d)| d.is_some())
            && self.percent_off.is_none_or(|(mean, _)| mean <= PERCENT_OFF)
    }
}

impl Score {
    /// The clip's result as one number: the percent of frames right, less
    /// what lateness and a wrong percentage cost. 0 if it doesn't pass.
    pub fn points(&self) -> f64 {
        if !self.passes() {
            return 0.0;
        }
        let late: f64 = self
            .latencies
            .iter()
            .filter_map(|(_, _, d)| *d)
            .map(|d| d.max(0.0))
            .sum();
        let late = late / self.latencies.len().max(1) as f64;
        let off = self.percent_cost.unwrap_or(0.0);
        (self.accuracy * 100.0 - LATE_COST * late - PERCENT_COST * off).max(0.0)
    }
}

impl fmt::Display for Score {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lat: Vec<String> = self
            .latencies
            .iter()
            .map(|(a, b, d)| match d {
                Some(d) => format!("{a}->{b} {d:+.1}s"),
                None => format!("{a}->{b} never"),
            })
            .collect();
        write!(
            f,
            "{:22} {:5.1}% right, {} changes (want {}); {}",
            self.name,
            self.accuracy * 100.0,
            self.changes,
            self.expected_changes,
            lat.join(", ")
        )?;
        if let Some((mean, worst)) = self.percent_off {
            write!(f, "; percent off by {mean:.1} (worst {worst:.0})")?;
        }
        Ok(())
    }
}

/// Clips scored at once: each has an ffmpeg of its own.
const AT_ONCE: usize = 4;

/// Scores several clips, in the order given. `dump` names a clip whose
/// frames' readings to return too (see [`evaluate`]).
pub fn evaluate_all(
    data: &Path,
    names: &[String],
    ffmpeg: &Path,
    framing: &Framing,
    dump: Option<&str>,
) -> Result<(Vec<Score>, Vec<u8>)> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(name) = names.get(i) else {
                return done;
            };
            let mut dumped = Vec::new();
            let score = Clip::load(data, name, ffmpeg).and_then(|clip| {
                let out: Option<&mut dyn Write> = if dump == Some(name.as_str()) {
                    Some(&mut dumped)
                } else {
                    None
                };
                evaluate(&clip, ffmpeg, framing, out)
            });
            done.push((i, score, dumped));
        }
    };
    let mut done: Vec<_> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..AT_ONCE).map(|_| s.spawn(work)).collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().expect("scoring a clip panicked"))
            .collect()
    });
    done.sort_by_key(|&(i, ..)| i);
    let (mut scores, mut dumped) = (Vec::new(), Vec::new());
    for (_, score, lines) in done {
        scores.push(score?);
        dumped.extend(lines);
    }
    Ok((scores, dumped))
}

/// Runs the detector over a clip and scores it. With `dump`, writes each
/// frame's reading there (seconds, state, travel, percent open, camera
/// offset, sensor).
pub fn evaluate(
    clip: &Clip,
    ffmpeg: &Path,
    framing: &Framing,
    mut dump: Option<&mut dyn Write>,
) -> Result<Score> {
    let mut detector = Detector::new(framing.clone());
    let t0 = *clip.times.first().context("no frames")?;
    let mut states: Vec<(f64, State)> = Vec::with_capacity(clip.times.len());
    let mut off: Vec<f64> = Vec::new();
    let mut unknown = 0usize;
    for (gray, &t) in Decoder::start(ffmpeg, &clip.video)?.zip(&clip.times) {
        let sensor = clip.sensor_at(t);
        let r = detector.update(&gray, t, sensor);
        if let Some(out) = dump.as_mut() {
            let sensor = sensor.map_or("?".into(), |p| p.to_string());
            writeln!(
                out,
                "{:7.2} {:8} {:6.1} {:>4} {:+6.1} {:+6.1} {sensor}",
                t - t0,
                r.state.to_string(),
                r.travel,
                r.open_percent.map_or("-".into(), |p| p.to_string()),
                r.dx,
                r.dy
            )?;
        }
        states.push((t - t0, r.state));
        match (clip.percent_at(t - t0), r.open_percent) {
            (Some(want), Some(got)) => off.push((f64::from(got) - want).abs()),
            (Some(_), None) => unknown += 1,
            (None, _) => {}
        }
    }
    if states.len() < clip.times.len() {
        bail!(
            "{}: only {} of {} frames decoded",
            clip.name,
            states.len(),
            clip.times.len()
        );
    }

    let (mut counted, mut right) = (0usize, 0usize);
    for &(rel, state) in &states {
        let (want, near) = clip.label_at(rel);
        if !near {
            counted += 1;
            right += usize::from(state.to_string() == want);
        }
    }
    let changes = states.windows(2).filter(|w| w[0].1 != w[1].1).count();
    let latencies = clip
        .labels
        .windows(2)
        .map(|w| {
            let (prev, seg) = (&w[0], &w[1]);
            let hit = states
                .iter()
                .find(|&&(rel, s)| rel >= seg.start - TOLERANCE && s.to_string() == seg.state)
                .map(|&(rel, _)| rel - seg.start);
            (prev.state.clone(), seg.state.clone(), hit)
        })
        .collect();
    Ok(Score {
        name: clip.name.clone(),
        labels: clip.labels_hash.clone(),
        accuracy: right as f64 / counted.max(1) as f64,
        changes,
        expected_changes: clip.labels.len() - 1,
        latencies,
        percent_cost: (off.len() + unknown > 0).then(|| {
            let sum = off.iter().sum::<f64>() + unknown as f64 * PERCENT_OFF;
            sum / (off.len() + unknown) as f64
        }),
        percent_off: (!off.is_empty()).then(|| {
            let mean = off.iter().sum::<f64>() / off.len() as f64;
            (mean, off.iter().copied().fold(0.0, f64::max))
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_parse_with_notes_and_empty_columns() {
        let segs = parse_labels(
            "start_s,end_s,state,position_pct,note\n\
             0.0,3.4,closed,0,car inside; IR\n\
             3.4,20.3,opening,,\n",
        )
        .unwrap();
        assert_eq!(segs.len(), 2);
        assert_eq!(
            segs[1],
            Segment {
                start: 3.4,
                end: 20.3,
                state: "opening".into()
            }
        );
        assert!(parse_labels("start_s,end_s,state\n").is_err());
    }
}
