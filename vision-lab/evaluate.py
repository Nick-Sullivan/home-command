"""Scores methods against the labelled clips.

    mise run lab evaluate.py                 # every clip with labels.csv
    mise run lab evaluate.py dusk-open-close --plot

Per clip: the share of frames whose state matches the label (ignoring
TOLERANCE s either side of each labelled change), how many times the state
changed wrongly (flicker), and for each labelled change how long the method
took to show the new state.
"""

from __future__ import annotations

import argparse
import csv
from collections import deque

import cv2
import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
import numpy as np

import align
import clip as cliplib
import methods

TOLERANCE = 0.3  # s either side of a labelled change
MOVE_WINDOW = 0.6  # s of edge history for the speed
MOVE_SPEED = 2.0  # rows/s to start moving; the door moves ~7
STILL_SPEED = 0.7  # rows/s below which it counts as still...
STILL_FOR = 1.5  # ...for this long before moving ends
RISE = 2.0  # rows a new edge at the bottom must rise to count as opening
REVERSE = 4.0  # rows back from the furthest point to count as reversing
# A still edge this low counts as closed: near the floor the door's edge
# merges with the threshold line (rows ~225-235 depending on the light).
CLOSED_NEAR = 224.0
# A frame unlike the one DISTURB_LAG s earlier (thumbnail similarity under
# DISTURBED) is skipped: a hand over the lens, a light switched on or off.
# Every other moment in the clips scores 0.77+ (a daytime close going dark,
# 0.33+).
DISTURB_LAG, DISTURBED = 0.5, 0.2
BOTTOM = methods.EdgeTracker.BOTTOM_ZONE  # lost below this: closed
TOP = methods.EdgeTracker.TOP_ZONE  # lost above this: fully open

COLOURS = {"closed": "tab:green", "opening": "tab:orange", "open": "tab:red",
           "closing": "tab:purple", "unknown": "lightgrey"}


class EdgeStates:
    """Edge tracker -> closed / opening / open / closing / unknown."""

    def __init__(self) -> None:
        self.tracker = methods.EdgeTracker()
        self.history: deque[tuple[float, float]] = deque()
        self.moving: str | None = None  # "opening"/"closing" until still
        self.still_since: float | None = None
        self.from_bottom: float | None = None  # row a bottom edge appeared at
        self.extreme = 0.0  # furthest row reached in the current move

    def update(self, gray: np.ndarray, t: float) -> tuple[str, float | None]:
        row = self.tracker.update(gray)
        if row is None:
            self.history.clear()
            self.moving = None
            lost = self.tracker.lost_at
            if lost is None or lost >= BOTTOM:
                return "closed", None
            return ("open" if lost <= TOP else "unknown"), None
        if not self.history:
            # An edge appearing at the top after opening is the door starting
            # to close. One appearing at the bottom only counts once it has
            # risen RISE rows: static lines near the floor (the threshold)
            # get picked up just after the door closes.
            lost = self.tracker.lost_at
            self.from_bottom = row if row >= BOTTOM and (lost is None or lost >= BOTTOM) else None
            if lost is not None and lost <= TOP:
                self.moving, self.extreme = "closing", row
            self.still_since = None
        if self.from_bottom is not None:
            if self.from_bottom - row >= RISE:
                self.moving, self.from_bottom, self.extreme = "opening", None, row
            elif not self.moving:
                self.history.append((t, row))
                return "closed", row
        self.history.append((t, row))
        while self.history and self.history[0][0] < t - MOVE_WINDOW:
            self.history.popleft()
        (t0, r0), (t1, r1) = self.history[0], self.history[-1]
        speed = (r1 - r0) / (t1 - t0) if t1 - t0 > MOVE_WINDOW / 2 else 0.0
        # Reversing needs REVERSE rows of travel back from the furthest point
        # reached, so jitter at the floor or the top can't flip it.
        # Positions guessed while the edge is faint (coasting) don't count:
        # they can overshoot.
        seen = self.tracker.weak == 0
        if seen and self.moving == "closing":
            self.extreme = max(self.extreme, row)
        elif seen and self.moving == "opening":
            self.extreme = min(self.extreme, row)
        if not seen:
            pass
        elif speed < -MOVE_SPEED and (self.moving != "closing" or self.extreme - row >= REVERSE):
            if self.moving != "opening":
                self.extreme = row
            self.moving, self.still_since = "opening", None
        elif speed > MOVE_SPEED and (self.moving != "opening" or row - self.extreme >= REVERSE):
            if self.moving != "closing":
                self.extreme = row
            self.moving, self.still_since = "closing", None
        elif self.moving and abs(speed) < STILL_SPEED:
            self.still_since = self.still_since or t
            if t - self.still_since >= STILL_FOR:
                self.moving = None
        if self.moving:
            return self.moving, row
        return ("closed" if row >= CLOSED_NEAR else "open"), row


