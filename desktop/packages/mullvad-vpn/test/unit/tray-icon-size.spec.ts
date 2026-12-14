import fs from 'fs';
import path from 'path';
import { describe, expect, it } from 'vitest';

import {
  icoImage,
  trayIconPixelSize,
  trayImage,
  unpremultiplied,
} from '../../src/main/tray-icon-size';
import { pngRaster } from './tray-rasters';

const ASSETS_DIR = path.resolve(__dirname, '../../assets/images/menubar-icons');

describe('the size the tray icon is handed', () => {
  it('is the small icon size of the display scale on Windows, 16 px per 96 dpi', () => {
    // MulDiv(16, dpi, 96), what Windows sizes the notification area slots at.
    const sizes = [1, 1.25, 1.5, 1.75, 2, 2.25, 2.5, 3, 3.5, 4, 4.5, 5].map((scale) =>
      trayIconPixelSize('win32', scale),
    );
    expect(sizes).toEqual([16, 20, 24, 28, 32, 36, 40, 48, 56, 64, 72, 80]);
  });

  it('follows a custom Windows scale to the pixel', () => {
    // 110 % is 106 dpi, and MulDiv rounds 17.67 to 18.
    expect(trayIconPixelSize('win32', 106 / 96)).toBe(18);
    expect(trayIconPixelSize('win32', 115 / 96)).toBe(19);
  });

  it('is 16 px per whole scale step under GNOME and the shells built on it', () => {
    // The AppIndicator extension loads the icon at PANEL_ICON_SIZE (16) times
    // ceil(scale): fractional scales are drawn at the next whole one and then
    // reduced by the compositor.
    for (const desktop of ['GNOME', 'ubuntu:GNOME', 'Unity', 'Pantheon', 'Budgie:GNOME']) {
      expect(
        [1, 1.25, 2, 3].map((scale) => trayIconPixelSize('linux', scale, desktop)),
        desktop,
      ).toEqual([16, 32, 32, 48]);
    }
  });

  it('is 22 px per scale step on Plasma and the other Linux panels', () => {
    // Plasma's system tray draws its icons at smallMedium (22) unless told to
    // scale them to the panel.
    for (const desktop of ['KDE', 'XFCE', 'X-Cinnamon', '']) {
      expect(
        [1, 1.25, 1.5, 2, 3].map((scale) => trayIconPixelSize('linux', scale, desktop)),
        desktop,
      ).toEqual([22, 28, 33, 44, 66]);
    }
  });

  it('stays within the sizes the icons are drawn at', () => {
    expect(trayIconPixelSize('win32', 0.75)).toBe(16);
    expect(trayIconPixelSize('win32', 6)).toBe(80);
    expect(trayIconPixelSize('linux', 4, 'KDE')).toBe(80);
  });
});

describe('an image of a tray .ico', () => {
  const ico = fs.readFileSync(path.join(ASSETS_DIR, 'win32', 'tray-14_notification.ico'));

  it('is the PNG drawn for exactly the size asked', () => {
    for (const size of [16, 20, 33, 80]) {
      const png = icoImage(ico, size);
      expect(png, `${size} px`).toBeDefined();
      expect(pngRaster(png!).size).toBe(size);
    }
  });

  it('is missing for a size the icon was not drawn at', () => {
    expect(icoImage(ico, 81)).toBeUndefined();
    expect(icoImage(ico, 15)).toBeUndefined();
  });
});

// Electron keeps an image with each colour multiplied by the pixel's opacity,
// and makes a Windows tray icon by copying those colours into an icon Windows
// reads as plain colour and multiplies again. On a real taskbar a pixel drawn
// half covered showed its colour times 0.48 twice over the panel: a dark
// fringe on every soft edge of the icon.
describe('the image the tray is handed', () => {
  const premultiply = ([b, g, r, a]: number[]) => [
    ...[b, g, r].map((channel) => Math.round((channel * a) / 255)),
    a,
  ];
  const drawn = [
    [72, 190, 98, 255],
    [72, 190, 98, 122],
    [72, 190, 98, 3],
    [0, 0, 0, 0],
  ];

  it('has its colours divided back by their opacity, so Windows multiplies them once', () => {
    const straight = [...unpremultiplied(Buffer.from(drawn.flatMap(premultiply)))];

    expect(straight.slice(0, 4)).toEqual(drawn[0]);
    expect(straight[7]).toBe(122);
    expect(straight[11]).toBe(3);
    expect(straight.slice(12)).toEqual([0, 0, 0, 0]);
    // What the taskbar shows of each soft pixel, its colour times its opacity,
    // lands within half a level of the drawing.
    for (const pixel of [1, 2]) {
      for (let channel = 0; channel < 3; channel++) {
        const alpha = drawn[pixel][3] / 255;
        expect(
          Math.abs(straight[pixel * 4 + channel] * alpha - drawn[pixel][channel] * alpha),
          `pixel ${pixel}, channel ${channel}`,
        ).toBeLessThanOrEqual(0.5);
      }
    }
  });

  function maker() {
    const calls: string[] = [];
    const bitmap = Buffer.from(drawn.flatMap(premultiply));
    return {
      calls,
      createFromBuffer: (buffer: Buffer) => {
        calls.push(`png of ${buffer.length} bytes`);
        return { name: 'from png', toBitmap: () => bitmap };
      },
      createFromBitmap: (buffer: Buffer, options: { width: number; height: number }) => {
        calls.push(`bitmap ${[...buffer].join(',')} at ${options.width}x${options.height}`);
        return { name: 'from bitmap', toBitmap: () => buffer };
      },
    };
  }

  it('is built on Windows from the bitmap with its colours divided back', () => {
    const images = maker();

    const image = trayImage(images, 'win32', Buffer.alloc(7), 2);

    expect(image.name).toBe('from bitmap');
    expect(images.calls).toEqual([
      'png of 7 bytes',
      `bitmap ${[...unpremultiplied(Buffer.from(drawn.flatMap(premultiply)))].join(',')} at 2x2`,
    ]);
  });

  it('is the PNG itself on Linux, where Chromium hands the panel plain colours', () => {
    // StatusIconLinuxDbus sends a PNG or the pixels read back by
    // SkBitmap::getColor, both divided back by their opacity.
    const images = maker();

    const image = trayImage(images, 'linux', Buffer.alloc(7), 2);

    expect(image.name).toBe('from png');
    expect(images.calls).toEqual(['png of 7 bytes']);
  });
});
