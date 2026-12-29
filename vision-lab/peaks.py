"""Prints the strongest "brighter below" peaks per frame, for debugging the
edge tracker.   mise run lab peaks.py day-open-close --from 2 --to 14 --step 0.25
"""

from __future__ import annotations

import argparse

import cv2
import numpy as np

import clip as cliplib
import methods


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("name")
    ap.add_argument("--from", dest="start", type=float, default=0)
    ap.add_argument("--to", dest="end", type=float, default=1e9)
    ap.add_argument("--step", type=float, default=0.25)
    args = ap.parse_args()
    c = cliplib.load(args.name)
    tr = methods.EdgeTracker()
    nxt = args.start
    for f, t in zip(c.frames, c.times):
        rel = t - c.times[0]
        g8 = cv2.cvtColor(f, cv2.COLOR_BGR2GRAY)
        g = g8.astype(np.float32)
        row = tr.update(g)
        if rel < args.start or rel < nxt or rel > args.end:
            continue
        nxt = rel + args.step
        grad = methods.edge_gradient(g)
        peaks = [i for i in range(1, len(grad) - 1)
                 if grad[i] >= grad[i - 1] and grad[i] >= grad[i + 1] and grad[i] > 0.8]
        peaks.sort(key=lambda i: -grad[i])
        shown = "  ".join(f"{methods.EDGE_ROWS[0] + i}:{grad[i]:.1f}" for i in peaks[:5])
        print(f"{rel:6.2f}s mean {g8.mean():5.1f}  tracker {row if row is None else round(row, 1)!s:>6}"
              f" s={tr.strength:4.1f}  peaks {shown}")


if __name__ == "__main__":
    main()
