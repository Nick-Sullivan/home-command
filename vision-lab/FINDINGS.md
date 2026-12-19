# Findings: the garage door's state from its camera

December 2026, from 7 labelled clips. The hub runs the `motion` method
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
door still was 0.42 rows, against a threshold of 0.5.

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

"Right" is the share of frames in the labelled state, not counting 0.3 s
either side of each change. A negative time means the state changed slightly
before the label, which is within labelling accuracy. The Python lab and the
Rust port give identical scores.

For comparison, the opener's sensor said "closed" 1.4–2.5 s after the door
landed. It can't tell opening from open, or closing from open.

## How `motion` works

- **Panel shift** is measured over the last 0.5 s. Two frames in a row past
  0.5 rows start a move; five frames past 1 row the other way reverse it.
  Adding the shift up gives the travel since the door was last closed.
- **A move ends** when the door has been still for 1.5 s. This wait is most
  of the settle time.
- **Fully open** means the edge stopped at the top and the door travelled at
  least half the full distance. The travel undercounts: a full open adds up
  to only 66–98 of 110 rows.
- **Percent open** (`open_percent` in the API, shown in the app while the
  door is partway): 0 closed and 100 fully open, which are sure; in
  between, travel over the travel of the last full open (`full_travel`
  until there's been one), capped at 1–99. Rough: on the clips a first open
  climbs to about 79% before snapping to 100%, and a close can stall at
  around 40% before snapping to 0. A hub started with the door open
  doesn't know, so it shows none until the door has been closed.
- **The edge** is used only near the top. It catches a close from fully open
  (only a sliver of door shows, so panel shift is slow there), and it keeps
  that close going while panel shift is weak.
- **Meross "closed"** resets the travel and ends a close.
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
- **Settling takes 1.2–2.5 s.** The edge reaching the floor could report
  closed sooner.
- **Not recorded yet:** a person standing in front of the door
  (`person-still`), a long idle run across dusk (`idle-dusk`), and strong
  sun. Record them with the steps in the README.
