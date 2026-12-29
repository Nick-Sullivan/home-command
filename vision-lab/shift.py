"""Prints the panel shift over a clip: how far the door's pattern moved
compared with LAG seconds earlier (negative: up), and the correlation.

    mise run lab shift.py night-open-close --from 4 --to 12
"""

from __future__ import annotations

import argparse
from collections import deque

import cv2
import numpy as np

import clip as cliplib
import methods

LAG = 0.5


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("name")
    ap.add_argument("--from", dest="start", type=float, default=0)
    ap.add_argument("--to", dest="end", type=float, default=1e9)
    ap.add_argument("--step", type=float, default=0.25)
    args = ap.parse_args()
    c = cliplib.load(args.name)
    past: deque[tuple[float, np.ndarray]] = deque()
    nxt = args.start
    for f, t in zip(c.frames, c.times):
        rel = t - c.times[0]
        p = methods.shift_profile(cv2.cvtColor(f, cv2.COLOR_BGR2GRAY).astype(np.float32))
        past.append((t, p))
        while past[0][0] < t - LAG:
            past.popleft()
        if rel < nxt or rel < args.start or rel > args.end:
            continue
        nxt = rel + args.step
        s, corr = methods.panel_shift(past[0][1], p)
        bar = ("<" * int(round(-s * 3))) if s < 0 else (">" * int(round(s * 3)))
        print(f"{rel:6.2f}s shift {s:+5.2f} rows/{LAG}s corr {corr:4.2f}  {bar}")


if __name__ == "__main__":
    main()
