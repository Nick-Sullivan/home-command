# Vision lab

Offline experiments on telling the garage door's state (open / closed /
opening / closing) from the garage camera. Python plus OpenCV, run with
`mise run lab`; it never ships. The method that won (`motion`, see
[FINDINGS.md](FINDINGS.md)) is ported to the hub (`hub/src/vision/`), and
`cargo vision-eval` scores that Rust code on the same clips. The Rust code
is the one that ships, so it's the one to change and score.

Footage goes in `vision-lab/data/<name>/` and is gitignored, because it's
footage of the garage.

## Adding a video

1. Get it: `mise run pull-clips` fetches what the hub recorded by itself
   (below). Or record one: `mise run record-clip <name>`; you move the
   door from the app.
2. Rename the folder by what it shows (`day-open-car-leaves`): clip names are
   committed in `baseline.json`, and a date would tell people when you come
   and go.
3. Label it: `mise run lab label.py <name>`, then write `data/<name>/labels.csv`
   from the sheets (below).
4. Score the hub's detector on every clip, from the repo root:
   `cargo vision-eval`. If it gets the new clip wrong, change the detector
   (below).
5. Take the scores into the baseline: `cargo vision-eval --accept`, then
   `cargo test`.
6. Ship it: commit (with `vision-lab/baseline.json`) and push to main. The
   Pi installs it by itself ([docs/releasing.md](../docs/releasing.md)).

## Changing the detector

The total score may not get worse; a single clip may, if the others make up for
it. Each clip scores up to 100 points:

- the percent of frames in the right state,
- less 5 for each second its state changes show late, on average,
- less 0.5 for each point the percentage is off, on average,
- or 0 if a state change is wrong or missed, or the percentage is more than 12
  points off on average.

The total is the clips' average. `cargo vision-eval` prints both next to the last
accepted ones (`vision-lab/baseline.json`), and fails if the total is lower or a
clip is missing. New and relabelled clips count from the next run on.
`cargo vision-eval <name>` scores one clip, and `--dump <name>` prints it frame
by frame.

`cargo vision-eval --accept` saves the scores, and refuses if the total got worse.

After any edit to the detector (`align.rs`, `frame.rs`, `motion.rs` or
`signals.rs`, even a comment), `cargo test` fails until you've accepted again.
CI runs it too, so a release can't carry a detector that wasn't scored.

The camera's framing (`[[vision]]` in hub.toml) only needs measuring again
if the camera is moved for good; a bump is undone by the detector.

## The hub's own recordings

With `record_minutes` set in `[[vision]]` (hub.toml), the hub records a clip
whenever the camera says the door is moving, rightly or not, or the opener's
sensor changes. A clip starts a minute before that and ends once the door has
been still for 30 s, or at `record_minutes`. The hub keeps up to 500 MB and
deletes the oldest first (`hub/src/vision/record.rs`).

```sh
mise run pull-clips          # to data/<start, local time>/, then deletes them from the Pi
```

They hold the substream only, `meross.csv` (a reading every 5 s) and
`camera.csv`: what the live detector said, frame by frame, and the camera
offset it was undoing (`dx`, `dy`). Compare that with a
replay (`--dump`): a replay starts fresh, so it can miss a mistake that built
up over hours. A door that moves partway is missed if the camera misses it
too. Clips without a `labels.csv` aren't scored.

## Record

From the repo root, in WSL:

```sh
mise run record-clip <name>                 # 3 minutes; Ctrl+C stops early
mise run record-clip <name> -Seconds 3600   # long idle runs
```

It records the camera's substream and main stream (video copied, every frame
stamped with its arrival time), and reads the opener's open/closed about once
a second into `meross.csv`. It only reads the opener; you move the door
yourself, from the app. Start the recording, wait about 10 s, move the door,
and let it settle for about 10 s before stopping.

| name | what to do | why |
|---|---|---|
| `day-open-close` | daytime, no car: open fully, wait 20 s, close fully | the basic case |
| `day-stop-halfway` | open, press again about halfway (it stops), wait, then close | partial positions, stops |
| `night-open-close` | as the first, after dark | IR with no daylight |
| `sun-open-close` | as the first, in strong or low sun | exposure jump, shadows |
| `car-open-close` | as the first, with the car parked inside | lower panels hidden |
| `person-still` | door still: walk in front of it, stand there, leave | false movement |
| `idle-dusk` | door still for 30–60 min, spanning dusk (`-Seconds 3600`) | lighting changes, the IR switch |
| `bump` *(optional)* | door still: nudge the camera slightly | camera movement |

## Label

```sh
mise run lab label.py <name>          # contact sheets in data/<name>/sheets/
```

A frame every 0.5 s, captioned with the time since the start and what the
opener said. `mise run lab explore.py <name>` draws `data/<name>/kymo.png`: a
vertical strip through the door over time, where the door's edges and seams
show as lines. `mise run lab trace.py <name>` prints a method's signal over time.

## Evaluate

```sh
mise run lab evaluate.py --plot                    # every method, every clip with labels.csv
mise run lab evaluate.py night-open-close --method combined
```

Scores each clip against its labels: the share of frames in the right state,
how often the state changed (vs. how often it should have), and how long each
change took to show. `--plot` writes `data/<name>/eval_<method>.png`.

Methods (in `methods.py` and `evaluate.py`):
- `edge`: follows the door's bottom edge (the step to the brighter outside
  below it) from frame to frame. Gives position, stops, closed (the edge
  vanishes at the floor) and fully open (it vanishes behind the header).
- `combined`: `edge`, plus *panel shift* (how far the door's pattern moved in
  the last 0.5 s) to catch the start of a move, which `edge` sees late at
  night when the edge is faint.
- `robust`: `combined`, plus a guard that holds the state through blinded or
  disturbed frames (lights switching, a bump; "unknown" after 3 s) and camera
  alignment measured while the door is at rest (`align.py`).
- `motion`: panel shift first. It starts and reverses moves, and adding it up
  gives the travel. A move ends when the door has been still for 1.5 s. Fully
  open means the edge is at the top and at least half the travel was made. The
  edge is used only to catch a close from fully open, and to keep that close
  going while panel shift is weak near the top. Meross "closed" resets the
  travel. Uses the same guard and alignment as `robust`.

Debugging: `mise run lab peaks.py <name> --from 2 --to 14` prints the edge
candidates per frame; `mise run lab shift.py <name> --from 4 --to 12` prints the
panel shift; `mise run lab align.py <name>` prints the camera offset.

Labels are read from the kymograph and checked at 0.25 s on the sheets
(`label.py --step 0.25 --from ... --to ...`) where a move starts slowly: the
kymograph alone put the night clip's start a second late.

To check labels by eye, `mise run lab view.py <name>` writes
`data/<name>/labelled.mp4`: the clip with the label, the live detector's state
and the sensor under the picture. Run `mise run lab percent.py <name>` first to
label how far open the door is while it moves, measured from its bottom edge;
the video then shows that too, with a yellow line at the edge. After dark the
edge is faint, so it's looked for near the opener's usual timing: trust those
clips to about 5%. If the camera is moved, add its new columns to `CAMERA`.

`labels.csv` has one row per stretch, with no commas in the note:

```
start_s,end_s,state,position_pct,note
0.0,3.4,closed,0,car inside
3.4,20.3,opening,,
```
