//! The two signals read off the door, from the vision lab's `methods.py`:
//! the door's bottom edge ([`EdgeTracker`]) and how far its panels moved
//! ([`shift_profile`] and [`panel_shift`]).

use super::Framing;
use super::frame::Gray;

/// Each strip's mean brightness per row, normalised.
fn profiles(g: &Gray, f: &Framing, rows: (usize, usize)) -> Vec<Vec<f64>> {
    f.strips
        .iter()
        .map(|&strip| {
            let p = g.row_means(strip, rows);
            let (mean, std) = mean_std(&p);
            p.iter().map(|v| (v - mean) / (std + 1e-3)).collect()
        })
        .collect()
}

/// Mean and population standard deviation (numpy's defaults).
fn mean_std(v: &[f64]) -> (f64, f64) {
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let var = v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64;
    (mean, var.sqrt())
}

/// How strongly each row of `edge_rows` is "brighter below", averaged over
/// the strips, in standard deviations of each strip's profile.
pub fn edge_gradient(g: &Gray, f: &Framing) -> Vec<f64> {
    let ps = profiles(g, f, f.edge_rows);
    let n = ps[0].len();
    let mut out = vec![0.0; n];
    for p in &ps {
        // g[i] = p[i+1] + p[i+2] - p[i-1] - p[i-2]; the ends stay 0.
        for i in 3..n.saturating_sub(3) {
            out[i] += p[i + 1] + p[i + 2] - p[i - 1] - p[i - 2];
        }
    }
    out.iter_mut().for_each(|v| *v /= ps.len() as f64);
    out
}

/// Index of the first largest value.
fn argmax(v: &[f64]) -> usize {
    let mut best = 0;
    for (i, &x) in v.iter().enumerate() {
        if x > v[best] {
            best = i;
        }
    }
    best
}

/// Follows the door's bottom edge from frame to frame.
///
/// `row` is `None` while no edge is seen: the door is closed (no light under
/// it), fully open (the edge is behind the header), or not found yet. An
/// edge is picked up when a step stronger than START appears where the door
/// can be: near the floor after it was lost there, near the top after it
/// was lost there, anywhere otherwise (the lowest one, since seams above
/// the edge look like edges too). After that it's looked for only within
/// WINDOW rows of where it should be, so it can't jump to a seam. While
/// it's weaker than LOSE it coasts at its last speed, and it's dropped
/// after LOSE_FRAMES such frames.
#[derive(Debug, Clone, Default)]
pub struct EdgeTracker {
    pub row: Option<f64>,
    /// Rows per frame, smoothed.
    pub speed: f64,
    pub strength: f64,
    /// Frames in a row it has coasted for, unseen.
    pub weak: u32,
    /// Where it was last dropped.
    pub lost_at: Option<f64>,
}

impl EdgeTracker {
    const START: f64 = 3.0;
    const LOSE: f64 = 0.8;
    const WINDOW: isize = 4;
    const LOSE_FRAMES: u32 = 30;

    fn acquire(&mut self, g: &[f64], f: &Framing) {
        let y0 = f.edge_rows.0 as f64;
        let peaks = (1..g.len().saturating_sub(1)).filter(|&i| {
            g[i] >= Self::START && g[i] >= g[i - 1] && g[i] >= g[i + 1] && {
                let row = y0 + i as f64;
                match self.lost_at {
                    Some(lost) if lost >= f.bottom => row >= f.bottom,
                    Some(lost) if lost <= f.top => row <= f.top,
                    _ => true,
                }
            }
        });
        if let Some(i) = peaks.max() {
            self.row = Some(y0 + i as f64);
            self.strength = g[i];
            self.weak = 0;
            self.speed = 0.0;
        }
    }

    pub fn update(&mut self, frame: &Gray, f: &Framing) -> Option<f64> {
        let g = edge_gradient(frame, f);
        let Some(row) = self.row else {
            self.acquire(&g, f);
            return self.row;
        };
        let (y0, y1) = (f.edge_rows.0 as f64, f.edge_rows.1 as f64);
        let expected = row + self.speed;
        // Python's round() rounds halves to even.
        let c = expected.round_ties_even() as isize - f.edge_rows.0 as isize;
        let lo = (c - Self::WINDOW).max(1);
        let hi = (c + Self::WINDOW + 1).min(g.len() as isize - 1);
        if lo >= hi {
            // Coasted out of range.
            self.lost_at = Some(row);
            self.row = None;
            return None;
        }
        let (lo, hi) = (lo as usize, hi as usize);
        let i = lo + argmax(&g[lo..hi]);
        self.strength = g[i];
        if self.strength < Self::LOSE {
            self.weak += 1;
            let coasted = expected.clamp(y0, y1);
            self.row = Some(coasted);
            if self.weak >= Self::LOSE_FRAMES {
                self.lost_at = Some(coasted);
                self.row = None;
            }
            return self.row;
        }
        self.weak = 0;
        // Sub-pixel: a parabola through the peak and its neighbours.
        let (a, b, d) = (g[i - 1], g[i], g[i + 1]);
        let den = a - 2.0 * b + d;
        let off = if den < 0.0 { 0.5 * (a - d) / den } else { 0.0 };
        let new = y0 + i as f64 + off;
        self.speed = 0.9 * self.speed + 0.1 * (new - row);
        self.row = Some(new);
        self.row
    }
}

