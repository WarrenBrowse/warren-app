import fs from 'fs';
import path from 'path';
import { describe, expect, it } from 'vitest';

import {
  TRAY_ICON_FRAME_COUNT,
  trayIconFileName,
  trayIconTargetFrame,
} from '../../src/main/tray-icon-controller';
import { alphaChannel, coverage, dominantColours, pngSize } from './png-pixels';

const ASSETS_DIR = path.resolve(__dirname, '../../assets/images/menubar-icons');
const TREES = ['', 'beta'];

const read = (platform: string, name: string, tree = '') =>
  fs.readFileSync(path.join(ASSETS_DIR, platform, tree, name));

describe('the tray icon animation', () => {
  it('passes through the securing frame on its way from unsecured to secured', () => {
    // The tray steps one frame at a time towards its target, so connecting
    // shows the fill rising to the blocked state before the tunnel is up, and
    // disconnecting drains it the same way back.
    const unsecured = trayIconTargetFrame('unsecured');
    const securing = trayIconTargetFrame('securing');
    const secured = trayIconTargetFrame('secured');

    expect(unsecured).toBe(0);
    expect(securing).toBeGreaterThan(unsecured);
    expect(secured).toBeGreaterThan(securing);
    expect(secured).toBe(TRAY_ICON_FRAME_COUNT - 1);
  });

  it('names its frames from one, the way the asset trees do', () => {
    expect(trayIconFileName(0, '')).toBe('tray-1');
    expect(trayIconFileName(TRAY_ICON_FRAME_COUNT - 1, 'Template')).toBe(
      `tray-${TRAY_ICON_FRAME_COUNT}Template`,
    );
  });
});

describe('the monochrome tray icon', () => {
  // A template image loses its colour, so the state has to live in the shape:
  // the inside of the W fills as the tunnel comes up.
  const templates = (tree: string) =>
    Array.from({ length: TRAY_ICON_FRAME_COUNT }, (_, frame) =>
      coverage(read('darwin', `${trayIconFileName(frame, 'Template')}@2x.png`, tree)),
    );

  it('fills a little more at every frame of the animation', () => {
    for (const tree of TREES) {
      const painted = templates(tree);
      for (let frame = 1; frame < painted.length; frame++) {
        expect(painted[frame], `${tree} frame ${frame + 1}`).toBeGreaterThan(painted[frame - 1]);
      }
    }
  });
});

describe('the tray mark at menu bar size', () => {
  // Points of the mark on its 24-unit grid (scripts/menubar-icon-frames.py).
  // The base sits under the notch between the ears; each ear point lies
  // between the outline and the vein; each vein point is the middle of the
  // vein cut into that ear.
  const BASE = [12.0, 17.5];
  const EARS = [
    [5.8, 9.0],
    [18.3, 7.5],
  ];
  const VEINS = [
    [7.54, 8.04],
    [16.4, 8.1],
  ];

  const opacityAt = (name: string, [x, y]: number[]) => {
    const { width, alpha } = alphaChannel(read('darwin', name));
    const scale = width / 24;
    return alpha(Math.floor(x * scale), Math.floor(y * scale));
  };

  it('draws the outline in whole pixels at 22 px, never in a grey blur', () => {
    const { width, height, alpha } = alphaChannel(read('darwin', 'tray-1Template.png'));
    let opaque = 0;
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        if (alpha(x, y) === 0xff) {
          opaque += 1;
        }
      }
    }

    expect(width).toBe(22);
    expect(opaque).toBeGreaterThan(30);
  });

  it('paints every frame in the single colour of its tunnel state', () => {
    // One colour per state: an outline and a fill of two tones of one hue
    // merged into a smudge once reduced. The fill rising drains back through
    // the securing colour, and only the last frame wears the secured one.
    const colourOf = (frame: number) =>
      frame === trayIconTargetFrame('unsecured')
        ? '#E9503A'
        : frame === trayIconTargetFrame('secured')
          ? '#62BE48'
          : '#F09A2A';

    const DOT = '#FF4F86';
    const channels = (colour: string) =>
      [1, 3, 5].map((offset) => parseInt(colour.slice(offset, offset + 2), 16));
    // Where the fill meets the outline drawn over it, a pixel can round one
    // unit off the colour both are drawn in.
    const near = (a: string, b: string) =>
      channels(a).every((value, i) => Math.abs(value - channels(b)[i]) <= 3);
    const paintedIn = (name: string, palette: string[]) =>
      [
        ...new Set(
          [...dominantColours(read('darwin', name), 0, false)].map(
            (colour) => palette.find((known) => near(known, colour)) ?? colour,
          ),
        ),
      ].sort();

    for (let frame = 0; frame < TRAY_ICON_FRAME_COUNT; frame++) {
      const name = trayIconFileName(frame, '');
      const palette = [colourOf(frame), DOT];
      expect(paintedIn(`${name}@2x.png`, palette), name).toEqual([colourOf(frame)]);
      expect(paintedIn(`${name}_notification@2x.png`, palette), `${name}_notification`).toEqual(
        [...palette].sort(),
      );
    }
  });

  // The three states are told apart by where the W is filled, which is what
  // reads at a glance, rather than by how much ink each frame carries.
  it('leaves the whole W empty while unsecured', () => {
    const name = `${trayIconFileName(trayIconTargetFrame('unsecured'), 'Template')}@2x.png`;

    for (const point of [BASE, ...EARS]) {
      expect(opacityAt(name, point), `${point}`).toBe(0);
    }
  });

  it('fills the base and leaves both ears empty while securing', () => {
    const name = `${trayIconFileName(trayIconTargetFrame('securing'), 'Template')}@2x.png`;

    expect(opacityAt(name, BASE), 'base').toBe(0xff);
    for (const ear of EARS) {
      expect(opacityAt(name, ear), `ear at ${ear}`).toBe(0);
    }
  });

  it('cuts a vein through each filled ear when secured, so the ears still read', () => {
    const name = `${trayIconFileName(trayIconTargetFrame('secured'), 'Template')}@2x.png`;

    for (const point of [BASE, ...EARS]) {
      expect(opacityAt(name, point), `${point}`).toBe(0xff);
    }
    for (const vein of VEINS) {
      expect(opacityAt(name, vein), `vein at ${vein}`).toBeLessThan(0x40);
    }
  });
});

