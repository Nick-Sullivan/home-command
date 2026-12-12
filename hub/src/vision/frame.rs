//! Greyscale frames and the few image operations the detector needs. Each
//! one matches what OpenCV does (the vision lab used OpenCV), so the lab's
//! measurements and thresholds carry over unchanged.

/// The substream's size, which every region in [`super::Framing`] is in.
pub const W: usize = 352;
pub const H: usize = 288;

#[derive(Debug, Clone, PartialEq)]
pub struct Gray {
    pub w: usize,
    pub h: usize,
    /// Row-major, 0–255.
    pub data: Vec<f32>,
}

impl Gray {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            data: vec![0.0; w * h],
        }
    }

    /// From packed BGR bytes (what ffmpeg's `-pix_fmt bgr24` writes), with
    /// OpenCV's `COLOR_BGR2GRAY` fixed-point weights and rounding.
    pub fn from_bgr(w: usize, h: usize, bgr: &[u8]) -> Self {
        assert_eq!(bgr.len(), w * h * 3, "a {w}x{h} BGR frame");
        let data = bgr
            .chunks_exact(3)
            .map(|p| {
                let (b, g, r) = (p[0] as u32, p[1] as u32, p[2] as u32);
                ((b * 1868 + g * 9617 + r * 4899 + (1 << 13)) >> 14) as f32
            })
            .collect();
        Self { w, h, data }
    }

    #[inline]
    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.w + x]
    }

    /// The mean of each row `y0..y1` over columns `x0..x1`.
    pub fn row_means(&self, (x0, x1): (usize, usize), (y0, y1): (usize, usize)) -> Vec<f64> {
        (y0..y1)
            .map(|y| {
                let row = &self.data[y * self.w + x0..y * self.w + x1];
                row.iter().map(|&v| v as f64).sum::<f64>() / (x1 - x0) as f64
            })
            .collect()
    }

    /// The share of pixels at or above `level`.
    pub fn share_at_least(&self, level: f32) -> f64 {
        self.data.iter().filter(|&&v| v >= level).count() as f64 / self.data.len() as f64
    }
}

/// OpenCV's default border (`BORDER_REFLECT_101`): `gfedcb|abcdefgh|gfedcba`.
#[inline]
fn reflect101(i: isize, n: usize) -> usize {
    let n = n as isize;
    if n == 1 {
        return 0;
    }
    let mut i = i;
    while i < 0 || i >= n {
        i = if i < 0 { -i } else { 2 * n - 2 - i };
    }
    i as usize
}

/// A separable 3-tap filter: `kx` along rows, then `ky` along columns.
fn separable3(g: &Gray, kx: [f32; 3], ky: [f32; 3]) -> Gray {
    let (w, h) = (g.w, g.h);
    let mut tmp = Gray::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let xi = x as isize;
            tmp.data[y * w + x] = kx[0] * g.at(reflect101(xi - 1, w), y)
                + kx[1] * g.at(x, y)
                + kx[2] * g.at(reflect101(xi + 1, w), y);
        }
    }
    let mut out = Gray::new(w, h);
    for y in 0..h {
        let yi = y as isize;
        let (up, down) = (reflect101(yi - 1, h), reflect101(yi + 1, h));
        for x in 0..w {
            out.data[y * w + x] =
                ky[0] * tmp.at(x, up) + ky[1] * tmp.at(x, y) + ky[2] * tmp.at(x, down);
        }
    }
    out
}

/// `cv2.GaussianBlur(g, (3, 3), 0)`: OpenCV's fixed 3-tap kernel.
pub fn blur3(g: &Gray) -> Gray {
    separable3(g, [0.25, 0.5, 0.25], [0.25, 0.5, 0.25])
}