class CombinedStates:
    """EdgeStates, with panel shift starting moves.

    The door's pattern shifting by more than SHIFT rows over SHIFT_LAG s
    (SHIFT_FRAMES frames running) starts opening or closing when the edge
    hasn't yet. The edge then takes over. A move started this way with no
    edge to follow ends once nothing has shifted for STILL_FOR."""

    SHIFT, SHIFT_LAG, SHIFT_FRAMES, MOTION = 0.5, 0.5, 2, 0.3

    def __init__(self) -> None:
        self.edge = EdgeStates()
        self.past: deque[tuple[float, np.ndarray]] = deque()
        self.run = 0  # frames in a row past SHIFT, signed by direction
        self.shift_move: str | None = None
        self.last_motion = 0.0

    def update(self, gray: np.ndarray, t: float) -> tuple[str, float | None]:
        p = methods.shift_profile(gray)
        self.past.append((t, p))
        while self.past[0][0] < t - self.SHIFT_LAG:
            self.past.popleft()
        shift = 0.0
        if t - self.past[0][0] > self.SHIFT_LAG * 0.8:
            shift, _ = methods.panel_shift(self.past[0][1], p)
        if abs(shift) > self.MOTION:
            self.last_motion = t
        if shift < -self.SHIFT:
            self.run = min(self.run, 0) - 1
        elif shift > self.SHIFT:
            self.run = max(self.run, 0) + 1
        else:
            self.run = 0

        e = self.edge
        if self.shift_move and t - self.last_motion > STILL_FOR:
            self.shift_move = None
        # Only in a direction the door can go: a closed door can only open,
        # a fully open one only close (the last creep onto the floor would
        # otherwise start a "closing" after it closed).
        lost = e.tracker.lost_at
        resting = None if e.tracker.row is not None else (
            "closed" if lost is None or lost >= BOTTOM else "open" if lost <= TOP else None)
        direction = "opening" if self.run < 0 else "closing"
        allowed = not ((resting == "closed" and direction == "closing")
                       or (resting == "open" and direction == "opening"))
        if not e.moving and abs(self.run) >= self.SHIFT_FRAMES and allowed:
            self.shift_move = direction
            e.moving, e.still_since = self.shift_move, None
            # Reversal is measured from here once the edge is seen.
            e.extreme = 1e9 if self.shift_move == "opening" else -1e9
        if self.shift_move and e.moving is None:
            e.moving = self.shift_move
        e.tracker.anywhere = self.shift_move is not None
        state, row = e.update(gray, t)
        if row is not None:
            self.shift_move = None  # the edge has taken over
        if row is None and self.shift_move:
            return self.shift_move, None
        return state, row


