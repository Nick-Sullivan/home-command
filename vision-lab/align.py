"""Camera alignment: how far the picture has moved since a reference frame,
measured on parts that never move (the side walls and the door tracks).

    mise run lab align.py night-bump          # offset over time, every 0.5 s
"""

from __future__ import annotations

import argparse

import cv2
import numpy as np

H, W = 288, 352
# The whole picture except the OSD timestamp (top) and camera name (bottom
# right). Only compared while the door is at rest, against a reference of
# the same state, so the door itself doesn't move between the two.
MASK = np.zeros((H, W), np.float32)
MASK[40:275, :] = 1
MASK[250:, 230:] = 0
WINDOW = cv2.createHanningWindow((W, H), cv2.CV_32F)


def edges(gray: np.ndarray) -> np.ndarray:
    g = cv2.GaussianBlur(gray, (3, 3), 0)
    m = cv2.magnitude(cv2.Sobel(g, cv2.CV_32F, 1, 0), cv2.Sobel(g, cv2.CV_32F, 0, 1))
    m = m / (np.percentile(m[MASK > 0], 95) + 1e-3)  # lighting-independent scale
    return np.minimum(m, 1.0) * MASK * WINDOW


def offset(ref_edges: np.ndarray, gray: np.ndarray) -> tuple[float, float, float]:
    """(dx, dy, response): how far `gray` is shifted from the reference."""
    (dx, dy), resp = cv2.phaseCorrelate(ref_edges, edges(gray))
    return dx, dy, resp


def usable(gray: np.ndarray) -> bool:
    """False for a blinded frame: mostly blown out (something against the
    lens, a torch). Dark frames are kept: just after a daytime close the
    garage is near black but the gap under the door still shows."""
    return (gray >= 245).mean() < 0.6


def thumbnail(gray: np.ndarray) -> np.ndarray:
    """A small normalised edge map of the picture (OSD rows left out), for
    comparing whole scenes independently of exposure."""
    s = cv2.resize(gray, (44, 36), interpolation=cv2.INTER_AREA)[5:, :].astype(np.float32)
    s = np.sqrt(cv2.Sobel(s, cv2.CV_32F, 0, 1) ** 2 + cv2.Sobel(s, cv2.CV_32F, 1, 0) ** 2)
    s -= s.mean()
    return s / (np.linalg.norm(s) + 1e-6)


def similarity(a: np.ndarray, b: np.ndarray) -> float:
    """How alike two thumbnails are: ~0.8-1 for the same scene (exposure
    changes and door movement included), ~0 for a hand over the lens or a
    light switched on or off."""
    return float((a * b).sum())


class Aligner:
    """Tracks the camera's offset from the reference. A new offset is taken
    only after it has held for HOLD s (a person walking past the side walls
    can't move it); estimates with a response under MIN_RESPONSE are
    ignored."""

    HOLD, MIN_RESPONSE, SAME = 1.0, 0.12, 1.5

    def __init__(self, reference: np.ndarray) -> None:
        self.ref = edges(reference)
        self.dx = self.dy = 0.0
        self.candidate: tuple[float, float, float] | None = None  # dx, dy, since

    def update(self, gray: np.ndarray, t: float) -> tuple[float, float]:
        dx, dy, resp = offset(self.ref, gray)
        if resp < self.MIN_RESPONSE:
            return self.dx, self.dy
        if abs(dx - self.dx) < self.SAME and abs(dy - self.dy) < self.SAME:
            self.candidate = None
        elif self.candidate and abs(dx - self.candidate[0]) < self.SAME and abs(dy - self.candidate[1]) < self.SAME:
            if t - self.candidate[2] >= self.HOLD:
                self.dx, self.dy, self.candidate = dx, dy, None
        else:
            self.candidate = (dx, dy, t)
        return self.dx, self.dy

    def undo(self, gray: np.ndarray) -> np.ndarray:
        """The frame shifted back onto the reference."""
        if abs(self.dx) < 0.5 and abs(self.dy) < 0.5:
            return gray
        m = np.float32([[1, 0, -self.dx], [0, 1, -self.dy]])
        return cv2.warpAffine(gray, m, (W, H), borderMode=cv2.BORDER_REPLICATE)


def main() -> None:
    import clip as cliplib

    ap = argparse.ArgumentParser()
    ap.add_argument("name")
    ap.add_argument("--step", type=float, default=0.5)
    args = ap.parse_args()
    c = cliplib.load(args.name)
    grays = [cv2.cvtColor(f, cv2.COLOR_BGR2GRAY).astype(np.float32) for f in c.frames]
    al = Aligner(grays[0])
    nxt = 0.0
    for g, t in zip(grays, c.times):
        rel = t - c.times[0]
        dx, dy, resp = offset(al.ref, g)
        adx, ady = al.update(g, t)
        if rel >= nxt:
            nxt = rel + args.step
            print(f"{rel:6.1f}s raw dx {dx:+6.1f} dy {dy:+6.1f} resp {resp:4.2f} | "
                  f"held dx {adx:+5.1f} dy {ady:+5.1f}{'' if usable(g) else '  BLINDED'}")


if __name__ == "__main__":
    main()
