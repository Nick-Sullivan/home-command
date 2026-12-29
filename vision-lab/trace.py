"""Prints a method's signal over a clip, every --step seconds.

    mise run lab trace.py day-open-close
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
    ap.add_argument("--step", type=float, default=0.5)
    args = ap.parse_args()
    c = cliplib.load(args.name)
    t0, next_t = c.times[0], 0.0
    for f, t in zip(c.frames, c.times):
        rel = t - t0
        if rel < next_t:
            continue
        next_t = rel + args.step
        g = cv2.cvtColor(f, cv2.COLOR_BGR2GRAY).astype(np.float32)
        row, strength = methods.bottom_edge(g)
        pos = methods.edge_position(row)
        bar = "#" * int(pos * 40)
        print(f"{rel:6.1f}s  edge row {row:5.1f}  strength {strength:5.2f}  "
              f"{pos * 100:5.1f}%  {c.meross_at(t):6s} {bar}")


if __name__ == "__main__":
    main()