class RobustStates:
    """CombinedStates, made robust to the camera moving, being blinded, and
    starting up without history.

    - Alignment: while the door is at rest (closed, or fully open), the
      frame is compared with a reference of that state taken the first time
      it was seen; a new camera offset is adopted once it has held for
      align.Aligner.HOLD. Every frame is shifted back by the offset before
      the methods see it. A bump mid-move is corrected when the door stops.
    - Blinded frames (blown out or black) are skipped: the last state holds
      (BLIND_UNKNOWN s, then unknown) and the edge is looked for again where
      it should be by then.
    - Cold start: with no edge history, Meross saying closed means the edge
      is only looked for near the floor (a lit garage shows other edges).
    """

    BLIND_UNKNOWN = 3.0  # s of blinded/disturbed frames before "unknown"
    ALIGN_EVERY, ALIGN_MIN_RESPONSE = 0.5, 0.2

    def __init__(self) -> None:
        self.inner = CombinedStates()
        self.refs: dict[str, tuple[np.ndarray, float, float]] = {}
        self.dx = self.dy = 0.0
        self.candidate: tuple[float, float, float] | None = None
        self.last_align = -1e9
        self.state, self.row = "closed", None
        self.blind_since: float | None = None
        self.skipped = 0
        self.thumbs: deque[tuple[float, np.ndarray]] = deque()

    def _resting(self) -> str | None:
        tr = self.inner.edge.tracker
        if self.state == "closed":
            return "closed"
        if self.state == "open" and tr.row is None and tr.lost_at is not None and tr.lost_at <= TOP:
            return "fully_open"
        return None

    def _align(self, raw: np.ndarray, t: float) -> None:
        key = self._resting()
        if key is None or t - self.last_align < self.ALIGN_EVERY:
            return
        self.last_align = t
        e = align.edges(raw)
        if key not in self.refs:
            self.refs[key] = (e, self.dx, self.dy)
            return
        ref, rdx, rdy = self.refs[key]
        (ddx, ddy), resp = cv2.phaseCorrelate(ref, e)
        if resp < self.ALIGN_MIN_RESPONSE:
            return
        dx, dy, same = rdx + ddx, rdy + ddy, align.Aligner.SAME
        if abs(dx - self.dx) < same and abs(dy - self.dy) < same:
            self.candidate = None
        elif self.candidate and abs(dx - self.candidate[0]) < same and abs(dy - self.candidate[1]) < same:
            if t - self.candidate[2] >= align.Aligner.HOLD:
                self.dx, self.dy, self.candidate = dx, dy, None
        else:
            self.candidate = (dx, dy, t)

    def update(self, gray: np.ndarray, t: float, hint: str | None = None) -> tuple[str, float | None]:
        th = align.thumbnail(gray)
        self.thumbs.append((t, th))
        while self.thumbs[0][0] < t - DISTURB_LAG:
            self.thumbs.popleft()
        disturbed = (t - self.thumbs[0][0] > DISTURB_LAG * 0.8
                     and align.similarity(self.thumbs[0][1], th) < DISTURBED)
        if disturbed or not align.usable(gray):
            self.blind_since = self.blind_since or t
            self.skipped += 1
            if t - self.blind_since >= self.BLIND_UNKNOWN:
                return "unknown", None
            return self.state, self.row
        if self.skipped:
            self._after_blind(self.skipped)
            self.skipped, self.blind_since = 0, None
        self._align(gray, t)
        g = gray
        if abs(self.dx) >= 0.5 or abs(self.dy) >= 0.5:
            m = np.float32([[1, 0, -self.dx], [0, 1, -self.dy]])
            g = cv2.warpAffine(gray, m, (gray.shape[1], gray.shape[0]), borderMode=cv2.BORDER_REPLICATE)
        self.state, self.row = self._step(g, t, hint)
        return self.state, self.row

    def _after_blind(self, skipped: int) -> None:
        tr = self.inner.edge.tracker
        if tr.row is not None:
            tr.skip(skipped)
        self.inner.past.clear()  # don't compare across the blind spell

    def _step(self, g: np.ndarray, t: float, hint: str | None) -> tuple[str, float | None]:
        tr = self.inner.edge.tracker
        if tr.row is None and tr.lost_at is None and hint == "closed":
            tr.lost_at = BOTTOM  # cold start: Meross says closed
        return self.inner.update(g, t)


