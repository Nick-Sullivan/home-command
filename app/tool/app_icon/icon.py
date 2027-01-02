"""Draws every app icon file and the loading animation: `mise run icons`

Android's adaptive icon is 108dp wide and launchers show the middle 72dp, cropped to any shape, so the scene is
drawn 18 cells past the icon on every side.
"""
import math
import shutil
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from gif import save_loop
from house import house
from px import save

TOOL = Path(__file__).parents[1]
RES = TOOL.parent / 'android/app/src/main/res'
DENSITIES = {'mdpi': 1, 'hdpi': 1.5, 'xhdpi': 2, 'xxhdpi': 3, 'xxxhdpi': 4}
FULL = dict(left=-18, top=-18, width=108, height=108)
ICON = dict(left=0, top=0, width=72, height=72)

# The loading animation: how many frames, how long each shows (ms), and the parts of the icon that move in it.
FRAMES, MS = 36, 70
MOVES = [dict(left=0, top=34, width=72, height=38), dict(left=44, top=0, width=28, height=16)]


def circle(rows):
    """For Android 7, which has no adaptive icons."""
    r = len(rows) / 2

    def alpha(x, y):
        return round(255 * max(0, min(1, r - math.hypot(x + .5 - r, y + .5 - r) + .5)))

    return [[(*c, alpha(x, y)) for x, c in enumerate(row)] for y, row in enumerate(rows)]


def colour():
    art = house(12, **FULL)
    for name, d in DENSITIES.items():
        save(art.part(**FULL, w=round(108 * d), h=round(108 * d)), RES / f'drawable-{name}/ic_launcher_foreground.png')
        save(circle(art.part(**ICON, w=round(48 * d), h=round(48 * d))), RES / f'mipmap-{name}/ic_launcher.png')
    # Uploaded by hand in the Play Console, which rounds the corners itself.
    save(art.part(**ICON, w=512, h=512), TOOL / 'play-store-icon.png')


def themed():
    art = house(12, **FULL, flat=True, line=1.5)
    for name, d in DENSITIES.items():
        rows = art.part(**FULL, w=round(108 * d), h=round(108 * d))
        save([[(255, 255, 255, c[0]) for c in r] for r in rows], RES / f'drawable-{name}/ic_launcher_monochrome.png')


def moved(i):
    """The moving parts of frame [i], each with its top left corner, at 8 pixels a cell."""
    return [(p['left'] * 8, p['top'] * 8, house(16, i / FRAMES, **p).part(**p, w=p['width'] * 8, h=p['height'] * 8)) for p in MOVES]


def still():
    return house(16, **ICON).part(**ICON, w=576, h=576)


def animation(still, frames):
    for parts in frames:
        rows = [list(r) for r in still]
        for left, top, part in parts:
            for y, r in enumerate(part):
                rows[top + y][left:left + len(r)] = r
        yield rows


if __name__ == '__main__':
    with ProcessPoolExecutor() as pool:
        jobs = [pool.submit(colour), pool.submit(themed)]
        first, frames = pool.submit(still), pool.map(moved, range(FRAMES))
        save_loop(pool, list(animation(first.result(), frames)), TOOL.parent / 'assets/loading', MS)
        # Android's launch screen shows the first frame.
        shutil.copyfile(TOOL.parent / 'assets/loading.png', RES / 'drawable-nodpi/loading_still.png')
        for job in jobs:
            job.result()
