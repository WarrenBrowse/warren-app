#!/usr/bin/env python3
"""Draws the tray icon frames, pixel by pixel, at every size a tray shows them.

The tray icon is the W of the rabbit ears, redrawn for the menu bar on a grid of
24 units as one closed outline of constant weight. Its tunnel state is told by
how much of the inside of the W is filled, so it survives the monochrome
variants, where colour is gone:

  unsecured  outline only
  securing   the base filled, up to just under the notch between the ears
  secured    filled to the tips of the ears

Each state is drawn in one colour. Once the ears are filled, a vein is cut
through each of them, following the free inner strokes of the logo, so the two
ears still read as two when the W is solid. The frames in between are the fill
rising, which is what the tray animates through when the state changes.

A tray shows the icon a few pixels tall. A vector rendering leaves every edge
in half-covered pixels, which the panel behind them turns into a grey blur, and
an image scaled to another size blurs all over again. So every size is drawn
for itself, the way a pixel font is hinted: the mark is slid on the pixel grid
to where its edges cover the fewest pixels in part, then each pixel is either
the mark or the panel, never a blend. The outline is a ring of whole pixels
whose weight follows the size, the fill rises by whole rows, the veins are
fitted inside the ears at the widest weight that still reads, and the
notification dot is a disc of whole pixels set where its transparent ring cuts
the least of the W.

Writes every tree the app reads: macOS PNGs at 22 and 44 px, and Windows and
Linux icons holding every size from 16 to 80 px, each in the production colours
and, under beta/, in the palette of graphics/menubar-beta-palette.txt.

Usage: menubar-icon-frames.py [icons-dir]
Needs numpy.
"""

import re
import struct
import sys
import zlib
from pathlib import Path

import numpy as np

SCRIPT_DIR = Path(__file__).resolve().parent
ICONS_DIR = SCRIPT_DIR.parent / 'assets' / 'images' / 'menubar-icons'
PALETTE_FILE = SCRIPT_DIR.parents[3] / 'graphics' / 'menubar-beta-palette.txt'
# The notification dot keeps its colour in both builds: it means "attention",
# not a tunnel state. This file is where that colour is set.
NOTIFICATION_SOURCE = ICONS_DIR / 'svg' / 'notification.svg'

# A non-prod build (beta and staging) reads the same file names one directory
# deeper, drawn in the beta palette (src/main/tray-icon.ts).
NON_PROD_DIR = 'beta'

UNSECURED = '#E9503A'
SECURING = '#F09A2A'
SECURED = '#62BE48'
PLACEHOLDER = '#8C8C8C'

DARWIN_SIZES = {'': 22, '@2x': 44}
# Windows and Linux read an .ico holding every size from 16 to 80 px, and the
# app hands the tray the one it draws at (src/main/tray-icon-size.ts): the
# small icon size of the display scale on Windows, MulDiv(16, dpi, 96), from
# 16 px at 100 % to 80 at 500 % and any size in between for a custom scale, and
# the panel's icon size times the scale on Linux. Each is stored as a PNG.
ICO_SIZES = range(16, 81)

GRID = 24
# The outline, on the 24-unit grid: one closed path of cubic segments.
OUTLINE_START = (7.7, 21.3)
OUTLINE = (
    ((6.0, 21.3), (4.4, 16.4), (4.0, 11.4)),
    ((3.7, 7.2), (4.1, 2.0), (5.6, 1.6)),
    ((7.3, 1.3), (9.9, 6.9), (10.6, 12.4)),
    ((10.8, 13.9), (11.7, 14.4), (12.4, 13.3)),
    ((14.0, 8.2), (17.3, 2.6), (19.6, 2.3)),
    ((21.0, 2.1), (20.9, 5.2), (20.1, 8.2)),
    ((19.0, 12.6), (17.2, 17.4), (15.4, 20.1)),
    ((14.7, 21.2), (13.9, 21.0), (13.1, 20.4)),
    ((12.1, 19.6), (11.0, 19.6), (10.0, 20.4)),
    ((9.3, 21.0), (8.5, 21.3), (7.7, 21.3)),
)
# The stroke is centred on the outline and 2 units wide: the silhouette is the
# path filled, grown by half of it.
HALF_STROKE = 1.0
# The outline ring is one pixel per 12 px of canvas, at least one.
RING_PER_PX = 1 / 12
VEINS = (
    ((6.0, 4.3), (7.2, 6.4), (8.1, 9.4), (8.4, 12.6)),
    ((18.6, 4.6), (17.0, 6.6), (15.6, 9.4), (14.8, 12.2)),
)
VEIN_WIDTH = 1.45
# A vein must keep most of its path inside the ear to read as one stroke...
VEIN_WHOLE = 0.85
VEIN_ENOUGH = 0.5
# ...and leave at least half of the ear filled, or a full ear reads as empty.
VEIN_MAX_SHARE = 0.5

