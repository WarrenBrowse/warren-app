#!/usr/bin/env python3
"""Writes the SVG sources of the tray icon frames.

The tray icon is the W of the rabbit ears, redrawn for the menu bar on a grid of
24 units as one closed outline of constant weight: the logo's hand-traced
contour thins under a pixel at 22 px and turns to grey there. Its tunnel state
is told by how much of the inside of the W is filled, so it survives the
monochrome variants, where colour is gone:

  unsecured  outline only
  securing   the base filled, up to just under the notch between the ears
  secured    filled to the tips of the ears

Each state is drawn in one colour. Once the ears are filled, a vein is cut
through each of them, following the free inner strokes of the logo, so the two
ears still read as two when the W is solid. The veins are transparent, so they
hold in the monochrome variants too.

The frames in between are the fill rising, which is what the tray animates
through when the state changes. generate-menubar-icons.sh renders them.

Usage: menubar-icon-frames.py [output-dir]
Standard library only, so it runs wherever the generator does.
"""

import re
import sys
from pathlib import Path

SCRIPT_DIR = Path(__file__).resolve().parent
DEFAULT_OUT = SCRIPT_DIR.parent / 'assets' / 'images' / 'menubar-icons' / 'svg'

# Every colour below has a beta counterpart in graphics/menubar-beta-palette.txt;
# the generator refuses a source painting anything that table does not name.
UNSECURED = '#E9503A'
SECURING = '#F09A2A'
SECURED = '#62BE48'
PLACEHOLDER = '#8C8C8C'
# The notification dot keeps its colour in both builds: it means "attention",
# not a tunnel state. notification.svg is where that colour is set.
NOTIFICATION_SOURCE = 'notification.svg'

GRID = 24
OUTLINE = (
    'M7.7 21.3 C6.0 21.3 4.4 16.4 4.0 11.4 C3.7 7.2 4.1 2.0 5.6 1.6 '
    'C7.3 1.3 9.9 6.9 10.6 12.4 C10.8 13.9 11.7 14.4 12.4 13.3 '
    'C14.0 8.2 17.3 2.6 19.6 2.3 C21.0 2.1 20.9 5.2 20.1 8.2 '
    'C19.0 12.6 17.2 17.4 15.4 20.1 C14.7 21.2 13.9 21.0 13.1 20.4 '
    'C12.1 19.6 11.0 19.6 10.0 20.4 C9.3 21.0 8.5 21.3 7.7 21.3 Z'
)
# 2 units is 1.8 px at 22 px and 1.3 px at 16 px: every edge lands on a fully
# opaque pixel at the sizes the menu bars use.
STROKE = 2.0
VEINS = 'M6.0 4.3 C7.2 6.4 8.1 9.4 8.4 12.6 M18.6 4.6 C17.0 6.6 15.6 9.4 14.8 12.2'
VEIN_WIDTH = 1.45

# The fill line of each state, in grid units from the top. Empty sits under the
# lowest point of the outline, securing just under the notch between the ears,
# so a full base against empty ears reads at 16 px, and secured over the tips.
EMPTY_LEVEL = 21.5
SECURING_LEVEL = 13.46
SECURED_LEVEL = 1.4

# Frames of the fill rising through the base, then through the ears. The tray
# steps one frame per tick, so these counts and the controller's pace set how
# long a state change takes. SECURING_FRAME in tray-icon-controller.ts is
# BASE_STEPS, and its frame count is BASE_STEPS + EAR_STEPS + 1.
BASE_STEPS = 5
EAR_STEPS = 8

# The notification dot sits in the notch between the ear tips, the one place of
# the mark no state ever paints, inside a transparent ring that keeps it apart
# from the W when both are the same tint.
DOT = (12.4, 3.2, 2.5)
DOT_GAP = 3.65


def svg(colour, level, notification, dot_colour=None):
    defs = [
        f'<clipPath id="level"><rect x="0" y="{level:.2f}" width="{GRID}" height="{GRID}"/>'
        '</clipPath>',
        f'<mask id="veins" maskUnits="userSpaceOnUse" x="0" y="0" width="{GRID}" height="{GRID}">'
        f'<rect width="{GRID}" height="{GRID}" fill="#fff"/>'
        f'<path d="{VEINS}" fill="none" stroke="#000" stroke-width="{VEIN_WIDTH}" '
        'stroke-linecap="round"/></mask>',
    ]
    body = []
    if level < EMPTY_LEVEL:
        # The stroke carries the fill under the outline, or the two antialiased
        # edges leave a light seam between them.
        body.append(
            f'<g mask="url(#veins)"><path d="{OUTLINE}" fill="{colour}" stroke="{colour}" '
            f'stroke-width="{STROKE}" stroke-linejoin="round" clip-path="url(#level)"/></g>'
        )
    body.append(
        f'<path d="{OUTLINE}" fill="none" stroke="{colour}" stroke-width="{STROKE}" '
        'stroke-linejoin="round"/>'
    )
    content = ''.join(body)
    if notification:
        x, y, r = DOT
        defs.append(
            f'<mask id="dot-gap" maskUnits="userSpaceOnUse" x="0" y="0" width="{GRID}" '
            f'height="{GRID}"><rect width="{GRID}" height="{GRID}" fill="#fff"/>'
            f'<circle cx="{x}" cy="{y}" r="{DOT_GAP}" fill="#000"/></mask>'
        )
        content = (
            f'<g mask="url(#dot-gap)">{content}</g>'
            f'<circle cx="{x}" cy="{y}" r="{r}" fill="{dot_colour}"/>'
        )
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {GRID} {GRID}">'
        f'<defs>{"".join(defs)}</defs>{content}</svg>\n'
    )


def frames():
    """(colour, level) for every frame, unsecured first. The fill rises in even
    steps of height, in the securing colour until it reaches the tips."""
    out = [(UNSECURED, EMPTY_LEVEL)]
    for step in range(1, BASE_STEPS + 1):
        out.append((SECURING, EMPTY_LEVEL + (SECURING_LEVEL - EMPTY_LEVEL) * step / BASE_STEPS))
    for step in range(1, EAR_STEPS + 1):
        level = SECURING_LEVEL + (SECURED_LEVEL - SECURING_LEVEL) * step / EAR_STEPS
        out.append((SECURED if step == EAR_STEPS else SECURING, level))
    return out


def main():
    out_dir = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_OUT
    out_dir.mkdir(parents=True, exist_ok=True)
    notification_colour = re.search(
        r'#[0-9A-Fa-f]{6}', (DEFAULT_OUT / NOTIFICATION_SOURCE).read_text()).group(0)
    for stale in out_dir.glob('tray-*.svg'):
        stale.unlink()
    for index, (colour, level) in enumerate(frames(), start=1):
        for notification in (False, True):
            suffix = '_notification' if notification else ''
            (out_dir / f'tray-{index}{suffix}.svg').write_text(
                svg(colour, level, notification, notification_colour))
            (out_dir / f'tray-{index}_mono{suffix}.svg').write_text(
                svg('#000000', level, notification, '#000000'))
    (out_dir / 'tray-placeholder.svg').write_text(svg(PLACEHOLDER, EMPTY_LEVEL, False))
    print(f'{len(frames())} frames written to {out_dir}')


if __name__ == '__main__':
    main()
