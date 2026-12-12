//! Camera alignment and scene checks, from the vision lab's `align.py`.
//!
//! - [`Align::edges`] and [`Align::phase_correlate`] measure how far the
//!   picture moved since a reference (someone bumping the camera).
//! - [`usable`] spots a blown-out frame (something against the lens).
//! - [`thumbnail`] and [`similarity`] spot a sudden scene change (a hand
//!   over the lens, a light switched on or off).

use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::frame::{self, Gray, H, W};

/// Phase correlation works on this size: the frame padded with zeros to a
/// size the FFT is quick at, as OpenCV's `getOptimalDFTSize` picks.
const PAD_W: usize = 360;
const PAD_H: usize = 288;

/// The alignment kit: the mask and window, and the FFT plans.
pub struct Align {
    /// The whole picture except the timestamp (top) and the camera's name
    /// (bottom right).
    mask: Vec<f32>,
    /// OpenCV's `createHanningWindow`.
    window: Vec<f32>,
    rows: Arc<dyn Fft<f64>>,
    cols: Arc<dyn Fft<f64>>,
    rows_inv: Arc<dyn Fft<f64>>,
    cols_inv: Arc<dyn Fft<f64>>,
}

impl Default for Align {
    fn default() -> Self {
        Self::new()
    }
}