# The securing fill line, in grid units from the top: just under the notch
# between the ears, so a full base against empty ears reads at 16 px. Each size
# moves it up to the first row that keeps the two ears apart, and spreads the
# other frames over the rows its inside actually has.
SECURING_LEVEL = 13.46

# Frames of the fill rising through the base, then through the ears. The tray
# steps one frame per tick, so these counts and the controller's pace set how
# long a state change takes. SECURING_FRAME in tray-icon-controller.ts is
# BASE_STEPS, and its frame count is BASE_STEPS + EAR_STEPS + 1.
BASE_STEPS = 5
EAR_STEPS = 8

# The notification dot sits in the notch between the ear tips, the one place of
# the mark no state ever paints, inside a transparent ring that keeps it apart
# from the W when both are the same tint.
DOT_CENTRE = (12.4, 3.2)
DOT_DIAMETER = 5.0
DOT_MIN_PX = 4
DOT_GAP = 1.15
# How far, in pixels, the dot may move from its place in the design to cut less
# of the W, and what each pixel of travel costs against a pixel of the W cut.
DOT_TRAVEL = 3
DOT_TRAVEL_COST = 0.75

# Samples per grid unit of the master silhouette every size is read from.
MASTER_RES = 96
# Placement search: sub-pixel steps of the offset, and samples per pixel.
OFFSET_STEPS = 8
COVERAGE_SAMPLES = 6

FOUR = ((1, 0), (-1, 0), (0, 1), (0, -1))
EIGHT = FOUR + ((1, 1), (1, -1), (-1, 1), (-1, -1))


def frame_colours():
    """The colour of every frame, unsecured first: the fill rises in the
    securing colour until it reaches the tips."""
    return [UNSECURED] + [SECURING] * (BASE_STEPS + EAR_STEPS - 1) + [SECURED]


def frame_levels(empty, securing, full):
    """The fill line of every frame, in pixels from the top: even steps of
    height through the base, from empty to the securing line, then through the
    ears to full."""
    return ([empty]
            + [empty + (securing - empty) * step / BASE_STEPS for step in range(1, BASE_STEPS + 1)]
            + [securing + (full - securing) * step / EAR_STEPS for step in range(1, EAR_STEPS + 1)])


def bezier(p0, p1, p2, p3, steps):
    t = np.linspace(0, 1, steps + 1)[:, None]
    u = 1 - t
    p0, p1, p2, p3 = (np.array(p, float) for p in (p0, p1, p2, p3))
    return u ** 3 * p0 + 3 * u * u * t * p1 + 3 * u * t * t * p2 + t ** 3 * p3


def outline_polyline():
    points = [np.array([OUTLINE_START], float)]
    current = OUTLINE_START
    for c1, c2, end in OUTLINE:
        points.append(bezier(current, c1, c2, end, 48)[1:])
        current = end
    return np.vstack(points)


def segment_distance(points, polyline):
    """Distance from each point to a polyline."""
    a = polyline[:-1]
    ab = polyline[1:] - a
    length = (ab * ab).sum(-1)
    out = np.empty(len(points))
    for start in range(0, len(points), 4096):
        p = points[start:start + 4096, None, :]
        t = np.clip(((p - a) * ab).sum(-1) / length, 0, 1)
        nearest = a + t[..., None] * ab
        out[start:start + 4096] = np.sqrt(((p - nearest) ** 2).sum(-1)).min(1)
    return out