class MotionStates(RobustStates):
    """Motion first: panel shift says whether the door moves and which way;
    adding it up since the door was last closed gives its travel, which
    decides closed or open when it stops. The edge is used only to spot a
    close starting from fully open (only a sliver of door is in view then,
    so panel shift is slow). Meross, at rest, resets the travel.

    Shares RobustStates' guard against blinded and disturbed frames and its
    camera alignment."""

    START, START_FRAMES = 0.5, 2  # rows/LAG, frames in a row, to start a move
    REVERSE, REVERSE_FRAMES = 1.0, 5  # to reverse a move
    STILL = 0.3  # rows/LAG below which the door counts as still
    FULL = 110.0  # rows of travel from closed to fully open
    CLOSED_TRAVEL = 15.0  # a close ending within this is closed
    FULLY = 0.5  # share of FULL an open must travel to count as fully open
    EDGE_MOVE = 1.0  # rows per SHIFT_LAG for a tracked edge to count as moving

    def __init__(self) -> None:
        super().__init__()
        self.past: deque[tuple[float, np.ndarray]] = deque()
        self.tracker = methods.EdgeTracker()
        self.rest: str | None = None  # "closed" / "open"; None until known
        self.fully = False
        self.moving: str | None = None
        self.travel = 0.0
        self.run = 0
        self.still_since: float | None = None
        self.prev_t: float | None = None
        self.top_edge: float | None = None  # row an edge appeared at, fully open
        self.edge_past: deque[tuple[float, float | None]] = deque()

    def _resting(self) -> str | None:
        if self.moving:
            return None
        if self.rest == "closed":
            return "closed"
        return "fully_open" if self.rest == "open" and self.fully else None

    def _after_blind(self, skipped: int) -> None:
        self.past.clear()
        self.prev_t = None
        self.still_since = None  # blind frames are not evidence of stillness

    def _start(self, direction: str) -> None:
        self.moving, self.still_since, self.run = direction, None, 0

    def _stop(self, hint: str | None) -> None:
        last, self.moving = self.moving, None
        if last == "closing" and self.travel < self.CLOSED_TRAVEL:
            self.rest, self.travel, self.fully = "closed", 0.0, False
        else:
            # Integrated travel undercounts (66-98 of 110 rows at a full open),
            # so fully open is an edge at the top plus at least half the travel.
            tr = self.tracker
            top = tr.row if tr.row is not None else tr.lost_at
            self.rest = "open"
            self.fully = (last == "opening" and top is not None and top <= TOP
                          and self.travel >= self.FULLY * self.FULL)

    def _step(self, g: np.ndarray, t: float, hint: str | None) -> tuple[str, float | None]:
        p = methods.shift_profile(g)
        self.past.append((t, p))
        while self.past[0][0] < t - CombinedStates.SHIFT_LAG:
            self.past.popleft()
        shift, measured = 0.0, t - self.past[0][0] > CombinedStates.SHIFT_LAG * 0.8
        if measured:
            shift, _ = methods.panel_shift(self.past[0][1], p)
        dt = 0.0 if self.prev_t is None else t - self.prev_t
        self.prev_t = t

        if self.rest is None:  # cold start
            self.rest = "closed" if hint == "closed" else "open"
        # Meross is right about a door at rest on the floor: it resets drift
        # and ends a close the moment the door is down.
        if hint == "closed" and self.moving != "opening" and (self.moving or self.rest != "closed"):
            if self.moving == "closing" or self.travel < self.CLOSED_TRAVEL * 2:
                self.moving, self.rest, self.travel, self.fully = None, "closed", 0.0, False

        if shift < -self.START:
            self.run = min(self.run, 0) - 1
        elif shift > self.START:
            self.run = max(self.run, 0) + 1
        else:
            self.run = 0

        # The edge, only for a close starting from fully open: an edge
        # appearing near the top and moving down RISE rows.
        row = self.tracker.update(g)
        self.edge_past.append((t, row))
        while self.edge_past[0][0] < t - CombinedStates.SHIFT_LAG:
            self.edge_past.popleft()
        then = self.edge_past[0][1]
        edge_moving = row is not None and then is not None and abs(row - then) >= self.EDGE_MOVE
        if self.rest == "open" and self.fully and not self.moving:
            if row is None or row > TOP + 10:
                self.top_edge = None
            elif self.top_edge is None:
                self.top_edge = row
            elif row - self.top_edge >= RISE:
                self._start("closing")
                self.top_edge = None

        if not self.moving:
            if abs(self.run) >= self.START_FRAMES:
                direction = "opening" if self.run < 0 else "closing"
                if not ((self.rest == "closed" and direction == "closing")
                        or (self.rest == "open" and self.fully and direction == "opening")):
                    self._start(direction)
        else:
            self.travel = float(np.clip(self.travel - shift * dt / CombinedStates.SHIFT_LAG,
                                        0, self.FULL * 1.2))
            against = (self.moving == "opening" and self.run >= self.REVERSE_FRAMES
                       and shift > self.REVERSE) or (
                       self.moving == "closing" and -self.run >= self.REVERSE_FRAMES
                       and shift < -self.REVERSE)
            if against:
                self._start("closing" if self.moving == "opening" else "opening")
            elif not measured:
                pass  # no shift history yet (after a blind spell)
            elif edge_moving:
                self.still_since = None  # near the top the shift is weak; the edge isn't
            elif abs(shift) < self.STILL:
                self.still_since = self.still_since or t
                if t - self.still_since >= STILL_FOR:
                    self._stop(hint)
            else:
                self.still_since = None
        state = self.moving or self.rest
        return state, self.travel


