import fs from 'fs';
import path from 'path';
import { describe, expect, it } from 'vitest';

import {
  TRAY_ICON_FRAME_COUNT,
  trayIconFileName,
  trayIconSuffix,
  trayIconTargetFrame,
} from '../../src/main/tray-icon-controller';
import { coverage } from './png-pixels';
import { covered, enclosed, icoImages, Mask, pngRaster, Raster, regions } from './tray-rasters';

const ASSETS_DIR = path.resolve(__dirname, '../../assets/images/menubar-icons');
const PLATFORMS = ['darwin', 'linux', 'win32'] as const;
const BETA = 'beta';
const TREES = ['', BETA];

// Electron hands the Windows tray LoadImage(path, SM_CXSMICON) (Tray::SetImage
// in shell/browser/api/electron_api_tray.cc). The small icon size is
// MulDiv(16, dpi, 96): 16 px at 100 %, 20 at 125 %, 24 at 150 %, up to 80 at
// 500 %, and a custom scale lands on any size in between. An .ico without that
// exact size is stretched by Windows from its nearest image, which blurs it.
const WINDOWS_SMALL_ICON_SIZES = Array.from({ length: 80 - 16 + 1 }, (_, i) => 16 + i);

const UNSECURED = trayIconTargetFrame('unsecured');
const SECURING = trayIconTargetFrame('securing');
const SECURED = trayIconTargetFrame('secured');
const FRAMES = Array.from({ length: TRAY_ICON_FRAME_COUNT }, (_, frame) => frame);

const STATE_COLOURS = { unsecured: '#E9503A', securing: '#F09A2A', secured: '#62BE48' };
const NOTIFICATION_DOT = '#FF4F86';

const listings = new Map<string, string[]>();

/**
 * The icon files of one tree, relative to it. The beta tree is a subdirectory
 * of the production one, so the production listing leaves it out.
 */
function iconFiles(platform: string, tree: string): string[] {
  const key = path.join(platform, tree);
  const cached = listings.get(key);
  if (cached) {
    return cached;
  }
  const root = path.join(ASSETS_DIR, platform, tree);
  const walk = (dir: string): string[] =>
    fs.readdirSync(path.join(root, dir), { withFileTypes: true }).flatMap((entry) => {
      const relative = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        return tree === '' && dir === '' && entry.name === BETA ? [] : walk(relative);
      }
      return /\.(png|ico)$/.test(entry.name) ? [relative] : [];
    });
  const files = walk('').sort();
  listings.set(key, files);
  return files;
}

/** The icon name a file holds, without its retina marker or extension. */
const iconName = (file: string) => path.basename(file).replace(/(@2x)?\.(png|ico)$/, '');

interface Render {
  label: string;
  raster: Raster;
}

/** Every image a file holds: a PNG is one, an .ico one per full-colour size. */
function rendersOf(platform: string, tree: string, file: string): Render[] {
  const buf = fs.readFileSync(path.join(ASSETS_DIR, platform, tree, file));
  const label = path.join(platform, tree, file);
  if (file.endsWith('.ico')) {
    return icoImages(buf).flatMap((image) =>
      image.raster ? [{ label: `${label} at ${image.size} px`, raster: image.raster }] : [],
    );
  }
  return [{ label, raster: pngRaster(buf) }];
}

/** One icon, as each size of it the tree ships. */
function sizesOf(platform: string, tree: string, name: string): Map<number, Raster> {
  const sizes = new Map<number, Raster>();
  for (const file of iconFiles(platform, tree).filter((file) => iconName(file) === name)) {
    for (const { label, raster } of rendersOf(platform, tree, file)) {
      if (sizes.has(raster.size)) {
        throw new Error(`${label}: a second image at ${raster.size} px`);
      }
      sizes.set(raster.size, raster);
    }
  }
  if (sizes.size === 0) {
    throw new Error(`no ${name} in ${path.join(platform, tree)}`);
  }
  return sizes;
}

const colourName = (frame: number, notification = false) =>
  trayIconFileName(frame, trayIconSuffix('', false, notification));

/** Every monochrome suffix the controller can ask for on a platform. */
const monochromeSuffixes = (platform: string, notification: boolean) => [
  ...new Set(
    [true, false, undefined].map((light) => trayIconSuffix(platform, true, notification, light)),
  ),
];

const hex = ([r, g, b]: number[]) =>
  '#' + [r, g, b].map((c) => c.toString(16).padStart(2, '0').toUpperCase()).join('');

function coloursOf(raster: Raster): string[] {
  const found = new Set<string>();
  for (let y = 0; y < raster.size; y++) {
    for (let x = 0; x < raster.size; x++) {
      const pixel = raster.rgba(x, y);
      if (pixel[3] > 0) {
        found.add(hex(pixel));
      }
    }
  }
  return [...found].sort();
}