def master_silhouette():
    """The stroked, filled outline at MASTER_RES samples per grid unit."""
    size = GRID * MASTER_RES
    master = np.zeros((size, size), bool)
    polyline = outline_polyline()
    centres = (np.arange(size) + 0.5) / MASTER_RES
    xa, ya = polyline[:-1, 0], polyline[:-1, 1]
    xb, yb = polyline[1:, 0], polyline[1:, 1]
    for row, y in enumerate(centres):
        crossing = (ya > y) != (yb > y)
        xs = np.sort(xa[crossing] + (y - ya[crossing]) * (xb[crossing] - xa[crossing])
                     / (yb[crossing] - ya[crossing]))
        for left, right in zip(xs[0::2], xs[1::2]):
            master[row, (centres >= left) & (centres < right)] = True
    radius = int(HALF_STROKE * MASTER_RES)
    yy, xx = np.mgrid[-radius:radius + 1, -radius:radius + 1]
    disc = xx * xx + yy * yy <= (HALF_STROKE * MASTER_RES) ** 2
    for a, b in zip(polyline[:-1], polyline[1:]):
        steps = max(1, int(np.hypot(*(b - a)) * MASTER_RES / 4))
        for t in np.linspace(0, 1, steps, endpoint=False):
            cx, cy = (a + (b - a) * t) * MASTER_RES
            x0, y0 = int(cx) - radius, int(cy) - radius
            xs0, ys0 = max(0, x0), max(0, y0)
            xs1, ys1 = min(size, x0 + 2 * radius + 1), min(size, y0 + 2 * radius + 1)
            master[ys0:ys1, xs0:xs1] |= disc[ys0 - y0:ys1 - y0, xs0 - x0:xs1 - x0]
    return master


_MASTER = None


def coverage(n, ox, oy):
    """How much of each pixel of an n px canvas the silhouette covers, with the
    grid slid by (ox, oy) pixels."""
    global _MASTER
    if _MASTER is None:
        _MASTER = master_silhouette()
    k = COVERAGE_SAMPLES
    scale = n / GRID
    samples = (np.arange(n * k) + 0.5) / k
    ix = np.clip(((samples - ox) / scale * MASTER_RES).astype(int), 0, GRID * MASTER_RES - 1)
    iy = np.clip(((samples - oy) / scale * MASTER_RES).astype(int), 0, GRID * MASTER_RES - 1)
    return _MASTER[np.ix_(iy, ix)].reshape(n, k, n, k).mean((1, 3))


def placement(n):
    """The sub-pixel offset at which the silhouette covers the fewest pixels in
    part, and the coverage there."""
    best = None
    steps = np.arange(-0.5, 0.5, 1 / OFFSET_STEPS)
    for ox in steps:
        for oy in steps:
            cov = coverage(n, ox, oy)
            blur = np.minimum(cov, 1 - cov).sum()
            if best is None or blur < best[0]:
                best = (blur, ox, oy, cov)
    return best[1], best[2], best[3]


def distance_to_outside(mask):
    """Distance from each pixel of a mask to the nearest pixel outside it, the
    border of the canvas counting as outside."""
    n = mask.shape[0]
    padded = np.zeros((n + 2, n + 2), bool)
    padded[1:-1, 1:-1] = mask
    oy, ox = np.nonzero(~padded)
    iy, ix = np.nonzero(padded)
    distance = np.zeros(padded.shape)
    for start in range(0, len(iy), 2048):
        dy = iy[start:start + 2048, None] - oy[None]
        dx = ix[start:start + 2048, None] - ox[None]
        distance[iy[start:start + 2048], ix[start:start + 2048]] = np.sqrt(dy * dy + dx * dx).min(1)
    return distance[1:-1, 1:-1]


