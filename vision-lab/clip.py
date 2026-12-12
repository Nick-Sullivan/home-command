"""Loads a recording made by record.ps1: frames, their arrival times and the
opener's state alongside."""

from __future__ import annotations

import csv
import subprocess
from dataclasses import dataclass
from pathlib import Path

import cv2
import numpy as np

LAB = Path(__file__).resolve().parent
DATA = LAB / "data"
FFMPEG = LAB.parent / "tools" / "ffmpeg.exe"


@dataclass
class Clip:
    name: str
    frames: list[np.ndarray]  # BGR, as decoded
    times: np.ndarray  # arrival time of each frame, Unix seconds
    meross: list[tuple[float, str]]  # (Unix seconds, "open"|"closed"|"error")

    def meross_at(self, t: float) -> str:
        state = "?"
        for when, position in self.meross:
            if when > t:
                break
            state = position
        return state


def frame_times(video: Path) -> np.ndarray:
    """Arrival times from the container (record.ps1 keeps them absolute).
    ffmpeg gives the first keyframe pts 0; it gets the next frame's time
    minus one frame instead."""
    out = subprocess.run(
        [str(FFMPEG), "-hide_banner", "-copyts", "-i", str(video),
         "-map", "0:v", "-c", "copy", "-copyts", "-f", "framecrc", "-"],
        capture_output=True, text=True, check=True,
    ).stdout
    pts = [int(line.split(",")[1]) for line in out.splitlines()
           if line and not line.startswith("#")]
    t = np.array(pts, dtype=np.float64) / 1000.0  # matroska: milliseconds
    if len(t) > 2 and t[0] == 0:
        t[0] = t[1] - (t[2] - t[1])
    return t


def load(name: str, stream: str = "sub", every: int = 1) -> Clip:
    folder = DATA / name
    video = folder / f"{stream}.mkv"
    times = frame_times(video)
    cap = cv2.VideoCapture(str(video))
    frames = []
    while True:
        ok, frame = cap.read()
        if not ok:
            break
        frames.append(frame)
    cap.release()
    n = min(len(frames), len(times))
    keep = slice(0, n, every)
    meross = []
    with open(folder / "meross.csv", newline="") as f:
        for row in csv.DictReader(f):
            meross.append((float(row["unix_time"]), row["position"]))
    return Clip(name, frames[keep], times[keep], meross)


def clips() -> list[str]:
    return sorted(p.name for p in DATA.iterdir() if (p / "sub.mkv").exists())