/** How opaque each pixel is, row by row. */
const alphas = (raster: Raster) =>
  Array.from({ length: raster.size }, (_, y) =>
    Array.from({ length: raster.size }, (_, x) => raster.rgba(x, y)[3]),
  );

const silhouette = (raster: Raster) =>
  alphas(raster)
    .map((row) => row.map((alpha) => alpha.toString(16).padStart(2, '0')).join(''))
    .join('\n');

const count = (mask: Mask) => mask.flat().filter(Boolean).length;
const and = (a: Mask, b: Mask) => a.map((row, y) => row.map((on, x) => on && b[y][x]));
const minus = (a: Mask, b: Mask) => a.map((row, y) => row.map((on, x) => on && !b[y][x]));
const subset = (a: Mask, b: Mask) => count(minus(a, b)) === 0;
const regionMask = (size: number, region: Array<[number, number]>) => {
  const mask: Mask = Array.from({ length: size }, () => Array<boolean>(size).fill(false));
  for (const [x, y] of region) {
    mask[y][x] = true;
  }
  return mask;
};

/** Each size of the coloured frames, the drawing every other variant repeats. */
function frameSizes(platform: string) {
  const frames = FRAMES.map((frame) => sizesOf(platform, '', colourName(frame)));
  return [...frames[0].keys()].map((size) => ({
    label: `${platform} at ${size} px`,
    size,
    frames: frames.map((sizes) => sizes.get(size)!),
  }));
}

describe('the tray icon animation', () => {
  it('passes through the securing frame on its way from unsecured to secured', () => {
    // The tray steps one frame at a time towards its target, so connecting
    // shows the fill rising to the blocked state before the tunnel is up, and
    // disconnecting drains it the same way back.
    expect(UNSECURED).toBe(0);
    expect(SECURING).toBeGreaterThan(UNSECURED);
    expect(SECURED).toBeGreaterThan(SECURING);
    expect(SECURED).toBe(TRAY_ICON_FRAME_COUNT - 1);
  });

  it('names its frames from one, the way the asset trees do', () => {
    expect(trayIconFileName(0, '')).toBe('tray-1');
    expect(trayIconFileName(TRAY_ICON_FRAME_COUNT - 1, 'Template')).toBe(
      `tray-${TRAY_ICON_FRAME_COUNT}Template`,
    );
  });
});

/**
 * The square corners of an image: blocks of two by two pixels where three are
 * fully on one side of an edge and the fourth fully on the other. A diagonal or
 * a curve drawn with whole pixels is a staircase of them.
 */
function squareCorners(raster: Raster): number {
  let corners = 0;
  for (let y = 0; y + 1 < raster.size; y++) {
    for (let x = 0; x + 1 < raster.size; x++) {
      const block = [
        raster.rgba(x, y)[3],
        raster.rgba(x + 1, y)[3],
        raster.rgba(x, y + 1)[3],
        raster.rgba(x + 1, y + 1)[3],
      ];
      const full = block.filter((alpha) => alpha === 0xff).length;
      const empty = block.filter((alpha) => alpha === 0).length;
      if ((full === 3 && empty === 1) || (full === 1 && empty === 3)) {
        corners += 1;
      }
    }
  }
  return corners;
}