def components(mask, steps):
    """The connected regions of a mask, largest first."""
    h, w = mask.shape
    seen = np.zeros(mask.shape, bool)
    found = []
    for y, x in zip(*np.nonzero(mask)):
        if seen[y, x]:
            continue
        region = np.zeros(mask.shape, bool)
        stack = [(y, x)]
        seen[y, x] = True
        while stack:
            cy, cx = stack.pop()
            region[cy, cx] = True
            for dx, dy in steps:
                ny, nx = cy + dy, cx + dx
                if 0 <= ny < h and 0 <= nx < w and mask[ny, nx] and not seen[ny, nx]:
                    seen[ny, nx] = True
                    stack.append((ny, nx))
        found.append(region)
    return sorted(found, key=lambda region: -int(region.sum()))


def pixel_chain(curve, scale, ox, oy):
    """A curve as a one-pixel line, each pixel touching the next by an edge or
    a corner, with the corner pixels that would double it dropped."""
    points = bezier(*curve, 399)
    px = np.floor(points[:, 0] * scale + ox).astype(int)
    py = np.floor(points[:, 1] * scale + oy).astype(int)
    chain = []
    for x, y in zip(px, py):
        if not chain or chain[-1] != (x, y):
            chain.append((x, y))
    out = []
    for i, pixel in enumerate(chain):
        if out and i + 1 < len(chain):
            before, after = out[-1], chain[i + 1]
            diagonal = abs(before[0] - after[0]) <= 1 and abs(before[1] - after[1]) <= 1
            corner = (before[0] == pixel[0] or before[1] == pixel[1]) and \
                (pixel[0] == after[0] or pixel[1] == after[1])
            if diagonal and corner:
                continue
        out.append(pixel)
    return out


def vein_footprint(curve, width, n, scale, ox, oy):
    """The pixels a vein of `width` px covers, drawn along its curve."""
    mask = np.zeros((n, n), bool)
    if width == 1:
        for x, y in pixel_chain(curve, scale, ox, oy):
            if 0 <= x < n and 0 <= y < n:
                mask[y, x] = True
        return mask
    centres = np.arange(n) + 0.5
    gx, gy = np.meshgrid(centres, centres)
    points = np.stack([((gx - ox) / scale).ravel(), ((gy - oy) / scale).ravel()], 1)
    distance = segment_distance(points, bezier(*curve, 199)).reshape(n, n) * scale
    return distance <= width / 2


def dilate(mask, steps):
    """Grows a mask by `steps` pixels, corners included."""
    h, w = mask.shape
    for _ in range(steps):
        padded = np.pad(mask, 1)
        mask = np.logical_or.reduce(
            [padded[1 + dy:1 + dy + h, 1 + dx:1 + dx + w] for dx, dy in EIGHT + ((0, 0),)])
    return mask


