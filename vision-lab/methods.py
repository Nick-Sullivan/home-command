"""Candidate signals, one function per method. Each takes a greyscale frame
(352x288, float32) and returns what it measures. Regions are in substream
pixels, from the day clips' kymographs; camera alignment isn't applied yet.
"""

from __future__ import annotations

import numpy as np

# x ranges read through the door, avoiding the opener's cord (x ~160-170)
# and the IR streak (x ~120-140).
STRIPS = [(70, 115), (185, 260)]
# Rows the door's bottom edge travels: closed ~235, fully open ~120.
EDGE_ROWS = (115, 245)
CLOSED_ROW, OPEN_ROW = 235.0, 120.0


def profiles(gray: np.ndarray, rows=EDGE_ROWS) -> list[np.ndarray]:
    y0, y1 = rows
    out = []
    for x0, x1 in STRIPS:
        p = gray[y0:y1, x0:x1].mean(axis=1)
        out.append((p - p.mean()) / (p.std() + 1e-3))
    return out


def bottom_edge(gray: np.ndarray) -> tuple[float, float]:
    """The door's bottom edge as the strongest "brighter below" step in each
    strip; the median row across strips and the weakest step's strength
    (in standard deviations of the profile)."""
    rows, strengths = [], []
    for p in profiles(gray):
        # g[i] = p[i+1] + p[i+2] - p[i-1] - p[i-2]: positive where it's
        # brighter below. (np.convolve flips the kernel.)
        g = np.convolve(p, [1, 1, 0, -1, -1], mode="same")
        g[:3], g[-3:] = 0, 0
        i = int(np.argmax(g))
        rows.append(EDGE_ROWS[0] + i)
        strengths.append(float(g[i]))
    return float(np.median(rows)), float(min(strengths))


def edge_gradient(gray: np.ndarray) -> np.ndarray:
    """"Brighter below" strength per row (EDGE_ROWS), averaged over strips,
    in standard deviations of each strip's profile."""
    gs = []
    for p in profiles(gray):
        g = np.convolve(p, [1, 1, 0, -1, -1], mode="same")
        g[:3], g[-3:] = 0, 0
        gs.append(g)
    return np.mean(gs, axis=0)


