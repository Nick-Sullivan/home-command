"""Saves a looping GIF, cropped to a circle, and its first frame as a PNG."""
import math
import struct
from collections import Counter

from px import save

CLEAR = 255
def _lzw(px):
    out, bits, held, width, nxt, table = bytearray(), 0, 0, 9, 258, {}
    def put(code):
        nonlocal bits, held
        bits |= code << held; held += width
        while held >= 8: out.append(bits & 255); bits >>= 8; held -= 8
    put(256); run = px[0]
    for p in px[1:]:
        k = run << 8 | p
        if k in table: run = table[k]; continue
        put(run)
        if nxt < 4096:
            table[k] = nxt
            if nxt == 1 << width: width += 1
            nxt += 1
        else: put(256); table, nxt, width = {}, 258, 9
        run = p
    put(run); put(257)
    if held: out.append(bits & 255)
    return bytes(out)
def _frame(job):
    now, last, size, ms = job    # only the box that changed is stored
    ys = [y for y in range(size) if not last or now[y] != last[y]] or [0]
    xs = [x for y in ys for x in range(size) if not last or now[y][x] != last[y][x]] or [0]
    x0, x1, y0, y1 = min(xs), max(xs)+1, min(ys), max(ys)+1
    data = _lzw([CLEAR if last and now[y][x] == last[y][x] else now[y][x] for y in range(y0, y1) for x in range(x0, x1)])
    return (b'\x21\xf9\x04\x05'+struct.pack('<H', ms//10)+bytes([CLEAR, 0, 0x2c])+struct.pack('<4H', x0, y0, x1-x0, y1-y0)+b'\0\x08'
            + b''.join(bytes([len(data[i:i+255])])+data[i:i+255] for i in range(0, len(data), 255))+b'\0')


def save_loop(pool, pics, file, ms):
    """[pics] are square frames of RGB rows, [ms] apart. Writes [file].gif and [file].png."""
    size = len(pics[0])
    mid = (size-1)/2
    inside = [[math.hypot(x-mid, y-mid) <= size/2 for x in range(size)] for y in range(size)]
    save([[(*c, 255 if inside[y][x] else 0) for x, c in enumerate(r)] for y, r in enumerate(pics[0])], f'{file}.png')

    def apart(a, b): return sum((i-j)**2 for i, j in zip(a, b))
    seen = Counter(c for p in pics for r in p for c in r)
    palette = []
    for c, _ in seen.most_common():
        if len(palette) < CLEAR and all(apart(c, p) > 60 for p in palette): palette.append(c)
    index = {c: min(range(len(palette)), key=lambda i: apart(palette[i], c)) for c in seen}
    nums = [[[index[c] if inside[y][x] else CLEAR for x, c in enumerate(r)] for y, r in enumerate(p)] for p in pics]
    body = pool.map(_frame, [(n, nums[i-1] if i else None, size, ms) for i, n in enumerate(nums)])
    table = b''.join(map(bytes, palette+[(0, 0, 0)]*(256-len(palette))))
    with open(f'{file}.gif', 'wb') as f:
        f.write(b'GIF89a'+struct.pack('<HH', size, size)+b'\xf7\xff\0'+table+b'\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0'+b''.join(body)+b'\x3b')
