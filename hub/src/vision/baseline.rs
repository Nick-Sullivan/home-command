//! The detector's last accepted scores, kept in `vision-lab/baseline.json`.
//! What must not get worse is the total: the average of the clips' points
//! ([`Score::points`]). A single clip may, if the others make up for it.
//!
//! The file also holds a hash of the detector's code, and a test fails when
//! that's out of date: the footage never leaves the laptop, so CI can't score
//! the clips, but it can tell that they weren't scored.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::eval::Score;

/// The code that decides the door's state.
const DETECTOR: [&str; 4] = [
    include_str!("align.rs"),
    include_str!("frame.rs"),
    include_str!("motion.rs"),
    include_str!("signals.rs"),
];

/// SHA-256 in hex, the same whether git checked the files out with CRLF.
pub fn hash<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    for text in texts {
        ctx.update(text.replace("\r\n", "\n").as_bytes());
        ctx.update(&[0]);
    }
    let digest = ctx.finish();
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The detector's code, without its tests.
pub fn detector_hash() -> String {
    let code = DETECTOR.map(|text| text.split("#[cfg(test)]").next().unwrap_or(text));
    hash(code)
}

/// One clip's result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Hash of the clip's labels: points against other labels don't compare.
    pub labels: String,
    pub points: f64,
}

impl Entry {
    fn new(score: &Score) -> Self {
        Self {
            labels: score.labels.clone(),
            points: (score.points() * 100.0).round() / 100.0,
        }
    }
}

/// The average points of the clips scored both times against the same labels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Totals {
    pub was: f64,
    pub now: f64,
}

impl Totals {
    /// Scoring is repeatable, so any real drop counts.
    pub fn worse(&self) -> bool {
        self.now < self.was - 0.001
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Baseline {
    /// [`detector_hash`] when it was last accepted.
    pub detector: String,
    pub clips: BTreeMap<String, Entry>,
}

impl Baseline {
    /// Empty if there's no file yet.
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("in {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self)? + "\n";
        std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
    }

    /// The clip's points last time, if its labels are still the same.
    pub fn was(&self, score: &Score) -> Option<f64> {
        let old = self.clips.get(&score.name)?;
        (old.labels == score.labels).then_some(old.points)
    }

    /// `None` if no clip was scored both times.
    pub fn totals(&self, scores: &[Score]) -> Option<Totals> {
        let both: Vec<(f64, f64)> = scores
            .iter()
            .filter_map(|s| Some((self.was(s)?, Entry::new(s).points)))
            .collect();
        let n = both.len() as f64;
        (!both.is_empty()).then(|| Totals {
            was: both.iter().map(|b| b.0).sum::<f64>() / n,
            now: both.iter().map(|b| b.1).sum::<f64>() / n,
        })
    }

    /// Checks a run of every clip: the total isn't worse, and no clip has
    /// gone (leaving out a bad one would raise the total).
    pub fn check(&self, scores: &[Score]) -> Result<()> {
        let missing: Vec<&str> = self
            .clips
            .keys()
            .map(String::as_str)
            .filter(|name| !scores.iter().any(|s| s.name == *name))
            .collect();
        if !missing.is_empty() {
            bail!("clips missing: {}", missing.join(", "));
        }
        if let Some(t) = self.totals(scores)
            && t.worse()
        {
            bail!("the total got worse: {:.2}, was {:.2}", t.now, t.was);
        }
        Ok(())
    }

    /// The baseline after a run of every clip, if it passes [`Self::check`].
    pub fn accept(&self, scores: &[Score]) -> Result<Self> {
        self.check(scores)?;
        Ok(Self {
            detector: detector_hash(),
            clips: scores
                .iter()
                .map(|s| (s.name.clone(), Entry::new(s)))
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clip that scores `right` points.
    fn score(name: &str, right: f64) -> Score {
        Score {
            name: name.into(),
            labels: "labels".into(),
            accuracy: right / 100.0,
            changes: 1,
            expected_changes: 1,
            latencies: vec![("closed".into(), "opening".into(), Some(0.0))],
            percent_off: None,
            percent_cost: None,
        }
    }

    fn baseline() -> Baseline {
        Baseline::default()
            .accept(&[score("a", 90.0), score("b", 90.0)])
            .unwrap()
    }

    #[test]
    fn a_clip_may_get_worse_if_the_total_doesnt() {
        let b = baseline();
        assert!(b.check(&[score("a", 90.0), score("b", 90.0)]).is_ok());
        let traded = [score("a", 85.0), score("b", 96.0)];
        assert_eq!(b.accept(&traded).unwrap().clips["a"].points, 85.0);
        let worse = [score("a", 85.0), score("b", 94.0)];
        assert!(b.accept(&worse).is_err());
    }

    #[test]
    fn a_clip_can_break_only_if_the_rest_gain_as_much() {
        let mut broken = score("a", 90.0);
        broken.changes = 3;
        assert_eq!(broken.points(), 0.0);
        assert!(baseline().check(&[broken, score("b", 100.0)]).is_err());
    }

    #[test]
    fn new_and_relabelled_clips_dont_count_towards_the_comparison() {
        let mut relabelled = score("a", 10.0);
        relabelled.labels = "others".into();
        let scores = [relabelled, score("b", 90.0), score("new", 10.0)];
        let accepted = baseline().accept(&scores).unwrap();
        assert_eq!(accepted.clips.len(), 3);
        // From then on they do.
        assert!(
            accepted
                .check(&[score("b", 90.0), score("new", 9.0), scores[0].clone()])
                .is_err()
        );
    }

    #[test]
    fn leaving_a_clip_out_is_refused() {
        assert!(baseline().check(&[score("a", 100.0)]).is_err());
    }

    #[test]
    fn being_late_or_off_costs_points_and_early_earns_none() {
        let mut s = score("a", 100.0);
        s.latencies[0].2 = Some(-0.3);
        assert_eq!(s.points(), 100.0);
        s.latencies[0].2 = Some(2.0);
        assert_eq!(s.points(), 90.0);
        s.percent_cost = Some(4.0);
        assert_eq!(s.points(), 88.0);
    }

    #[test]
    fn line_endings_dont_change_the_hash() {
        assert_eq!(hash(["a\r\nb"]), hash(["a\nb"]));
        assert_ne!(hash(["ab", "c"]), hash(["a", "bc"]));
    }

    /// Keeps a detector that wasn't scored on the clips from being released:
    /// CI runs this, but doesn't have the clips.
    #[test]
    fn the_detector_has_been_scored() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../vision-lab/baseline.json");
        let baseline = Baseline::load(&path).unwrap();
        assert!(!baseline.clips.is_empty(), "no {}", path.display());
        assert!(
            baseline.detector == detector_hash(),
            "the detector changed since it was last scored: run `cargo vision-eval --accept`"
        );
    }
}
