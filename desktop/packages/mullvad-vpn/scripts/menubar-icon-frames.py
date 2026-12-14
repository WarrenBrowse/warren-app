#!/usr/bin/env python3
"""Draws the tray icon frames at every size a tray shows them.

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

The app hands a tray the image drawn for the very size it shows, so no tray
rescales it, and each size is drawn the way a font draws a glyph at a given
pixel size. The mark is slid on the pixel grid to where its edges cross the
fewest pixels, which keeps its straight stretches crisp, then each pixel takes
the share of it the mark covers, measured on SAMPLES x SAMPLES points, so every
diagonal and curve stays smooth. Whole pixels only would turn them into
staircases. The fill rises by whole rows, the veins are the design's strokes cut
out of the fill, and the notification dot is a disc inside a transparent ring.
A pixel the edges of both the dot and the W reach goes to the one covering more
of it, so every pixel keeps the one colour of its part.

Writes every tree the app reads: macOS PNGs at 22 and 44 px, and Windows and
Linux icons holding every size from 16 to 80 px, each in the production colours
and, under beta/, in the palette of graphics/menubar-beta-palette.txt.

Usage: menubar-icon-frames.py [icons-dir]
Needs numpy.
"""

import math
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
VEINS = (
    ((6.0, 4.3), (7.2, 6.4), (8.1, 9.4), (8.4, 12.6)),
    ((18.6, 4.6), (17.0, 6.6), (15.6, 9.4), (14.8, 12.2)),
)
VEIN_WIDTH = 1.45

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
# The ring stays a whole pixel wide at the smallest sizes, where the design's
# would shrink under one and the dot would read as part of the W.
DOT_GAP_MIN_PX = 1.0
# How far, in pixels, the dot may move from its place in the design to take less
# of the W, and what each pixel of travel costs against a pixel of the W taken.
DOT_TRAVEL = 3
DOT_TRAVEL_COST = 0.75

# Samples per grid unit of the master drawing every size is read from.
MASTER_RES = 96
# Placement search: sub-pixel steps of the offset, and samples per pixel side.
OFFSET_STEPS = 8
COVERAGE_SAMPLES = 6
# Samples per pixel side of the drawn images: 256 per pixel, one per step of an
# 8-bit alpha.
SAMPLES = 16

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


def stamp(master, polyline, radius):
    """Marks every point of the master within `radius` grid units of a
    polyline, its ends rounded."""
    size = master.shape[0]
    reach = int(radius * MASTER_RES)
    yy, xx = np.mgrid[-reach:reach + 1, -reach:reach + 1]
    disc = xx * xx + yy * yy <= (radius * MASTER_RES) ** 2
    centres = [polyline[-1]]
    for a, b in zip(polyline[:-1], polyline[1:]):
        steps = max(1, int(np.hypot(*(b - a)) * MASTER_RES / 4))
        centres.extend(a + (b - a) * t for t in np.linspace(0, 1, steps, endpoint=False))
    for centre in centres:
        cx, cy = centre * MASTER_RES
        x0, y0 = int(cx) - reach, int(cy) - reach
        xs0, ys0 = max(0, x0), max(0, y0)
        xs1, ys1 = min(size, x0 + 2 * reach + 1), min(size, y0 + 2 * reach + 1)
        master[ys0:ys1, xs0:xs1] |= disc[ys0 - y0:ys1 - y0, xs0 - x0:xs1 - x0]


def build_masters():
    """The design at MASTER_RES samples per grid unit: the outline's stroke,
    the inside of its path, and the veins."""
    size = GRID * MASTER_RES
    polyline = outline_polyline()
    inside = np.zeros((size, size), bool)
    centres = (np.arange(size) + 0.5) / MASTER_RES
    xa, ya = polyline[:-1, 0], polyline[:-1, 1]
    xb, yb = polyline[1:, 0], polyline[1:, 1]
    for row, y in enumerate(centres):
        crossing = (ya > y) != (yb > y)
        xs = np.sort(xa[crossing] + (y - ya[crossing]) * (xb[crossing] - xa[crossing])
                     / (yb[crossing] - ya[crossing]))
        for left, right in zip(xs[0::2], xs[1::2]):
            inside[row, (centres >= left) & (centres < right)] = True
    stroke = np.zeros((size, size), bool)
    stamp(stroke, polyline, HALF_STROKE)
    veins = np.zeros((size, size), bool)
    for curve in VEINS:
        stamp(veins, bezier(*curve, 199), VEIN_WIDTH / 2)
    return stroke, inside, veins


