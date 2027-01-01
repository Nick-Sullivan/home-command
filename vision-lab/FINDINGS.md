# Findings: the garage door's state from its camera

December 2026, from 14 labelled clips. The hub runs the `motion` method
(`hub/src/vision/`); this file records why, and what it can't do yet.

## The scene

The camera is inside the garage, looking at a sectional door with four
panels. The substream is 352x288 at about 20 fps. Lighting swings a lot: in
daylight the camera switches between IR and colour and is overexposed while
the door opens; after a daytime close the garage is near black; the opener's
light and the garage light switch on and off. A car is often parked inside.
The camera can be bumped: one recording moved it 15 px.

## What was tried

| method | idea | where it failed |
|---|---|---|
| reference images | compare with closed and open frames | the lighting swings: same door, different picture |
| `edge` | follow the door's bottom edge (dark door above, bright outside below) | no edge when closed, faint at night, so moves were seen late |
| `combined` | `edge`, plus *panel shift* (how far the door's pattern moved in 0.5 s) to start moves | a bump and a light switching on gave false moves (14 changes instead of 4 on `night-bump`, 28% right on `night-light`) |
| `robust` | `combined`, plus a guard against blinded frames and camera alignment | at night the seams are stronger than the edge, so it locked onto a seam (12 changes on `night-bump`) |
| **`motion`** | panel shift first; the edge only near the top | right on every clip |

Panel shift was the reliable signal: it saw every move start in every clip,
day and night, car or not. Over all the clips, the largest shift with the
door still was 0.42 rows, against a threshold of 0.5. (That was the first 7 clips;
lights going off broke it, see below.)

## Scorecard (`cargo vision-eval`)

| clip | right | changes (want) | start of move (opening / closing) | settle (open / closed) |
|---|---|---|---|---|
| day-open-close | 95.7% | 4 (4) | −0.3 / +0.6 s | +1.5 / +1.9 s |
| day-stop-halfway | 93.5% | 4 (4) | −0.2 / +0.0 s | +1.8 / +1.6 s |
| dusk-open-close (car) | 94.7% | 4 (4) | +0.2 / +0.3 s | +2.0 / +2.0 s |
| dusk-open-close2 (car, IR) | 93.1% | 4 (4) | −0.2 / +0.2 s | +1.9 / +1.8 s |
| night-bump (camera bumped mid-open) | 93.9% | 4 (4) | −0.3 / +1.1 s | +0.6 / +2.4 s |
| night-light (lights and a person, door still) | 100% | 0 (0) | – | – |
| night-open-close (car) | 91.8% | 4 (4) | +0.1 / +1.6 s | +1.2 / +2.5 s |
| day-open-car-leaves | 99.6% | 2 (2) | +0.3 s / â€“ | +0.8 s / â€“ |
| day-close-car-leaves | 98.0% | 2 (2) | â€“ / +1.6 s | â€“ / +1.3 s |
| dusk-open-car-arrives | 100% | 2 (2) | +0.1 s / â€“ | +0.2 s / â€“ |
| day-open-lights-off (lights off mid-open) | 99.1% | 2 (2) | +0.2 s / â€“ | +1.3 s / â€“ |
| day-close-car-outside | 99.2% | 2 (2) | â€“ / 0.0 s | â€“ / +1.2 s |
| lights-off-car (door still) | 100% | 0 (0) | â€“ | â€“ |
| lights-off-empty (door still) | 100% | 0 (0) | â€“ | â€“ |
| day-open-close-car-leaves | 98.4% | 4 (4) | +0.2 / +1.5 s | +0.4 / +1.9 s |
| day-open-close-car-leaves2 (lights off as it opens) | 98.3% | 4 (4) | +0.1 / +1.5 s | +0.6 / +1.9 s |
| day-open-close-quick | 97.5% | 4 (4) | +0.5 / +1.5 s | +0.8 / +1.9 s |
| day-open-close-video-stalls | 98.4% | 4 (4) | 0.0 / +1.4 s | +0.9 / +1.5 s |
| day-lights-off-car (door still) | 100% | 0 (0) | – | – |
| day-lights-on-off-car (door still) | 100% | 0 (0) | – | – |
| day-sensor-flips (door still, sensor wrong) | 100% | 0 (0) | – | – |

"Right" is the share of frames in the labelled state, not counting 0.3 s
either side of each change. A negative time means the state changed slightly
before the label, which is within labelling accuracy. The Python lab gives the
same states on the first 7 clips, but doesn't have the percentage, the way back
from a false opening or the match check (below): those are only in the Rust.

For comparison, the opener's sensor said "closed" 1.4–2.5 s after the door
landed. It can't tell opening from open, or closing from open.

## How `motion` works

- **Panel shift** is measured over the last 0.5 s. Two frames in a row past
  0.5 rows start a move; five frames past 1 row the other way reverse it.
  Adding the shift up gives the travel since the door was last closed.
- **A move only starts on a good match:** the door's pattern must correlate at
  least 0.5 with where it was 0.5 s earlier. On 24 Dec 2026 the garage lights
  went off twice with the door shut, and it read as opening for about 3 s. A
  lit picture against a black one matched at 0.06â€“0.17, but the best match was
  still 2â€“4 rows up. At 0.5 no real move on the clips starts later; at 0.6 one
  close starts 1.8 s later. Once the door is moving, weaker matches count
  (`night-bump` goes down to 0.26).
- **A move can't start in the dark:** the door must be at least 3 (of 255)
  bright. On 24 and 30 Dec 2026 it again read as opening for 2 s after the
  lights went off. The picture was almost black, and what was left of it drifted
  up as the camera adjusted, matching well. A plain replay doesn't show it, but
  one with the picture moved 1–5 px does, on three lights-off clips. The false
  shifts come at a brightness of 0.8 or less; real openings start at 47 or more.
- **A close has landed** if its bottom edge was followed to within 5% of the
  floor and then went out, whatever the travel says. Against daylight the door
  is near black down there, so travel came up 18–44 rows short, and the state
  was "open" for up to 8 s, until the sensor said closed (4 closes, 25 to 30 Dec
  2026). While light still shows under the door, it isn't down.
- **A move ends** when the door has been still for 1.5 s. This wait is most
  of the settle time.
- **Fully open** means the edge stopped at the top and the door travelled at
  least half the full distance. The travel undercounts: a full open adds up
  to only 66–98 of 110 rows.
- **Percent open** (`open_percent` in the API, shown in the app while the
  door is partway): 0 closed and 100 fully open, which are sure; in between,
  the bottom edge's row while it's in view and within 12 points of where
  panel shift puts the door, and panel shift otherwise. Panel shift alone
  undercounted, by up to 50 points on a bright-day close. Now it's 1–4 points
  off on average, and 11 on `night-bump`, whose lens was covered mid-move. A
  hub started with the door open doesn't know, so it shows none until the
  door has been closed.
- **The edge** is used only near the top. It catches a close from fully open
  (only a sliver of door shows, so panel shift is slow there), and it keeps
  that close going while panel shift is weak.
- **Meross "closed"** resets the travel and ends a close.
- **A false opening** is undone once Meross has said closed for 8 s *and* the
  door's pattern matches how it looked when last closed. On 22 Dec 2026 the
  state was stuck on open for an hour: Meross was ignored once the false
  opening had added up to 30 rows. The match keeps a sensor stuck on closed
  from hiding an open door: over 5% open it never passed 0.4 on the clips,
  against 0.6 needed. Checked on false openings spliced from real footage;
  not yet on a real one.
- **Physics:** a closed door can only open, and a fully open one can only
  close.
- **Guard:** a frame that's blown out, or unlike the scene 0.5 s earlier (a
  hand over the lens, a light switching on), is skipped and the state holds.
  After 3 s of skipped frames the state is unknown.
