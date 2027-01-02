"""Flat art on a grid of cells: layers painted back to front, each with its own outline."""
import struct
import zlib


def rgb(h):
    return tuple(int(h[i:i + 2], 16) for i in (1, 3, 5))


class Art:
    """The icon is cells 0 to 72 each way; [left], [top], [width] and [height] show more of the scene.

    Each cell is [scale] pixels wide. With [flat], it's white shapes with black gaps for outlines, [line] cells wide.
    """

    def __init__(self, bg, scale, left=0, top=0, width=72, height=72, flat=False, line=1):
        self.k, self.left, self.top, self.flat = scale, left, top, flat
        self.w, self.h = round(width * scale), round(height * scale)
        self.zoom, self.frm, self.to = 1, (0, 0), (0, 0)    # layers can be enlarged about a point and moved
        self.p = [[(0, 0, 0) if flat else rgb(bg(*self.at(x, y))) for x in range(self.w)] for y in range(self.h)]
        k = round(scale * line)
        r = range(-k, k + 1)
        self.ring = [(a, b) for a in r for b in r if (a or b) and a * a + b * b <= k * k]

    def at(self, x, y):
        return (x + .5) / self.k + self.left, (y + .5) / self.k + self.top

    def layer(self, shape, paint, outline='#1b0d06', flat='#ffffff'):
        if self.flat and not outline:
            return    # shadows and flat details
        k, w, h, rgbs = self.k, self.w, self.h, {}

        def view(x, y):
            x, y = self.at(x, y)
            return (x - self.to[0]) / self.zoom + self.frm[0], (y - self.to[1]) / self.zoom + self.frm[1]

        x0, y0, x1, y1 = -k, -k, w + k, h + k
        if box := getattr(shape, 'box', None):    # the shape stays inside it: only saves time
            def px(v, i, start):
                return int(((v - self.frm[i]) * self.zoom + self.to[i] - start) * k)
            x0, y0 = max(x0, px(box[0], 0, self.left) - 1), max(y0, px(box[1], 1, self.top) - 1)
            x1, y1 = min(x1, px(box[2], 0, self.left) + 2), min(y1, px(box[3], 1, self.top) + 2)
        m = {(x, y) for y in range(y0, y1) for x in range(x0, x1) if shape(*view(x, y))}
        if outline:
            line = (0, 0, 0) if self.flat else rgb(outline)
            for x, y in [q for q in m if any((q[0] + a, q[1] + b) not in m for a, b in ((1, 0), (-1, 0), (0, 1), (0, -1)))]:
                for a, b in self.ring:
                    q = (x + a, y + b)
                    if q not in m and 0 <= q[0] < w and 0 <= q[1] < h:
                        self.p[q[1]][q[0]] = line
        for x, y in m:
            if 0 <= x < w and 0 <= y < h:
                c = flat if self.flat else paint(*view(x, y))
                self.p[y][x] = rgbs.setdefault(c, rgb(c))

    def part(self, left, top, width, height, w, h):
        """The cells from ([left], [top]), averaged down to [w] by [h] pixels."""
        ox, oy = (left - self.left) * self.k, (top - self.top) * self.k

        def spans(n, size, o):
            out = []
            for i in range(n):
                a, b = o + i * size / n, o + (i + 1) * size / n
                out.append([(j, min(j + 1, b) - max(j, a)) for j in range(int(a), min(int(b) + 1, 10**6)) if min(j + 1, b) - max(j, a) > 1e-9])
            return out

        xs, ys = spans(w, width * self.k, ox), spans(h, height * self.k, oy)
        rows = []
        for sy in ys:
            row = []
            for sx in xs:
                t = [0, 0, 0]
                area = 0
                for y, wy in sy:
                    line = self.p[y]
                    for x, wx in sx:
                        f = wx * wy
                        area += f
                        c = line[x]
                        t[0] += c[0] * f
                        t[1] += c[1] * f
                        t[2] += c[2] * f
                row.append(tuple(round(v / area) for v in t))
            rows.append(row)
        return rows


def save(rows, file):
    """Writes rows of RGB or RGBA pixels as a PNG."""
    channels = len(rows[0][0])

    def chunk(t, d):
        return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d))

    raw = b''.join(b'\0' + b''.join(map(bytes, r)) for r in rows)
    head = struct.pack('>IIBBBBB', len(rows[0]), len(rows), 8, {3: 2, 4: 6}[channels], 0, 0, 0)
    with open(file, 'wb') as f:
        f.write(b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', head) + chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b''))