impl Align {
    pub fn new() -> Self {
        let mut mask = vec![0.0f32; W * H];
        for y in 40..275 {
            for x in 0..W {
                if !(y >= 250 && x >= 230) {
                    mask[y * W + x] = 1.0;
                }
            }
        }
        let hann = |i: usize, n: usize| {
            0.5 * (1.0 - (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos())
        };
        let mut window = vec![0.0f32; W * H];
        for y in 0..H {
            for x in 0..W {
                window[y * W + x] = (hann(y, H) * hann(x, W)).sqrt() as f32;
            }
        }
        let mut planner = FftPlanner::new();
        Self {
            mask,
            window,
            rows: planner.plan_fft_forward(PAD_W),
            cols: planner.plan_fft_forward(PAD_H),
            rows_inv: planner.plan_fft_inverse(PAD_W),
            cols_inv: planner.plan_fft_inverse(PAD_H),
        }
    }

    /// The frame's edges, scaled so lighting doesn't matter, masked and
    /// windowed: what [`Self::phase_correlate`] compares.
    pub fn edges(&self, g: &Gray) -> Vec<f32> {
        assert_eq!((g.w, g.h), (W, H));
        let m = frame::sobel_magnitude(&frame::blur3(g));
        let mut masked: Vec<f32> = m
            .data
            .iter()
            .zip(&self.mask)
            .filter(|&(_, &k)| k > 0.0)
            .map(|(&v, _)| v)
            .collect();
        let scale = percentile(&mut masked, 0.95) + 1e-3;
        m.data
            .iter()
            .zip(self.mask.iter().zip(&self.window))
            .map(|(&v, (&k, &win))| (v / scale).min(1.0) * k * win)
            .collect()
    }

    /// `cv2.phaseCorrelate(a, b)`: how far `b`'s picture moved from `a`'s
    /// (dx right, dy down), and how sure (the peak's share, 0–1).
    pub fn phase_correlate(&self, a: &[f32], b: &[f32]) -> (f64, f64, f64) {
        let fa = self.fft2(a);
        let fb = self.fft2(b);
        let mut c: Vec<Complex<f64>> = fa
            .iter()
            .zip(&fb)
            .map(|(x, y)| {
                let p = x * y.conj();
                p / (p.norm() + f64::EPSILON)
            })
            .collect();
        self.ifft2(&mut c);
        let n = (PAD_W * PAD_H) as f64;
        // Quadrants swapped, so zero shift is in the middle.
        let mut shifted = vec![0.0f64; PAD_W * PAD_H];
        for y in 0..PAD_H {
            for x in 0..PAD_W {
                let (sy, sx) = ((y + PAD_H / 2) % PAD_H, (x + PAD_W / 2) % PAD_W);
                shifted[sy * PAD_W + sx] = c[y * PAD_W + x].re / n;
            }
        }
        let mut peak = 0;
        for (i, &v) in shifted.iter().enumerate() {
            if v > shifted[peak] {
                peak = i;
            }
        }
        let (px, py) = ((peak % PAD_W) as isize, (peak / PAD_W) as isize);
        // OpenCV's weighted centroid over the 5x5 box around the peak.
        let (mut sum, mut cx, mut cy) = (0.0, 0.0, 0.0);
        for y in (py - 2).max(0)..=(py + 2).min(PAD_H as isize - 1) {
            for x in (px - 2).max(0)..=(px + 2).min(PAD_W as isize - 1) {
                let v = shifted[y as usize * PAD_W + x as usize];
                sum += v;
                cx += v * x as f64;
                cy += v * y as f64;
            }
        }
        let response = sum;
        let sum = sum + f64::EPSILON;
        let (cx, cy) = (cx / sum, cy / sum);
        (PAD_W as f64 / 2.0 - cx, PAD_H as f64 / 2.0 - cy, response)
    }

    fn fft2(&self, img: &[f32]) -> Vec<Complex<f64>> {
        assert_eq!(img.len(), W * H);
        let mut buf = vec![Complex::new(0.0, 0.0); PAD_W * PAD_H];
        for y in 0..H {
            for x in 0..W {
                buf[y * PAD_W + x].re = img[y * W + x] as f64;
            }
        }
        self.transform(&mut buf, &self.rows, &self.cols);
        buf
    }

    fn ifft2(&self, buf: &mut [Complex<f64>]) {
        self.transform(buf, &self.rows_inv, &self.cols_inv);
    }

    fn transform(
        &self,
        buf: &mut [Complex<f64>],
        rows: &Arc<dyn Fft<f64>>,
        cols: &Arc<dyn Fft<f64>>,
    ) {
        rows.process(buf);
        let mut t = vec![Complex::new(0.0, 0.0); PAD_W * PAD_H];
        for y in 0..PAD_H {
            for x in 0..PAD_W {
                t[x * PAD_H + y] = buf[y * PAD_W + x];
            }
        }
        cols.process(&mut t);
        for y in 0..PAD_H {
            for x in 0..PAD_W {
                buf[y * PAD_W + x] = t[x * PAD_H + y];
            }
        }
    }
}

/// numpy's default (linear) percentile, `q` in 0–1. Reorders `values`.
fn percentile(values: &mut [f32], q: f64) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let pos = q * (values.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let frac = (pos - lo as f64) as f32;
    let (_, &mut a, rest) = values.select_nth_unstable_by(lo, f32::total_cmp);
    if frac == 0.0 || rest.is_empty() {
        return a;
    }
    let b = rest.iter().copied().fold(f32::INFINITY, f32::min);
    a + (b - a) * frac
}

/// False for a blinded frame: mostly blown out. Dark frames are kept: just
/// after a daytime close the garage is near black, but the gap under the
/// door still shows.
pub fn usable(g: &Gray) -> bool {
    g.share_at_least(245.0) < 0.6
}

/// A small normalised edge map of the whole picture (timestamp rows left
/// out), for comparing scenes whatever the exposure.
pub fn thumbnail(g: &Gray) -> Vec<f32> {
    let small = frame::shrink(g, 44, 36);
    let cropped = Gray {
        w: 44,
        h: 31,
        data: small.data[5 * 44..].to_vec(),
    };
    let mut m = frame::sobel_magnitude(&cropped).data;
    let mean = m.iter().sum::<f32>() / m.len() as f32;
    m.iter_mut().for_each(|v| *v -= mean);
    let norm = m.iter().map(|v| v * v).sum::<f32>().sqrt() + 1e-6;
    m.iter_mut().for_each(|v| *v /= norm);
    m
}

/// How alike two thumbnails are: about 0.8–1 for the same scene (exposure
/// changes and the door moving included), about 0 for a hand over the lens
/// or a light switched on or off.
pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture with detail everywhere and no repeats (so only one shift
    /// lines it up), from a fixed pseudo-random sequence.
    fn scene() -> Gray {
        let mut g = Gray::new(W, H);
        let mut s: u32 = 12345;
        for v in &mut g.data {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            *v = ((s >> 16) & 0xff) as f32;
        }
        frame::blur3(&frame::blur3(&g))
    }

    /// The picture moved by (dx, dy) whole pixels, wrapping round.
    fn moved(g: &Gray, dx: isize, dy: isize) -> Gray {
        let mut out = Gray::new(g.w, g.h);
        for y in 0..g.h {
            for x in 0..g.w {
                let sx = (x as isize - dx).rem_euclid(g.w as isize) as usize;
                let sy = (y as isize - dy).rem_euclid(g.h as isize) as usize;
                out.data[y * g.w + x] = g.at(sx, sy);
            }
        }
        out
    }

    #[test]
    fn phase_correlation_finds_how_far_the_picture_moved() {
        let al = Align::new();
        let a = scene();
        // OpenCV gives (-3.0, +5.0) for this kind of move: left 3, down 5.
        let b = moved(&a, -3, 5);
        let (dx, dy, response) = al.phase_correlate(&a.data, &b.data);
        assert!(
            (dx + 3.0).abs() < 0.2 && (dy - 5.0).abs() < 0.2,
            "{dx} {dy}"
        );
        assert!(response > 0.5, "{response}");
    }

    #[test]
    fn edges_line_up_after_a_bump() {
        let al = Align::new();
        let a = scene();
        let b = moved(&a, 15, -1);
        let (dx, dy, response) = al.phase_correlate(&al.edges(&a), &al.edges(&b));
        assert!(
            (dx - 15.0).abs() < 0.5 && (dy + 1.0).abs() < 0.5,
            "{dx} {dy}"
        );
        assert!(response > 0.12, "{response}");
    }

    #[test]
    fn a_blown_out_frame_is_unusable() {
        let mut g = scene();
        assert!(usable(&g));
        g.data
            .iter_mut()
            .take(W * H * 7 / 10)
            .for_each(|v| *v = 255.0);
        assert!(!usable(&g));
    }

    #[test]
    fn the_same_scene_is_similar_and_another_is_not() {
        let a = scene();
        let mut brighter = a.clone();
        brighter.data.iter_mut().for_each(|v| *v = *v * 1.5 + 10.0);
        let (ta, tb) = (thumbnail(&a), thumbnail(&brighter));
        assert!(similarity(&ta, &tb) > 0.99);
        let other = moved(&a, 40, 40);
        assert!(similarity(&ta, &thumbnail(&other)) < 0.2);
    }

    #[test]
    fn percentile_interpolates_like_numpy() {
        let mut v = vec![4.0, 1.0, 3.0, 2.0, 5.0];
        assert_eq!(percentile(&mut v, 0.95), 4.8);
        let mut v = vec![7.0];
        assert_eq!(percentile(&mut v, 0.95), 7.0);
    }
}
