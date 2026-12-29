"""Contact sheets for labelling a recording: one frame every --step seconds,
each captioned with its time since the start and the opener's state.

    mise run lab label.py open-close-day            # -> data/open-close-day/sheets/
    mise run lab label.py open-close-day --step 0.25 --from 20 --to 40
"""

from __future__ import annotations

import argparse
import datetime as dt

import cv2
import numpy as np

import clip as cliplib

COLS, ROWS = 6, 5


def caption(img: np.ndarray, text: str) -> None:
    cv2.rectangle(
        img, (0, img.shape[0] - 20), (img.shape[1], img.shape[0]), (0, 0, 0), -1
    )
    cv2.putText(
        img,
        text,
        (4, img.shape[0] - 6),
        cv2.FONT_HERSHEY_SIMPLEX,
        0.45,
        (255, 255, 255),
        1,
        cv2.LINE_AA,
    )


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("name")
    ap.add_argument("--step", type=float, default=0.5, help="seconds between frames")
    ap.add_argument("--from", dest="start", type=float, default=0.0)
    ap.add_argument("--to", dest="end", type=float, default=float("inf"))
    args = ap.parse_args()

    c = cliplib.load(args.name)
    t0 = c.times[0]
    picks, next_t = [], args.start
    for i, t in enumerate(c.times):
        rel = t - t0
        if rel > args.end:
            break
        if rel >= next_t:
            picks.append(i)
            next_t = rel + args.step

    out = cliplib.DATA / args.name / "sheets"
    out.mkdir(exist_ok=True)
    for old in out.glob("*.jpg"):
        old.unlink()
    per = COLS * ROWS
    for s in range(0, len(picks), per):
        tiles = []
        for i in picks[s : s + per]:
            img = c.frames[i].copy()
            caption(img, f"{c.times[i] - t0:6.2f}s  meross={c.meross_at(c.times[i])}")
            tiles.append(img)
        rows_used = -(-len(tiles) // COLS)
        tiles += [np.zeros_like(tiles[0])] * (rows_used * COLS - len(tiles))
        rows = [np.hstack(tiles[r * COLS : (r + 1) * COLS]) for r in range(rows_used)]
        sheet = np.vstack(rows)
        first = c.times[picks[s]] - t0
        cv2.imwrite(
            str(out / f"{s // per:03d}_{first:07.2f}s.jpg"),
            sheet,
            [cv2.IMWRITE_JPEG_QUALITY, 85],
        )
    start = dt.datetime.fromtimestamp(t0).strftime("%Y-%m-%d %H:%M:%S")
    print(
        f"{args.name}: {len(c.frames)} frames from {start}, "
        f"{c.times[-1] - t0:.1f} s; {len(picks)} on {(len(picks) + per - 1) // per} sheets in {out}"
    )


if __name__ == "__main__":
    main()
