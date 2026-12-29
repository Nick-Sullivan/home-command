"""Labels how far open the door is while it moves, from its bottom edge.

    mise run lab percent.py day-open-car-leaves    # -> data/<name>/percent.csv
    mise run lab percent.py                        # every clip that has labels

For each labelled opening or closing, finds the one smooth path the edge (dark
door above, brighter below) takes between where the door rested before and
after (labels.csv's position_pct). 0% is the edge on the floor, 100% is the
edge level with the header: how much of the doorway is clear. It doesn't use
the detector's panel travel, so the two can be compared. Check it with view.py,
which draws the edge on the picture.

If the camera is moved, add the new columns to CAMERA.
"""

from __future__ import annotations

import argparse
import csv

import cv2
import numpy as np

import clip as cliplib
from align import usable
from view import labels

# Columns that see the door beside a parked car, from this Unix time on.
CAMERA = [
    (0, slice(240, 262)),
    (1797071489, slice(246, 272)),  # bumped 15 px sideways during night-bump
]
FLOOR, HEADER = 231, 119
NEAR_FLOOR = 205
MAX_STEP = 2  # rows the edge can move between frames

# The opener moves the door the same way every time: percent open against
# seconds since an opening started, and seconds before a close landed. Read off
# the clips with daylight outside, where the edge is plain. At night the outside
# is as dark as the door, so the edge is only looked for near this.
OPENING = ([0, 2, 3.6, 5.2, 6.9, 8.5, 10.4, 12.2, 13.8, 15.4, 17], [0, 5, 14, 23, 33, 43, 54, 66, 76, 88, 100])
CLOSING = ([0, 1.8, 3.1, 4.6, 5.9, 7.3, 8.7, 10.1, 11.5, 12.9, 14.3, 15.5], [0, 4, 12, 21, 30, 41, 50, 60, 70, 81, 92, 100])
NEAR = 6  # rows either side that cost nothing


def row_of(percent: float) -> int:
    return round(FLOOR - percent / 100 * (FLOOR - HEADER))


def contrast(frame: np.ndarray, t: float, rows: np.ndarray) -> np.ndarray:
    """How much each row looks like the door's bottom edge."""
    gray = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)
    if not usable(gray):
        return np.zeros(len(rows))
    cols = [c for since, c in CAMERA if t >= since][-1]
    p = gray[:, cols].astype(float).mean(axis=1)
    below = np.array([p[r + 1 : r + 4].mean() for r in rows])
    step = below - np.array([p[r - 3 : r].mean() for r in rows])
    s = np.clip(step, 0, None) / (np.abs(step).max() + 5)
    # Near the floor, a panel seam can outdo the edge. But under a seam is
    # more door, and under the edge is the brightest thing in view.
    low = rows >= NEAR_FLOOR
    s[low] *= (below[low] / (below.max() + 1)) ** 25
    return s


def edge_path(
    frames: list[np.ndarray],
    times: np.ndarray,
    opening: bool,
    first: float | None,
    last: float | None,
) -> np.ndarray:
    """The edge's row in each frame: the path with the most contrast that only
    goes one way, from `first` to `last` percent (None: the clip starts or ends
    mid-move, so anywhere)."""
    if not opening:
        return edge_path(frames[::-1], times[::-1], True, last, first)[::-1]
    rows = np.arange(HEADER, FLOOR + 1)
    score = [contrast(f, t, rows) for f, t in zip(frames, times)]
    if first == 0:
        # A close comes here backwards, so this is where it landed.
        usual = OPENING if times[-1] > times[0] else CLOSING
        for s, t in zip(score, times):
            off = np.abs(rows - row_of(np.interp(abs(t - times[0]), *usual)))
            if last != 100:  # stopped partway
                off = np.where(rows <= row_of(last or 0) + NEAR, 0, off)
            s -= (np.clip(off - NEAR, 0, None) / 4) ** 2
    n = len(rows)
    best = score[0].copy()
    if first is not None:
        best[rows != row_of(first)] = -1e9
    back = np.zeros((len(frames), n), int)
    for k in range(1, len(frames)):
        # From the same row, or up to MAX_STEP rows lower down.
        options = np.stack(
            [np.concatenate([best[s:], np.full(s, -1e9)]) for s in range(MAX_STEP + 1)]
        )
        back[k] = options.argmax(axis=0)
        best = options.max(axis=0) + score[k]
    i, path = int(best.argmax()) if last is None else row_of(last) - HEADER, []
    for k in range(len(frames) - 1, -1, -1):
        path.append(rows[i])
        i += back[k][i]
    return np.array(path[::-1], float)


def resting(name: str) -> list[float | None]:
    """How far open the door is in each labelled stretch; None while it moves."""
    folder = cliplib.DATA / name
    path = next(p for p in (folder / "labels.csv", folder / "labels-unscored.csv") if p.exists())
    with open(path, newline="") as f:
        return [float(r["position_pct"]) if r["position_pct"] else None for r in csv.DictReader(f)]


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("names", nargs="*", help="clips; every labelled one if left out")
    args = ap.parse_args()
    for name in args.names or [n for n in cliplib.clips() if labels(cliplib.DATA / n)]:
        c = cliplib.load(name)
        rel = c.times - c.times[0]
        marks = labels(cliplib.DATA / name)
        rests = [None, *resting(name), None]
        ends = [s for s, _ in marks[1:]] + [rel[-1] + 1]
        with open(cliplib.DATA / name / "percent.csv", "w", newline="") as f:
            out = csv.writer(f)
            out.writerow(["time_s", "percent", "edge_row"])
            for k, ((start, state), end) in enumerate(zip(marks, ends)):
                idx = np.flatnonzero((rel >= start) & (rel < end))
                if state in ("opening", "closing"):
                    path = edge_path(
                        [c.frames[i] for i in idx], c.times[idx], state == "opening",
                        rests[k], rests[k + 2],
                    )  # fmt: skip
                    # Whole rows are coarse: smooth over about half a second.
                    pad = np.pad(path, 5, mode="edge")
                    path = np.convolve(pad, np.ones(11) / 11, mode="valid")
                else:
                    path = np.full(len(idx), row_of(rests[k + 1]), float)
                for i, row in zip(idx, path):
                    pct = 100 * (FLOOR - row) / (FLOOR - HEADER)
                    out.writerow([f"{rel[i]:.3f}", f"{pct:.1f}", f"{row:.1f}"])
        print(name)


if __name__ == "__main__":
    main()