class Drawing:
    """The mark drawn for one canvas size, every part a mask of whole pixels."""

    def __init__(self, n):
        self.n = n
        self.scale = n / GRID
        self.ox, self.oy, cov = placement(n)
        self.silhouette = cov >= 0.5
        self.rows = np.repeat((np.arange(n) + 0.5)[:, None], n, 1)
        ring = max(1, round(n * RING_PER_PX))
        self.ring = self.silhouette & (distance_to_outside(self.silhouette) <= ring)
        self.inside = self.silhouette & ~self.ring
        rows = np.nonzero(self.inside.any(1))[0]
        self.securing_row = self.fit_securing_row(rows[0])
        self.levels = frame_levels(rows[-1] + 1, self.securing_row, rows[0])
        self.veins = self.fit_veins()
        self.dot, self.knockout = self.fit_dot()

    def fit_securing_row(self, top):
        """The first row the securing frame fills: the one under the design's
        line, or higher where the rows above it would still join the ears."""
        design = int(np.ceil(SECURING_LEVEL * self.scale + self.oy - 0.5))
        for row in range(design, top, -1):
            if len(components(self.inside & (self.rows < row), FOUR)) == 2:
                return row
        raise SystemExit(f'no fill line keeps the ears apart at {self.n} px')

    def fit_veins(self):
        """Cuts each vein into its ear at the widest weight both ears hold:
        nearly whole along its path, and taking at most half of the ear. The
        path may slide a pixel either way to land inside the ear. A size where
        no weight fits keeps its ears whole, which no size reaches today."""
        n, scale = self.n, self.scale
        ears = self.inside & (self.rows < self.securing_row)
        ear_regions = components(ears, FOUR)
        shifts = sorted(((sx, sy) for sx in (-1, 0, 1) for sy in (-1, 0, 1)),
                        key=lambda shift: abs(shift[0]) + abs(shift[1]))
        for width in range(max(1, round(VEIN_WIDTH * scale)), 0, -1):
            cuts = []
            for curve in VEINS:
                best = None
                for sx, sy in shifts:
                    footprint = vein_footprint(curve, width, n, scale, self.ox + sx, self.oy + sy)
                    parts = components(footprint & ears, EIGHT)
                    if not parts:
                        continue
                    cut = parts[0]
                    share = cut.sum() / footprint.sum()
                    if share >= VEIN_WHOLE:
                        best = cut
                        break
                    if share >= VEIN_ENOUGH and (best is None or cut.sum() > best.sum()):
                        best = cut
                if best is None:
                    break
                ear = max(ear_regions, key=lambda region: int((region & best).sum()))
                if best.sum() > VEIN_MAX_SHARE * ear.sum():
                    break
                cuts.append(best)
            if len(cuts) == len(VEINS):
                return np.logical_or.reduce(cuts)
        return np.zeros((n, n), bool)

    def fit_dot(self):
        """The dot near its place in the design whose ring cuts the least of the
        W, and leaves every frame of the W in one piece."""
        n, scale = self.n, self.scale
        diameter = max(DOT_MIN_PX, round(DOT_DIAMETER * scale))
        gap = max(1, round(DOT_GAP * scale))
        cx0 = DOT_CENTRE[0] * scale + self.ox
        cy0 = DOT_CENTRE[1] * scale + self.oy
        half = 0.0 if diameter % 2 == 0 else 0.5
        yy, xx = np.mgrid[0:n, 0:n] + 0.5
        candidates = []
        for jx in range(-DOT_TRAVEL, DOT_TRAVEL + 1):
            for jy in range(-DOT_TRAVEL, DOT_TRAVEL + 1):
                cx = round(cx0 - half) + half + jx
                cy = round(cy0 - half) + half + jy
                if cx - diameter / 2 < 0 or cy - diameter / 2 < 0 or cx + diameter / 2 > n:
                    continue
                dot = np.hypot(xx - cx, yy - cy) <= diameter / 2 + 1e-9
                knockout = dilate(dot, gap)
                cost = (knockout & self.silhouette).sum() + \
                    DOT_TRAVEL_COST * np.hypot(cx - cx0, cy - cy0)
                candidates.append((cost, jx, jy, dot, knockout))
        candidates.sort(key=lambda candidate: candidate[:3])
        for _, _, _, dot, knockout in candidates:
            if all(len(components(self.mask(frame) & ~knockout, EIGHT)) == 1
                   for frame in range(len(self.levels))):
                return dot, knockout
        raise SystemExit(f'no place for the notification dot at {n} px')

    def mask(self, frame):
        """The W of one frame: the ring, and the inside filled from the frame's
        line down, veins cut."""
        fill = self.inside & (self.rows >= self.levels[frame]) & ~self.veins
        return self.ring | fill

    def frame(self, frame, notification):
        """The W of one frame, and the dot when it carries one."""
        mask = self.mask(frame)
        if notification:
            return mask & ~self.knockout, self.dot
        return mask, np.zeros_like(mask)


def rgb(colour):
    return [int(colour[i:i + 2], 16) for i in (1, 3, 5)]


def paint(mark, dot, colour, dot_colour):
    image = np.zeros(mark.shape + (4,), np.uint8)
    image[mark] = rgb(colour) + [255]
    image[dot] = rgb(dot_colour) + [255]
    return image


def png(image):
    """An 8-bit RGBA PNG, with no chunk beyond the three it needs."""
    h, w, _ = image.shape
    raw = b''.join(b'\x00' + image[y].tobytes() for y in range(h))

    def chunk(kind, data):
        body = kind + data
        return struct.pack('>I', len(data)) + body + struct.pack('>I', zlib.crc32(body))

    return (b'\x89PNG\r\n\x1a\n'
            + chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 6, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(raw, 9))
            + chunk(b'IEND', b''))