/// The 3x3 Sobel gradient magnitude (`cv2.magnitude` of the x and y Sobels).
pub fn sobel_magnitude(g: &Gray) -> Gray {
    let gx = separable3(g, [-1.0, 0.0, 1.0], [1.0, 2.0, 1.0]);
    let gy = separable3(g, [1.0, 2.0, 1.0], [-1.0, 0.0, 1.0]);
    let data = gx
        .data
        .iter()
        .zip(&gy.data)
        .map(|(a, b)| (a * a + b * b).sqrt())
        .collect();
    Gray {
        w: g.w,
        h: g.h,
        data,
    }
}

/// `cv2.resize(..., INTER_AREA)` for whole-number factors: block means.
pub fn shrink(g: &Gray, w: usize, h: usize) -> Gray {
    assert!(
        g.w.is_multiple_of(w) && g.h.is_multiple_of(h),
        "shrink by whole factors only"
    );
    let (fx, fy) = (g.w / w, g.h / h);
    let mut out = Gray::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0.0;
            for yy in y * fy..(y + 1) * fy {
                for xx in x * fx..(x + 1) * fx {
                    sum += g.at(xx, yy);
                }
            }
            out.data[y * w + x] = sum / (fx * fy) as f32;
        }
    }
    out
}

/// The frame moved back by (dx, dy): `out(x, y) = g(x + dx, y + dy)`, as
/// `cv2.warpAffine` with a translation, bilinear at 1/32 pixel, border
/// replicated.
pub fn shift_back(g: &Gray, dx: f64, dy: f64) -> Gray {
    let (w, h) = (g.w, g.h);
    // OpenCV's fixed point: coordinates in 1/1024 px, rounded to 1/32 px.
    let quantise = |base: usize, d: f64| -> (isize, f32) {
        let q = ((base as i64) * 1024 + (d * 1024.0).round() as i64 + 16) >> 5;
        ((q >> 5) as isize, (q & 31) as f32 / 32.0)
    };
    let clamp = |i: isize, n: usize| i.clamp(0, n as isize - 1) as usize;
    let mut out = Gray::new(w, h);
    for y in 0..h {
        let (iy, fy) = quantise(y, dy);
        let (y0, y1) = (clamp(iy, h), clamp(iy + 1, h));
        for x in 0..w {
            let (ix, fx) = quantise(x, dx);
            let (x0, x1) = (clamp(ix, w), clamp(ix + 1, w));
            let top = g.at(x0, y0) * (1.0 - fx) + g.at(x1, y0) * fx;
            let bottom = g.at(x0, y1) * (1.0 - fx) + g.at(x1, y1) * fx;
            out.data[y * w + x] = top * (1.0 - fy) + bottom * fy;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grey_uses_opencvs_weights() {
        let g = Gray::from_bgr(2, 1, &[0, 0, 255, 255, 255, 255]);
        assert_eq!(g.data, [76.0, 255.0]); // pure red; white
    }

    #[test]
    fn blur_spreads_a_point_like_opencv() {
        let mut g = Gray::new(5, 5);
        g.data[12] = 1.0;
        let b = blur3(&g);
        assert_eq!(&b.data[10..15], &[0.0, 0.125, 0.25, 0.125, 0.0]);
    }

    #[test]
    fn shifting_back_undoes_a_move() {
        let mut g = Gray::new(8, 8);
        g.data[3 * 8 + 4] = 10.0;
        // The picture moved 2 right and 1 down; shifting back puts it home.
        let mut moved = Gray::new(8, 8);
        moved.data[4 * 8 + 6] = 10.0;
        assert_eq!(shift_back(&moved, 2.0, 1.0).data, g.data);
        // Half a pixel: split between neighbours.
        let half = shift_back(&moved, 2.5, 1.0);
        assert_eq!((half.at(3, 3), half.at(4, 3)), (5.0, 5.0));
    }

    #[test]
    fn shrink_averages_blocks() {
        let g = Gray {
            w: 4,
            h: 2,
            data: vec![1.0, 3.0, 5.0, 7.0, 1.0, 3.0, 5.0, 7.0],
        };
        assert_eq!(shrink(&g, 2, 1).data, [2.0, 6.0]);
    }
}