METHODS = {"edge": EdgeStates, "combined": CombinedStates, "robust": RobustStates,
           "motion": MotionStates}


def labels(name: str) -> list[tuple[float, float, str]]:
    with open(cliplib.DATA / name / "labels.csv", newline="") as f:
        return [(float(r["start_s"]), float(r["end_s"]), r["state"]) for r in csv.DictReader(f)]


def label_at(segs, rel: float) -> tuple[str, bool]:
    """The labelled state, and whether rel is within TOLERANCE of a change."""
    near = any(abs(rel - s) < TOLERANCE for s, _, _ in segs[1:])
    for s, e, state in segs:
        if s <= rel < e:
            return state, near
    return segs[-1][2], near


def evaluate(name: str, plot: bool, method: str = "combined") -> dict:
    c = cliplib.load(name)
    segs = labels(name)
    m = METHODS[method]()
    rel = c.times - c.times[0]
    states, rows = [], []
    for f, t in zip(c.frames, c.times):
        g = cv2.cvtColor(f, cv2.COLOR_BGR2GRAY).astype(np.float32)
        s, r = m.update(g, t, c.meross_at(t)) if isinstance(m, RobustStates) else m.update(g, t)
        states.append(s)
        rows.append(np.nan if r is None else r)

    scored = [(states[i], *label_at(segs, rel[i])) for i in range(len(states))]
    counted = [(s, want) for s, want, near in scored if not near]
    accuracy = sum(s == want for s, want in counted) / len(counted)
    changes = sum(states[i] != states[i - 1] for i in range(1, len(states)))
    latencies = []
    for (start, _, state), prev in zip(segs[1:], segs):
        hit = next((rel[i] for i in range(len(rel)) if rel[i] >= start - TOLERANCE
                    and states[i] == state), None)
        latencies.append((prev[2], state, None if hit is None else hit - start))

    if plot:
        fig, ax = plt.subplots(2, 1, figsize=(14, 6), sharex=True,
                               gridspec_kw={"height_ratios": [4, 1]})
        ax[0].plot(rel, rows, ".", ms=2)
        ax[0].invert_yaxis()
        ax[0].set_ylabel("edge row")
        for s, e, state in segs:
            ax[0].axvspan(s, e, color=COLOURS[state], alpha=0.12)
        for i in range(len(rel) - 1):
            ax[1].axvspan(rel[i], rel[i + 1], color=COLOURS[states[i]], lw=0)
        ax[1].set_yticks([])
        ax[1].set_xlabel("seconds (background: labels; strip: method)")
        ax[0].set_title(f"{name}: {method}")
        fig.tight_layout()
        fig.savefig(cliplib.DATA / name / f"eval_{method}.png", dpi=80)
    return {"name": name, "accuracy": accuracy, "changes": changes,
            "expected_changes": len(segs) - 1, "latencies": latencies}


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("names", nargs="*")
    ap.add_argument("--plot", action="store_true")
    ap.add_argument("--method", choices=sorted(METHODS), nargs="*", default=sorted(METHODS))
    args = ap.parse_args()
    names = args.names or [n for n in cliplib.clips()
                           if (cliplib.DATA / n / "labels.csv").exists()]
    for method in args.method:
        print(f"== {method}")
        for n in names:
            r = evaluate(n, args.plot, method)
            lat = ", ".join(f"{a}->{b} {'never' if d is None else f'{d:+.1f}s'}"
                            for a, b, d in r["latencies"])
            print(f"{r['name']:20s} {r['accuracy'] * 100:5.1f}% right, "
                  f"{r['changes']} changes (want {r['expected_changes']}); {lat}")


if __name__ == "__main__":
    main()