def ico(images):
    """An .ico of full-colour images, each stored as a PNG."""
    entries = [(image.shape[0], png(image)) for image in images]
    out = struct.pack('<HHH', 0, 1, len(entries))
    offset = 6 + 16 * len(entries)
    for size, data in entries:
        dimension = 0 if size >= 256 else size
        out += struct.pack('<BBBBHHII', dimension, dimension, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return out + b''.join(data for _, data in entries)


def beta_palette():
    """The production accent to beta accent table. Every comment line of the
    file starts with a hash and a space, so a data row cannot be one."""
    table = {}
    for line in PALETTE_FILE.read_text().splitlines():
        row = re.fullmatch(r'(#[0-9A-Fa-f]{6})\s+(#[0-9A-Fa-f]{6})\s*', line)
        if row:
            table[row.group(1).upper()] = row.group(2).upper()
    for colour in (UNSECURED, SECURING, SECURED):
        if colour not in table:
            # A state restyled in prod must not reach a beta build still
            # wearing the production colour, which is what the tree is for.
            raise SystemExit(f'{colour} has no beta accent in {PALETTE_FILE}')
    return table


def clear(directory):
    """Drops the frames a previous run wrote, so a frame removed from the
    animation does not linger in the tree."""
    directory.mkdir(parents=True, exist_ok=True)
    for stale in directory.glob('tray-*'):
        if stale.is_file():
            stale.unlink()


def main():
    icons_dir = Path(sys.argv[1]) if len(sys.argv) > 1 else ICONS_DIR
    dot_colour = re.search(r'#[0-9A-Fa-f]{6}', NOTIFICATION_SOURCE.read_text()).group(0).upper()
    palette = beta_palette()
    sizes = sorted({*DARWIN_SIZES.values(), *ICO_SIZES})
    drawings = {n: Drawing(n) for n in sizes}

    for tree, recolour in (('', lambda colour: colour),
                           (NON_PROD_DIR, lambda colour: palette.get(colour, colour))):
        darwin, linux, win32 = (icons_dir / platform / tree for platform in ('darwin', 'linux', 'win32'))
        for directory in (darwin, linux, win32):
            clear(directory)

        def image(n, frame, notification, colour, dot):
            mark, spot = drawings[n].frame(frame, notification)
            return paint(mark, spot, colour, dot)

        def icon(frame, notification, colour, dot):
            return ico([image(n, frame, notification, colour, dot) for n in ICO_SIZES])

        for frame, colour in enumerate(frame_colours()):
            tinted = recolour(colour)
            name = f'tray-{frame + 1}'
            for notification in (False, True):
                suffix = '_notification' if notification else ''
                for retina, n in DARWIN_SIZES.items():
                    (darwin / f'{name}{suffix}{retina}.png').write_bytes(
                        png(image(n, frame, notification, tinted, dot_colour)))
                    (darwin / f'{name}{suffix}Template{retina}.png').write_bytes(
                        png(image(n, frame, notification, '#000000', '#000000')))
                coloured = icon(frame, notification, tinted, dot_colour)
                white = icon(frame, notification, '#FFFFFF', '#FFFFFF')
                black = icon(frame, notification, '#000000', '#000000')
                for directory, variants in ((linux, (('', coloured), ('_white', white))),
                                            (win32, (('', coloured), ('_white', white),
                                                     ('_black', black)))):
                    for variant, data in variants:
                        (directory / f'{name}{variant}{suffix}.ico').write_bytes(data)
        # The startup icon on Linux, until the tunnel state is known: neutral
        # grey and no state, so both trees hold the same bytes.
        (linux / 'tray-placeholder.ico').write_bytes(icon(0, False, PLACEHOLDER, PLACEHOLDER))

    print(f'{len(frame_colours())} frames drawn at {len(sizes)} sizes into {icons_dir}')


if __name__ == '__main__':
    main()