/// The door's vertical gradient profile (averaged over the strips),
/// normalised, for measuring how far the panels moved between frames.
pub fn shift_profile(g: &Gray, f: &Framing) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    for &strip in &f.strips {
        let p = g.row_means(strip, f.shift_rows);
        let d: Vec<f64> = p.windows(2).map(|w| w[1] - w[0]).collect();
        let (mean, std) = mean_std(&d);
        if out.is_empty() {
            out = vec![0.0; d.len()];
        }
        for (o, v) in out.iter_mut().zip(&d) {
            *o += (v - mean) / (std + 1e-3);
        }
    }
    out.iter_mut().for_each(|v| *v /= f.strips.len() as f64);
    out
}

/// How bright the door is, 0–255, over the rows [`shift_profile`] measures.
pub fn door_brightness(g: &Gray, f: &Framing) -> f64 {
    let strips = f.strips.iter().map(|&strip| {
        let rows = g.row_means(strip, f.shift_rows);
        rows.iter().sum::<f64>() / rows.len() as f64
    });
    strips.sum::<f64>() / f.strips.len() as f64
}

/// The largest shift [`panel_shift`] looks for, in rows.
const MAX_SHIFT: isize = 8;

/// How many rows the door's pattern moved from `before` to `after`
/// (negative: up, i.e. opening), and the correlation at that shift.
pub fn panel_shift(before: &[f64], after: &[f64]) -> (f64, f64) {
    let n = before.len() as isize;
    let mut scores = [0.0f64; (2 * MAX_SHIFT + 1) as usize];
    let (mut best, mut best_s) = (-2.0, 0isize);
    for s in -MAX_SHIFT..=MAX_SHIFT {
        let a = &before[(-s).max(0) as usize..(n - s.max(0)) as usize];
        let b = &after[s.max(0) as usize..(n - (-s).max(0)) as usize];
        let c = correlation(a, b);
        scores[(s + MAX_SHIFT) as usize] = c;
        if c > best {
            best = c;
            best_s = s;
        }
    }
    let mut off = 0.0;
    if -MAX_SHIFT < best_s && best_s < MAX_SHIFT {
        let k = (best_s + MAX_SHIFT) as usize;
        let (a, b, d) = (scores[k - 1], scores[k], scores[k + 1]);
        let den = a - 2.0 * b + d;
        if den < 0.0 {
            off = 0.5 * (a - d) / den;
        }
    }
    (best_s as f64 + off, best)
}

/// How alike two profiles are: 1 the same, around 0 unrelated.
pub fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let ma = a.iter().sum::<f64>() / a.len() as f64;
    let mb = b.iter().sum::<f64>() / b.len() as f64;
    let (mut dot, mut na, mut nb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (x - ma, y - mb);
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    dot / (na.sqrt() * nb.sqrt() + 1e-6)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{door_frame, framing};
    use super::*;

    #[test]
    fn panel_shift_measures_a_known_move() {
        let f = framing();
        let before = shift_profile(&door_frame(200.0, 0.0), &f);
        // The door went up 3 rows.
        let after = shift_profile(&door_frame(197.0, 0.0), &f);
        let (s, corr) = panel_shift(&before, &after);
        assert!((s + 3.0).abs() < 0.3, "{s}");
        assert!(corr > 0.8, "{corr}");
        let (s, _) = panel_shift(&before, &before);
        assert!(s.abs() < 0.05, "{s}");
    }

    #[test]
    fn the_tracker_follows_the_bottom_edge() {
        let f = framing();
        let mut t = EdgeTracker::default();
        assert!(t.update(&door_frame(200.0, 0.0), &f).is_some());
        let mut row = 200.0;
        for _ in 0..40 {
            row -= 0.5;
            let seen = t.update(&door_frame(row, 0.0), &f).unwrap();
            assert!((seen - row).abs() < 1.5, "{seen} vs {row}");
        }
    }
}
