"""Diagnostics: what a vertical strip through the door looks like over time.

    mise run lab explore.py day-open-close [--x0 180 --x1 260]

Writes data/<name>/kymo.png: time runs left to right. Panels:
  raw       the strip's row means as recorded (exposure swings and all)
  norm      each frame's profile normalised (zero mean, unit spread)
  gradient  the vertical gradient of the normalised profile (edges, seams)
  meross    the opener's open/closed under it
"""

from __future__ import annotations

import argparse

import cv2
import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
import numpy as np

import clip as cliplib


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("name")
    ap.add_argument("--x0", type=int, default=180)
    ap.add_argument("--x1", type=int, default=260)
    ap.add_argument("--y0", type=int, default=60)
    ap.add_argument("--y1", type=int, default=260)
    args = ap.parse_args()

    c = cliplib.load(args.name)
    t = c.times - c.times[0]
    prof = []
    for f in c.frames:
        g = cv2.cvtColor(f, cv2.COLOR_BGR2GRAY).astype(np.float32)
        prof.append(g[args.y0:args.y1, args.x0:args.x1].mean(axis=1))
    raw = np.array(prof).T  # rows x frames
    norm = (raw - raw.mean(axis=0)) / (raw.std(axis=0) + 1e-3)
    grad = np.diff(norm, axis=0)
    mer = np.array([1.0 if c.meross_at(tt) == "open" else 0.0 for tt in c.times])

    fig, ax = plt.subplots(4, 1, figsize=(14, 11), sharex=True,
                           gridspec_kw={"height_ratios": [3, 3, 3, 0.5]})
    ext = [t[0], t[-1], args.y1, args.y0]
    ax[0].imshow(raw, aspect="auto", cmap="gray", extent=ext)
    ax[0].set_title(f"{args.name}: raw row means, x {args.x0}-{args.x1}")
    ax[1].imshow(norm, aspect="auto", cmap="gray", extent=ext, vmin=-2.5, vmax=2.5)
    ax[1].set_title("per-frame normalised")
    ax[2].imshow(grad, aspect="auto", cmap="RdBu", extent=ext, vmin=-1, vmax=1)
    ax[2].set_title("vertical gradient (red: darker below, blue: brighter below)")
    ax[3].step(t, mer, where="post")
    ax[3].set_yticks([0, 1], ["closed", "open"])
    ax[3].set_xlabel("seconds")
    for a in ax[:3]:
        a.set_ylabel("row (px)")
    ax[3].set_xticks(np.arange(0, t[-1] + 1, 2))
    for a in ax:
        a.grid(axis="x", alpha=0.3)
    fig.tight_layout()
    out = cliplib.DATA / args.name / "kymo.png"
    fig.savefig(out, dpi=80)
    print(out)


if __name__ == "__main__":
    main()