describe('the Windows tray icon', () => {
  // Electron hands the tray LoadImage(path, SM_CXSMICON) (Tray::SetImage in
  // shell/browser/api/electron_api_tray.cc), and the small icon size follows
  // the display scale. An .ico without that exact size is stretched by Windows
  // from its nearest entry, which smears the mark into a blur at 125 and 150 %.
  const DISPLAY_SCALES = [100, 125, 150, 175, 200, 225, 250, 300, 350];
  const SMALL_ICON_SIZES = DISPLAY_SCALES.map((scale) => Math.round((16 * scale) / 100));

  /** The sizes an .ico holds at full colour depth, from its directory. */
  const trueColourSizes = (buf: Buffer) => {
    const sizes = new Set<number>();
    for (let entry = 0; entry < buf.readUInt16LE(4); entry++) {
      const at = 6 + 16 * entry;
      if (buf.readUInt16LE(at + 6) === 32) {
        sizes.add(buf[at] || 256);
      }
    }
    return sizes;
  };

  it('holds a full-colour image at every size a display scale asks for', () => {
    for (const tree of TREES) {
      const dir = path.join(ASSETS_DIR, 'win32', tree);
      const icons = fs.readdirSync(dir).filter((name) => name.endsWith('.ico'));
      expect(icons.length, `win32/${tree}`).toBeGreaterThan(0);
      for (const name of icons) {
        const sizes = trueColourSizes(read('win32', name, tree));
        expect(
          SMALL_ICON_SIZES.filter((size) => !sizes.has(size)),
          `win32/${tree}/${name}`,
        ).toEqual([]);
      }
    }
  });
});

describe('the tray notification dot', () => {
  it('sits inside the icon instead of widening it', () => {
    // The dot lives between the ears, so the menu bar item keeps its width and
    // the neighbouring icons do not shift when a notification comes in.
    const pairs = [
      ['darwin', 'tray-1.png', 'tray-1_notification.png'],
      ['darwin', 'tray-1@2x.png', 'tray-1_notification@2x.png'],
      ['darwin', 'tray-1Template.png', 'tray-1_notificationTemplate.png'],
      ['darwin', 'tray-1Template@2x.png', 'tray-1_notificationTemplate@2x.png'],
      ['linux', 'tray-1.png', 'tray-1_notification.png'],
      ['linux', 'tray-1_white.png', 'tray-1_white_notification.png'],
    ];
    for (const tree of TREES) {
      for (const [platform, plain, dotted] of pairs) {
        expect(pngSize(read(platform, dotted, tree)), `${platform}/${tree}/${dotted}`).toEqual(
          pngSize(read(platform, plain, tree)),
        );
      }
    }
  });

  it('paints the icon, and not only the dot, in every notification variant', () => {
    // Guards the knockout ring around the dot: a mask that swallowed the mark
    // would leave a lone dot in the menu bar.
    for (const frame of [0, TRAY_ICON_FRAME_COUNT - 1]) {
      const name = trayIconFileName(frame, '');
      const plain = coverage(read('darwin', `${name}@2x.png`));
      const dotted = coverage(read('darwin', `${name}_notification@2x.png`));
      expect(dotted, name).toBeGreaterThan(plain * 0.6);
    }
  });
});