describe('the tray icon pixels', () => {
  // A tray shows the icon at its exact size, where every edge of the W crosses
  // pixels. Drawn with whole pixels only, its diagonals and curves turn into
  // staircases. Each edge pixel carries the share of it the mark covers, the
  // way Windows draws its own glyphs, and the W has no square corner, so a
  // smooth drawing of it has none either. The plain unsecured and
  // secured frames are the W alone: the fill line of the frames in between
  // meets the outline at a corner on purpose.
  it('draw every diagonal and curve of the W smooth, at every size on every platform', () => {
    const plain = new RegExp(
      `^(${trayIconFileName(UNSECURED, '')}|${trayIconFileName(SECURED, '')})(Template|_white|_black)?$`,
    );
    const failures: string[] = [];
    let images = 0;
    for (const platform of PLATFORMS) {
      for (const tree of TREES) {
        for (const file of iconFiles(platform, tree).filter((file) => plain.test(iconName(file)))) {
          for (const { label, raster } of rendersOf(platform, tree, file)) {
            images += 1;
            const corners = squareCorners(raster);
            if (corners > 0) {
              failures.push(`${label}: ${corners} square corners`);
            }
          }
        }
      }
    }

    expect(images).toBeGreaterThan(0);
    expect(failures.length, failures.slice(0, 12).join('\n')).toBe(0);
  }, 300_000);

  it('paint each frame in the single colour of its tunnel state, and the dot in its own', () => {
    // One colour per state: two tones of one hue merge into a smudge once
    // reduced. The fill drains back through the securing colour, and only the
    // last frame wears the secured one.
    const stateColour = (frame: number) =>
      frame === UNSECURED
        ? STATE_COLOURS.unsecured
        : frame === SECURED
          ? STATE_COLOURS.secured
          : STATE_COLOURS.securing;

    for (const platform of PLATFORMS) {
      for (const frame of FRAMES) {
        for (const notification of [false, true]) {
          const name = colourName(frame, notification);
          const expected = notification
            ? [stateColour(frame), NOTIFICATION_DOT]
            : [stateColour(frame)];
          for (const [size, raster] of sizesOf(platform, '', name)) {
            expect(coloursOf(raster), `${platform}/${name} at ${size} px`).toEqual(expected.sort());
          }
        }
      }
    }
  }, 120_000);

  it('paint the monochrome variants in one flat tint, the dot included', () => {
    // macOS tints a Template image itself; Windows and Linux draw black on a
    // light taskbar and white on a dark one.
    const tintOf = (suffix: string) => (suffix.includes('_white') ? '#FFFFFF' : '#000000');
    for (const platform of PLATFORMS) {
      for (const frame of FRAMES) {
        for (const notification of [false, true]) {
          for (const suffix of monochromeSuffixes(platform, notification)) {
            const name = trayIconFileName(frame, suffix);
            for (const [size, raster] of sizesOf(platform, '', name)) {
              expect(coloursOf(raster), `${platform}/${name} at ${size} px`).toEqual([
                tintOf(suffix),
              ]);
            }
          }
        }
      }
    }
  }, 120_000);

  it('draw the same silhouette in every colour variant and in both trees', () => {
    // The shape carries the state, so a user who turns the monochromatic icon
    // on, or runs the beta, reads exactly the drawing the tests below check.
    for (const platform of PLATFORMS) {
      for (const frame of FRAMES) {
        for (const notification of [false, true]) {
          const drawing = sizesOf(platform, '', colourName(frame, notification));
          const variants = [
            ...TREES.map((tree) => ({ tree, name: colourName(frame, notification) })),
            ...monochromeSuffixes(platform, notification).flatMap((suffix) =>
              TREES.map((tree) => ({ tree, name: trayIconFileName(frame, suffix) })),
            ),
          ];
          for (const { tree, name } of variants) {
            const sizes = sizesOf(platform, tree, name);
            const label = path.join(platform, tree, name);
            expect([...sizes.keys()].sort(), label).toEqual([...drawing.keys()].sort());
            for (const [size, raster] of sizes) {
              expect(silhouette(raster), `${label} at ${size} px`).toBe(
                silhouette(drawing.get(size)!),
              );
            }
          }
        }
      }
    }
  }, 300_000);
});

describe('the tray mark at every size', () => {
  // The three states are told apart by where the W is filled, which is what
  // reads at a glance, and what survives in monochrome. Each check reads the
  // drawing back from the pixels, size by size, rather than from points of the
  // design that may land on either side of a pixel edge.
  it('closes its outline into a single line around one inside', () => {
    for (const platform of PLATFORMS) {
      for (const { label, frames } of frameSizes(platform)) {
        const outline = covered(frames[UNSECURED]);
        expect(regions(outline, 8).length, label).toBe(1);
        expect(regions(enclosed(outline), 4).length, label).toBe(1);
      }
    }
  });

  it('only ever adds to what the previous frame painted', () => {
    for (const platform of PLATFORMS) {
      for (const { label, frames } of frameSizes(platform)) {
        for (let frame = 1; frame < frames.length; frame++) {
          const before = alphas(frames[frame - 1]);
          const after = alphas(frames[frame]);
          expect(
            before.some((row, y) => row.some((alpha, x) => alpha > after[y][x])),
            `${label}, frame ${frame + 1}`,
          ).toBe(false);
        }
      }
    }
  });

  it('fills the base level to the notch and leaves both ears empty while securing', () => {
    for (const platform of PLATFORMS) {
      for (const { label, size, frames } of frameSizes(platform)) {
        const inside = enclosed(covered(frames[UNSECURED]));
        const filled = and(inside, covered(frames[SECURING]));
        const rowsFilled = inside.map((row, y) => row.some((on, x) => on && filled[y][x]));
        const rowsEmpty = inside.map((row, y) => row.some((on, x) => on && !filled[y][x]));
        const lowestEmpty = rowsEmpty.lastIndexOf(true);
        const highestFilled = rowsFilled.indexOf(true);

        expect(highestFilled, `${label}: no fill`).toBeGreaterThanOrEqual(0);
        // A level: every row of the inside is either full or empty, the full
        // ones under the empty ones.
        expect(
          rowsFilled.some((on, y) => on && rowsEmpty[y]),
          `${label}: a row half filled`,
        ).toBe(false);
        expect(lowestEmpty, label).toBeLessThan(highestFilled);
        const ears = regions(minus(inside, filled), 4);
        expect(ears.length, `${label}: ears`).toBe(2);
        for (const ear of ears) {
          expect(ear.length, `${label}: ear`).toBeGreaterThanOrEqual(Math.ceil(size / 8));
        }
      }
    }
  });

  it('fills both ears when secured, with a vein cut through each so they still read', () => {
    for (const platform of PLATFORMS) {
      for (const { label, size, frames } of frameSizes(platform)) {
        const inside = enclosed(covered(frames[UNSECURED]));
        const base = and(inside, covered(frames[SECURING]));
        const secured = covered(frames[SECURED]);

        expect(subset(base, secured), `${label}: base`).toBe(true);
        for (const ear of regions(minus(inside, base), 4)) {
          const earMask = regionMask(size, ear);
          const vein = count(minus(earMask, secured));
          expect(vein, `${label}: no vein`).toBeGreaterThan(0);
          expect(vein, `${label}: an ear left empty`).toBeLessThanOrEqual(ear.length / 2);
        }
      }
    }
  });
});