_MASTERS = None


def masters():
    global _MASTERS
    if _MASTERS is None:
        _MASTERS = build_masters()
    return _MASTERS


def sample(master, n, ox, oy, k):
    """The master read at k x k points of each pixel of an n px canvas, with
    the grid slid by (ox, oy) pixels."""
    scale = n / GRID
    points = (np.arange(n * k) + 0.5) / k
    ix = np.clip(((points - ox) / scale * MASTER_RES).astype(int), 0, GRID * MASTER_RES - 1)
    iy = np.clip(((points - oy) / scale * MASTER_RES).astype(int), 0, GRID * MASTER_RES - 1)
    return master[np.ix_(iy, ix)]


def cover(points, n):
    """The share of each pixel its sample points cover."""
    k = points.shape[0] // n
    return points.reshape(n, k, n, k).mean((1, 3))


def placement(n):
    """The sub-pixel offset at which the silhouette crosses the fewest pixels:
    its straight stretches then fall on pixel edges."""
    stroke, inside, _ = masters()
    best = None
    steps = np.arange(-0.5, 0.5, 1 / OFFSET_STEPS)
    for ox in steps:
        for oy in steps:
            cov = cover(sample(stroke, n, ox, oy, COVERAGE_SAMPLES)
                        | sample(inside, n, ox, oy, COVERAGE_SAMPLES), n)
            blur = np.minimum(cov, 1 - cov).sum()
            if best is None or blur < best[0]:
                best = (blur, ox, oy)
    return best[1], best[2]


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


def enclosed(outline):
    """The inside of a closed outline: the pixels off it that no path through
    pixels off it, stepping sideways or up and down, joins to the border."""
    inside = ~outline
    for region in components(inside, FOUR):
        if region[0].any() or region[-1].any() or region[:, 0].any() or region[:, -1].any():
            inside &= ~region
    return inside


