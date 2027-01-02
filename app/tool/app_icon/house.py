"""The app icon's picture: a house under a big low moon, its garage door half up and the light spilling out.

`python3 house.py out.png` draws it as pixel art, and `python3 house.py out.png 16` smoothly.
"""
import math
import sys

from px import Art, save

INK = '#1d1030'


def sd(p, x, y):
    """Distance from (x, y) to the polygon [p], negative inside it."""
    d, inside = 1e9, False
    for (ax, ay), (bx, by) in zip(p, p[1:]+p[:1]):
        ex, ey, wx, wy = bx-ax, by-ay, x-ax, y-ay
        t = max(0, min(1, (wx*ex+wy*ey)/(ex*ex+ey*ey)))
        d = min(d, math.hypot(wx-ex*t, wy-ey*t))
        if (ay > y) != (by > y) and x < ex*(y-ay)/ey+ax: inside = not inside
    return -d if inside else d


def poly(*p, r=0):
    """A polygon grown by [r], which rounds its corners."""
    p = list(p)
    x0, x1 = min(x for x, _ in p)-r, max(x for x, _ in p)+r
    y0, y1 = min(y for _, y in p)-r, max(y for _, y in p)+r

    def shape(x, y): return x0 <= x <= x1 and y0 <= y <= y1 and sd(p, x, y) < r
    shape.box = x0, y0, x1, y1
    return shape


def disc(cx, cy, r): return lambda x, y: (x-cx)**2+(y-cy)**2 < r*r
def any_of(*shapes): return lambda x, y: any(f(x, y) for f in shapes)
def fill(colour): return lambda x, y: colour


# the smoke's puffs, from inside the chimney outwards
PUFFS = [(51.5, 10.5, .5), (52.5, 6.5, 2.8), (56.5, 2.6, 4), (63.5, -.6, 5.2), (72, -2.5, 6), (81, -5, 7.5), (92, -8, 9)]


def ease(u):
    u = min(1, max(0, u))
    return u*u*(3-2*u)


def house(scale, t=0, **window):
    """The picture, [t] of the way round its loop: 0 is the icon."""
    shut = ease(t/.42) if t < .5 else 1-ease((t-.55)/.45)    # the door rolls down, waits, then rolls up
    down = .475+.525*shut                                    # how much of the opening it covers
    light = (1-shut)**1.5                                    # how far the light reaches

    # dusk: a flat sky with a big low moon behind the house
    MOON = disc(20, 24, 19)
    def bg(x, y):
        if y > 54: return '#2f6160'
        return '#8f74c6' if MOON(x, y) else '#5f489c'
    A = Art(bg, scale, **window)
    A.zoom, A.frm, A.to = .92, (36, 60), (35.5, 61)

    # chimney smoke, drifting off to the right
    # each puff moves to where the next one was
    SMOKE = any_of(*(disc(*(p+(q-p)*t for p, q in zip(a, b))) for a, b in zip(PUFFS, PUFFS[1:])))
    A.layer(SMOKE, fill('#a994d2'), None)

    # the house's shadow, and the light down the driveway
    A.layer(poly((46, 61), (64, 56), (104, 61.6), (104, 62.4), (62, 65.5)), fill('#234a50'), None)
    if light > 0:
        A.layer(poly((14, 57), (42, 61), (42+24.2*light, 61+39*light), (14-50.6*light, 57+43*light)), fill('#ffd873'), None)

    # side wall with a lit window
    A.layer(poly((46, 30), (64, 33), (64, 55.6), (46, 61.4)), fill('#b58bb5'), INK, flat='#9a9a9a')
    A.layer(poly((51, 41.5), (60, 41.5), (60, 50.6), (51, 52.2)),
            lambda x, y: '#a8527a' if abs(x-55.5) < .8 else '#ffd873', INK, flat='#000000')

    # front wall
    WALL = poly((9, 34), (27.5, 13), (46, 33), (46, 61.4), (9, 56.6))
    def wallc(x, y):
        under = 14+abs(x-27.5)*1.07+10
        return '#e0b0a6' if y < under else '#ffe6c4'
    A.layer(WALL, wallc, INK)

    # garage: lit inside, the door half up
    HOLE = poly((14, 33), (41, 33), (41, 60.6), (14, 57.2))
    A.layer(HOLE, fill('#ffd873'), INK, flat='#000000')
    # the door's edges tilt with the wall: level at the top, along the ground at the bottom
    def ground(x): return 57.2+(x-14)*3.4/27
    def across(x, v): return 33+v*(ground(x)-33)
    def doorc(x, y):
        up = (down-(y-33)/(ground(x)-33))*26    # from its bottom edge
        return '#a48fca' if up > 2 and (up-3.5) % 4.4 < 1.1 else '#e0d7f3'
    A.layer(poly((14, 33), (41, 33), (41, across(41, down)), (14, across(14, down))), doorc, INK)

    # chimney
    A.layer(poly((48, 11), (55, 11), (55, 26), (48, 26)), lambda x, y: '#d98a72' if x < 52 else '#a4566a', INK)
    A.layer(poly((47, 9), (56, 9), (56, 12), (47, 12)), lambda x, y: '#f0ab8c' if x < 52 else '#c0707a', INK)

    # roof: the slope over the side wall, then the thick front edge
    def slopec(x, y):
        t = (y-8-(x-28)*.12)/24    # how far down the slope
        return '#8f2850' if t % .33 > .265 and t < .9 else '#c23d55'
    A.layer(poly((28, 8), (49, 14), (68.5, 35.5), (49.5, 34.5), r=.6), slopec, INK)
    EDGE = poly((27.5, 6.5), (51, 32.5), (48, 37), (27.5, 14.5), (7.5, 37.5), (4, 33.5), r=.8)
    A.layer(EDGE, lambda x, y: '#f26a5e' if x < 27.5 else '#dc4f58', INK)
    return A


if __name__ == '__main__':
    k = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    size = 576 if k == 1 else 72*k//2
    save(house(k).part(0, 0, 72, 72, size, size), sys.argv[1])