describe('the Windows tray icon', () => {
  it('holds a full-colour image at every small icon size from 100 to 500 %', () => {
    for (const tree of TREES) {
      const icons = iconFiles('win32', tree);
      expect(icons.length, `win32/${tree}`).toBeGreaterThan(0);
      for (const name of icons) {
        const sizes = new Set(
          icoImages(fs.readFileSync(path.join(ASSETS_DIR, 'win32', tree, name)))
            .filter((image) => image.bitsPerPixel === 32)
            .map((image) => image.size),
        );
        expect(
          WINDOWS_SMALL_ICON_SIZES.filter((size) => !sizes.has(size)),
          `win32/${tree}/${name}`,
        ).toEqual([]);
      }
    }
  }, 120_000);
});

describe('the monochrome tray icon', () => {
  it('fills a little more at every frame of the animation', () => {
    for (const tree of TREES) {
      const painted = FRAMES.map((frame) =>
        coverage(
          fs.readFileSync(
            path.join(ASSETS_DIR, 'darwin', tree, `${trayIconFileName(frame, 'Template')}@2x.png`),
          ),
        ),
      );
      for (let frame = 1; frame < painted.length; frame++) {
        expect(painted[frame], `${tree} frame ${frame + 1}`).toBeGreaterThan(painted[frame - 1]);
      }
    }
  });
});

describe('the tray notification dot', () => {
  it('stands apart from the W at every size, in every frame', () => {
    // A transparent ring keeps the dot off the W, which matters in monochrome
    // where both are the same tint.
    for (const platform of PLATFORMS) {
      for (const frame of FRAMES) {
        const plain = sizesOf(platform, '', colourName(frame));
        const dotted = sizesOf(platform, '', colourName(frame, true));
        // The dot is drawn inside the icon, so a notification never changes
        // its size and the neighbouring tray icons never shift.
        expect([...dotted.keys()].sort(), `${platform}/${colourName(frame, true)}`).toEqual(
          [...plain.keys()].sort(),
        );
        for (const [size, raster] of dotted) {
          const label = `${platform}/${colourName(frame, true)} at ${size} px`;
          const parts = regions(covered(raster), 8);
          expect(parts.length, label).toBe(2);
          const [w, dot] = parts;
          const xs = dot.map(([x]) => x);
          const ys = dot.map(([, y]) => y);
          expect(
            Math.max(...xs) - Math.min(...xs) + 1,
            `${label}: dot width`,
          ).toBeGreaterThanOrEqual(4);
          expect(
            Math.max(...ys) - Math.min(...ys) + 1,
            `${label}: dot height`,
          ).toBeGreaterThanOrEqual(4);
          // The ring around the dot must not swallow the mark.
          expect(w.length, label).toBeGreaterThan(count(covered(plain.get(size)!)) * 0.6);
        }
      }
    }
  }, 120_000);

  it('keeps the plain W in one piece', () => {
    for (const platform of PLATFORMS) {
      for (const frame of FRAMES) {
        for (const [size, raster] of sizesOf(platform, '', colourName(frame))) {
          expect(
            regions(covered(raster), 8).length,
            `${platform}/${colourName(frame)} at ${size} px`,
          ).toBe(1);
        }
      }
    }
  });
});