class Drawing:
    """The mark drawn for one canvas size, each part as the share of every
    pixel it covers."""

    def __init__(self, n):
        self.n = n
        self.scale = n / GRID
        self.ox, self.oy = placement(n)
        stroke, inside, veins = (sample(master, n, self.ox, self.oy, SAMPLES)
                                 for master in masters())
        self.stroke = stroke
        self.solid = stroke | (inside & ~veins)
        self.outline = cover(stroke, n)
        self.filled = cover(self.solid, n)
        # The pixels the shape tests read as the inside: off the outline, and
        # cut off from the border by it.
        self.inside = enclosed(self.outline >= 0.5)
        self.rows = np.repeat(np.arange(n)[:, None], n, 1)
        rows = np.nonzero(self.inside.any(1))[0]
        securing_row = self.fit_securing_row(rows[0])
        self.levels = frame_levels(rows[-1] + 1, securing_row, rows[0])
        # The unsecured W is the outline alone, and the secured one is filled
        # to its very tips, the rows the inside shares with the outline
        # included.
        self.levels[0] = n
        self.levels[-1] = 0
        self.dot, self.outline_cut, self.filled_cut = self.fit_dot()

    def filled_rows(self, frame):
        return (np.arange(self.n) + 0.5 >= self.levels[frame])[:, None]

    def fit_securing_row(self, top):
        """The first row the securing frame fills: the one under the design's
        line, or higher where the rows above it would still join the ears."""
        design = int(np.ceil(SECURING_LEVEL * self.scale + self.oy - 0.5))
        least = math.ceil(self.n / 8)
        for row in range(design, top, -1):
            ears = components(self.inside & (self.rows < row), FOUR)
            if len(ears) == 2 and min(int(ear.sum()) for ear in ears) >= least:
                return row
        raise SystemExit(f'no fill line keeps the ears apart at {self.n} px')

    def fit_dot(self):
        """The dot near its place in the design whose ring takes the least of
        the W, and leaves every frame of the W in one piece."""
        n, scale = self.n, self.scale
        diameter = max(DOT_MIN_PX, DOT_DIAMETER * scale)
        radius = diameter / 2
        ring = radius + max(DOT_GAP_MIN_PX, DOT_GAP * scale)
        cx0 = DOT_CENTRE[0] * scale + self.ox
        cy0 = DOT_CENTRE[1] * scale + self.oy
        # An even width centred on a pixel corner, an odd one on a pixel centre:
        # either way the disc spans whole pixels across.
        half = 0.0 if round(diameter) % 2 == 0 else 0.5
        coarse = (np.arange(n * COVERAGE_SAMPLES) + 0.5) / COVERAGE_SAMPLES
        cy_grid, cx_grid = np.meshgrid(coarse, coarse, indexing='ij')
        candidates = []
        for jx in range(-DOT_TRAVEL, DOT_TRAVEL + 1):
            for jy in range(-DOT_TRAVEL, DOT_TRAVEL + 1):
                cx = round(cx0 - half) + half + jx
                cy = round(cy0 - half) + half + jy
                if cx - radius < 0 or cy - radius < 0 or cx + radius > n:
                    continue
                knocked = cover(np.hypot(cx_grid - cx, cy_grid - cy) <= ring, n)
                cost = (knocked * self.filled).sum() + DOT_TRAVEL_COST * np.hypot(cx - cx0, cy - cy0)
                candidates.append((cost, jx, jy, cx, cy))
        candidates.sort()
        fine = (np.arange(n * SAMPLES) + 0.5) / SAMPLES
        fy, fx = np.meshgrid(fine, fine, indexing='ij')
        for _, _, _, cx, cy in candidates:
            distance = np.hypot(fx - cx, fy - cy)
            kept = distance > ring
            dot = cover(distance <= radius, n)
            outline_cut = cover(self.stroke & kept, n)
            filled_cut = cover(self.solid & kept, n)
            if all(self.apart(*separate(np.where(self.filled_rows(frame), filled_cut, outline_cut), dot))
                   for frame in range(len(self.levels))):
                return dot, outline_cut, filled_cut
        raise SystemExit(f'no place for the notification dot at {n} px')

    @staticmethod
    def apart(mark, dot):
        """Whether the W is in one piece and the dot stands off it, reading
        each where it covers at least half of a pixel."""
        return (len(components(mark >= 0.5, EIGHT)) == 1
                and len(components((mark >= 0.5) | (dot >= 0.5), EIGHT)) == 2)

    def frame(self, frame, notification):
        """The W of one frame, and the dot when it carries one, each as the
        share of every pixel it covers."""
        rows = self.filled_rows(frame)
        if notification:
            return separate(np.where(rows, self.filled_cut, self.outline_cut), self.dot)
        return np.where(rows, self.filled, self.outline), np.zeros((self.n, self.n))


def separate(mark, dot):
    """Gives each pixel the dot and the W both reach to the one covering more
    of it. Such a pixel sits at the edge of both, where either covers a sliver,
    and a blend of the two colours would be a third colour in the icon."""
    shared = (mark > 0) & (dot > 0)
    return np.where(shared & (dot >= mark), 0, mark), np.where(shared & (dot < mark), 0, dot)


def rgb(colour):
    return [int(colour[i:i + 2], 16) for i in (1, 3, 5)]


def paint(mark, dot, colour, dot_colour):
    """An RGBA image of the W and the dot, each pixel in the colour of the one
    part it holds and as opaque as that part covers it."""
    if ((mark > 0) & (dot > 0)).any():
        raise SystemExit('a pixel holds both the W and the dot')
    image = np.zeros(mark.shape + (4,), np.uint8)
    image[mark > 0, :3] = rgb(colour)
    image[dot > 0, :3] = rgb(dot_colour)
    image[..., 3] = np.round((mark + dot) * 255).astype(np.uint8)
    image[image[..., 3] == 0] = 0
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
