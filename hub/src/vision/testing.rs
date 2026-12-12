//! A synthetic garage for the tests (real footage is personal, so it stays
//! out of the repo): textured walls, ceiling and floor; a door of panels with
//! seams, from the header down to its bottom edge; and bright daylight below
//! the edge, down to the floor. Laid out like the real camera's view, so the
//! real framing applies.

use super::Framing;
use super::frame::{Gray, H, W};

/// The real camera's framing (config/hub.example.toml).
pub fn framing() -> Framing {
    Framing {
        strips: vec![(70, 115), (185, 260)],
        edge_rows: (115, 245),
        shift_rows: (110, 232),
        top: 135.0,
        bottom: 212.0,
        full_travel: 110.0,
    }
}

const DOOR_X: (f64, f64) = (50.0, 290.0);
const HEADER: f64 = 110.0;
const FLOOR: f64 = 246.0;

/// Fixed pseudo-random texture, 0–1.
fn noise(x: i64, y: i64) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    (h & 0xffff) as f32 / 65535.0
}

/// The door's brightness `u` rows above its bottom edge: panels with seams
/// every 31 rows and some irregular shading, so a shift is unambiguous.
fn panel(u: f64) -> f32 {
    let seam = (u % 31.0) - 15.5;
    let shade = 8.0 * (u * 0.7).sin() + 6.0 * (u * 0.23 + 1.0).sin();
    (55.0 + shade - 25.0 * (-(seam * seam) / 2.0).exp()) as f32
}

/// A frame with the door's bottom edge at `bottom` (from the header at 110
/// to the floor at 246: closed), the camera shifted `dx` px to the right.
pub fn door_frame(bottom: f64, dx: f64) -> Gray {
    let mut g = Gray::new(W, H);
    let bottom = bottom.min(FLOOR);
    for y in 0..H {
        for x in 0..W {
            // Where in the scene this pixel looks, once the camera moved.
            let sx = x as f64 - dx;
            let yf = y as f64;
            let wall = 90.0 + 40.0 * noise(sx.floor() as i64, y as i64);
            let in_opening = (DOOR_X.0..DOOR_X.1).contains(&sx) && (HEADER..FLOOR).contains(&yf);
            let v = if !in_opening {
                wall
            } else {
                // The share of this pixel's row covered by the door.
                let door = (bottom - yf).clamp(0.0, 1.0) as f32;
                let outside = 200.0 + 10.0 * noise(sx.floor() as i64, y as i64 + 1000);
                door * panel(bottom - yf - 0.5) + (1.0 - door) * outside
            };
            g.data[y * W + x] = v;
        }
    }
    g
}