class EdgeTracker:
    """Follows the door's bottom edge from frame to frame.

    `row` is None while no edge is seen: the door is closed (no light under
    it), fully open (the edge is behind the header), or not found yet.

    An edge is picked up when a step stronger than START appears where the
    door can be: near the bottom after it closed, near the top after it
    opened, anywhere on a cold start (the lowest step, since seams above the
    edge look like edges too). After that it's only looked for within WINDOW
    rows of where it's expected (last row plus last speed), so it can't jump
    to a seam. While it's weaker than LOSE it coasts at its last speed; it's
    dropped after LOSE_FRAMES such frames.
    """

    START, LOSE, WINDOW, LOSE_FRAMES = 3.0, 0.8, 4, 30
    BOTTOM_ZONE, TOP_ZONE = 212.0, 135.0

    RECOVER_WINDOW, RECOVER_FRAMES = 12, 10

    def __init__(self) -> None:
        self.row: float | None = None
        self.speed = 0.0  # rows per frame, smoothed
        self.strength = 0.0
        self.weak = 0
        self.lost_at: float | None = None  # row where it was last dropped
        self.recovering = 0  # frames left with the wider window
        # Set while another signal says the door is moving: an edge may then
        # be picked up anywhere, not only where a resting door's would be.
        self.anywhere = False

    def skip(self, frames: int) -> None:
        """Frames went by unseen (the camera was blinded): carry the edge on
        at its speed and look wider for a while to find it again."""
        if self.row is not None:
            self.row = float(np.clip(self.row + self.speed * frames, *EDGE_ROWS))
            self.recovering = self.RECOVER_FRAMES

    def _acquire(self, g: np.ndarray) -> None:
        y0 = EDGE_ROWS[0]
        peaks = [i for i in range(1, len(g) - 1)
                 if g[i] >= self.START and g[i] >= g[i - 1] and g[i] >= g[i + 1]]
        if self.anywhere:
            pass  # a move is known to be under way: the edge can be anywhere
        elif self.lost_at is not None and self.lost_at >= self.BOTTOM_ZONE:
            peaks = [i for i in peaks if y0 + i >= self.BOTTOM_ZONE]
        elif self.lost_at is not None and self.lost_at <= self.TOP_ZONE:
            peaks = [i for i in peaks if y0 + i <= self.TOP_ZONE]
        if peaks:
            i = max(peaks)
            self.row, self.strength, self.weak, self.speed = float(y0 + i), float(g[i]), 0, 0.0

    def update(self, gray: np.ndarray) -> float | None:
        g = edge_gradient(gray)
        y0 = EDGE_ROWS[0]
        if self.row is None:
            self._acquire(g)
            return self.row
        expected = self.row + self.speed
        c = int(round(expected)) - y0
        window = self.RECOVER_WINDOW if self.recovering else self.WINDOW
        self.recovering = max(0, self.recovering - 1)
        lo, hi = max(1, c - window), min(len(g) - 1, c + window + 1)
        if lo >= hi:  # coasted out of range
            self.lost_at, self.row = self.row, None
            return None
        i = lo + int(np.argmax(g[lo:hi]))
        self.strength = float(g[i])
        if self.strength < self.LOSE:
            self.weak += 1
            self.row = float(np.clip(expected, *EDGE_ROWS))
            if self.weak >= self.LOSE_FRAMES:
                self.lost_at, self.row = self.row, None
            return self.row
        self.weak = 0
        # Sub-pixel: a parabola through the peak and its neighbours.
        a, b, d = g[i - 1], g[i], g[i + 1]
        den = a - 2 * b + d
        off = 0.5 * (a - d) / den if den < 0 else 0.0
        new = float(y0 + i + off)
        self.speed = 0.9 * self.speed + 0.1 * (new - self.row)
        self.row = new
        return self.row


SHIFT_ROWS = (110, 232)  # the door within the opening
MAX_SHIFT = 8


def shift_profile(gray: np.ndarray) -> np.ndarray:
    """The door's vertical gradient profile (averaged over the strips),
    normalised, for measuring how far the panels moved between frames."""
    y0, y1 = SHIFT_ROWS
    gs = []
    for x0, x1 in STRIPS:
        p = gray[y0:y1, x0:x1].mean(axis=1)
        g = np.diff(p)
        gs.append((g - g.mean()) / (g.std() + 1e-3))
    return np.mean(gs, axis=0)


def panel_shift(before: np.ndarray, after: np.ndarray) -> tuple[float, float]:
    """How many rows the door's pattern moved from `before` to `after`
    (negative: up, i.e. opening), and the correlation at that shift."""
    n = len(before)
    best, best_s, scores = -2.0, 0, {}
    for s in range(-MAX_SHIFT, MAX_SHIFT + 1):
        a = before[max(0, -s): n - max(0, s)]
        b = after[max(0, s): n - max(0, -s)]
        c = float(np.dot(a - a.mean(), b - b.mean()) /
                  (np.linalg.norm(a - a.mean()) * np.linalg.norm(b - b.mean()) + 1e-6))
        scores[s] = c
        if c > best:
            best, best_s = c, s
    # Sub-pixel: a parabola through the peak and its neighbours.
    off = 0.0
    if -MAX_SHIFT < best_s < MAX_SHIFT:
        a, b, d = scores[best_s - 1], scores[best_s], scores[best_s + 1]
        den = a - 2 * b + d
        off = 0.5 * (a - d) / den if den < 0 else 0.0
    return best_s + off, best


def edge_position(row: float) -> float:
    """0 closed .. 1 fully open, from the edge's row (linear for now)."""
    return float(np.clip((CLOSED_ROW - row) / (CLOSED_ROW - OPEN_ROW), 0, 1))