- **Alignment:** while the door is at rest, the whole picture (minus the
  timestamp and name) is compared with a reference for that resting state by
  phase correlation. A new camera offset is adopted once it has held for 1 s,
  and every frame is shifted back by it.

## What it needs (`[[vision]]` in hub.toml)

These numbers depend on where the camera is mounted, so they're set per
home. All are in substream pixels:

- `strips`: columns that see only the door (clear of the opener's cord, the
  tracks and the lens streak).
- `edge_rows`: rows the bottom edge travels.
- `shift_rows`: rows measured for panel shift.
- `top`, `bottom`: where the edge counts as fully open, or lost at the floor.
- `full_travel`: rows of panel travel from closed to fully open.

The thresholds and timings are constants in `hub/src/vision/motion.rs`.

## Cost

About 1 ms per frame on the laptop (release build). The live hub, including
its ffmpeg, used 4.5% of one laptop core. A Pi 3 is roughly ten times slower:
check with `top` after the first release.

## Not yet known

- **A door about 10–15 cm open reads as closed.** No clip has one.
- **What started the false opening on 22 Dec 2026** (after dark, stuck for an
  hour). Lights going off is likely, but there's no clip of it.
- **Why the live detector misread the lights going off** when a replay of the
  same frames doesn't. A learned camera offset fits, but wasn't recorded;
  `camera.csv` now has it (`dx`, `dy`).
- **A close can be seen late** (3.5 s on 30 Dec 2026, live, and when the clips
  are replayed one after another).
- **Settling takes 1.2–2.5 s.** The edge reaching the floor could report
  closed sooner.
- **Not recorded yet:** a person standing in front of the door
  (`person-still`), a long idle run across dusk (`idle-dusk`), and strong
  sun. Record them with the steps in the README.
