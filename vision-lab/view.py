"""A playable copy of a clip with its labels drawn under the picture, to check
them by eye.

    mise run lab view.py day-open-car-leaves       # -> data/<name>/labelled.mp4
    mise run lab view.py                           # every clip that has labels

Under the picture, at each moment: the label, what the live detector said
(camera.csv, only in the hub's own recordings) and the opener's sensor. The
bars below show the same over the whole clip. With percent.csv (percent.py)
there's also how far open the door is, and a yellow line at its labelled edge.
"""

from __future__ import annotations

import argparse
import csv
import subprocess
from pathlib import Path

import cv2
import numpy as np

import clip as cliplib

FPS = 20
W, H = 704, 576  # the substream, doubled
PANEL = 152
LEFT = 110  # where the bars start
ROW = 34
COLOURS = {  # BGR
    "closed": (90, 170, 70),
    "open": (60, 60, 210),
    "opening": (0, 165, 255),
    "closing": (220, 150, 50),
}
GREY = (110, 110, 110)


def labels(folder: Path) -> list[tuple[float, str]] | None:
    """(start, state) per stretch, in seconds from the first frame."""
    for name in ("labels.csv", "labels-unscored.csv"):
        if (folder / name).exists():
            with open(folder / name, newline="") as f:
                return [(float(r["start_s"]), r["state"]) for r in csv.DictReader(f)]
    return None


def live(folder: Path, t0: float) -> list[tuple[float, str]]:
    path = folder / "camera.csv"
    if not path.exists():
        return []
    with open(path, newline="") as f:
        return [(float(r["unix_time"]) - t0, r["state"]) for r in csv.DictReader(f)]


def percents(folder: Path, t0: float) -> tuple[np.ndarray | None, list[tuple[float, str]]]:
    """The labelled (time, percent, edge row) per frame, and the live percent."""
    marks, said = None, []
    if (folder / "percent.csv").exists():
        marks = np.loadtxt(folder / "percent.csv", delimiter=",", skiprows=1)
    if (folder / "camera.csv").exists():
        with open(folder / "camera.csv", newline="") as f:
            said = [(float(r["unix_time"]) - t0, r["open_percent"]) for r in csv.DictReader(f)]
    return marks, said


def state_at(track: list[tuple[float, str]], t: float) -> str:
    state = "-"
    for start, s in track:
        if start > t:
            break
        state = s
    return state


def text(img: np.ndarray, s: str, x: int, y: int, colour=(255, 255, 255)) -> None:
    cv2.putText(img, s, (x, y), cv2.FONT_HERSHEY_SIMPLEX, 0.55, colour, 1, cv2.LINE_AA)


def render(name: str) -> Path:
    folder = cliplib.DATA / name
    marks = labels(folder)
    if marks is None:
        raise SystemExit(f"{name} has no labels")
    c = cliplib.load(name)
    t0 = c.times[0]
    rel = c.times - t0
    length = rel[-1]
    tracks = [
        ("Label", marks),
        ("Camera", live(folder, t0)),
        ("Sensor", [(t - t0, s) for t, s in c.meross]),
    ]

    marked, said = percents(folder, t0)

    # The panel's bars don't change, so they're drawn once.
    bars = np.full((PANEL, W, 3), 30, np.uint8)
    xs = np.arange(LEFT, W - 10)
    for i, (title, track) in enumerate(tracks):
        y = 38 + i * ROW
        text(bars, title, 10, y + 18)
        for x in xs:
            state = state_at(track, (x - LEFT) / (len(xs) - 1) * length)
            bars[y : y + 24, x] = COLOURS.get(state, GREY)

    out = folder / "labelled.mp4"
    ff = subprocess.Popen(
        [str(cliplib.FFMPEG), "-hide_banner", "-loglevel", "error", "-y",
         "-f", "rawvideo", "-pix_fmt", "bgr24", "-s", f"{W}x{H + PANEL}", "-r", str(FPS),
         "-i", "-", "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-g", str(FPS),
         "-pix_fmt", "yuv420p", "-movflags", "+faststart", str(out)],
        stdin=subprocess.PIPE,
    )  # fmt: skip
    for t in np.arange(0, length, 1 / FPS):
        i = max(int(np.searchsorted(rel, t, side="right")) - 1, 0)
        panel = bars.copy()
        text(panel, f"{t:6.1f}s", 10, 24)
        for k, (title, track) in enumerate(tracks):
            state = state_at(track, t)
            if title == "Label" and marked is not None:
                state_text = f"{state} {np.interp(t, marked[:, 0], marked[:, 1]):.0f}%"
            elif title == "Camera" and state_at(said, t).isdigit():
                state_text = f"{state} {state_at(said, t)}%"
            else:
                state_text = state
            text(panel, f"{title}: {state_text}", LEFT + k * 195, 24, COLOURS.get(state, (170,) * 3))
        x = LEFT + int(t / length * (len(xs) - 1))
        cv2.line(panel, (x, 34), (x, PANEL - 8), (255, 255, 255), 2)
        picture = cv2.resize(c.frames[i], (W, H), interpolation=cv2.INTER_LINEAR)
        if marked is not None and state_at(marks, t) in ("opening", "closing"):
            y = int(np.interp(t, marked[:, 0], marked[:, 2]) * 2)
            cv2.line(picture, (490, y), (620, y), (0, 255, 255), 2)
        ff.stdin.write(np.vstack([picture, panel]).tobytes())
    ff.stdin.close()
    if ff.wait() != 0:
        raise SystemExit(f"ffmpeg couldn't write {out}")
    return out


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("names", nargs="*", help="clips; every labelled one if left out")
    args = ap.parse_args()
    names = args.names or [n for n in cliplib.clips() if labels(cliplib.DATA / n)]
    for name in names:
        print(render(name))


if __name__ == "__main__":
    main()
