import { rgbaChannel } from './png-pixels';

// The tray icons as grids of pixels, whichever container holds them: a PNG of
// the macOS and Linux trees, or one image of a Windows .ico.

export interface Raster {
  size: number;
  rgba: (x: number, y: number) => [number, number, number, number];
}

export function pngRaster(buf: Buffer): Raster {
  const { width, height, rgba } = rgbaChannel(buf);
  if (width !== height) {
    throw new Error(`a tray icon is square, this one is ${width}x${height}`);
  }
  return { size: width, rgba };
}

export interface IcoImage {
  size: number;
  bitsPerPixel: number;
  png: boolean;
  /** Decoded for the full-colour images only, the ones Windows prefers. */
  raster?: Raster;
}

/** The images of an .ico, from its directory. */
export function icoImages(buf: Buffer): IcoImage[] {
  const images: IcoImage[] = [];
  for (let entry = 0; entry < buf.readUInt16LE(4); entry++) {
    const at = 6 + 16 * entry;
    const size = buf[at] || 256;
    const bitsPerPixel = buf.readUInt16LE(at + 6);
    const data = buf.subarray(
      buf.readUInt32LE(at + 12),
      buf.readUInt32LE(at + 12) + buf.readUInt32LE(at + 8),
    );
    const png = data.readUInt32BE(0) === 0x89504e47;
    let raster: Raster | undefined;
    if (bitsPerPixel === 32) {
      raster = png ? pngRaster(data) : bmpRaster(data, size);
    }
    images.push({ size, bitsPerPixel, png, raster });
  }
  return images;
}

// A 32-bit icon bitmap: a BITMAPINFOHEADER, then BGRA rows bottom-up.
function bmpRaster(data: Buffer, size: number): Raster {
  const pixels = data.readUInt32LE(0);
  return {
    size,
    rgba: (x, y) => {
      const at = pixels + ((size - 1 - y) * size + x) * 4;
      return [data[at + 2], data[at + 1], data[at], data[at + 3]];
    },
  };
}

export type Mask = boolean[][];

export function maskOf(
  raster: Raster,
  test: (rgba: [number, number, number, number]) => boolean,
): Mask {
  return Array.from({ length: raster.size }, (_, y) =>
    Array.from({ length: raster.size }, (_, x) => test(raster.rgba(x, y))),
  );
}

/**
 * The pixels the mark covers at least half of. Its edges are drawn as the share
 * of each pixel they cover, so this is where a test reads the shape.
 */
export const covered = (raster: Raster) => maskOf(raster, (p) => p[3] >= 0x80);
export const painted = (raster: Raster) => maskOf(raster, (p) => p[3] > 0);

/** Connected regions of a mask, by 4- or 8-neighbourhood, largest first. */
export function regions(mask: Mask, neighbourhood: 4 | 8): Array<Array<[number, number]>> {
  const size = mask.length;
  const seen = mask.map((row) => row.map(() => false));
  const steps =
    neighbourhood === 4
      ? [
          [1, 0],
          [-1, 0],
          [0, 1],
          [0, -1],
        ]
      : [
          [1, 0],
          [-1, 0],
          [0, 1],
          [0, -1],
          [1, 1],
          [1, -1],
          [-1, 1],
          [-1, -1],
        ];
  const found: Array<Array<[number, number]>> = [];
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if (!mask[y][x] || seen[y][x]) {
        continue;
      }
      const region: Array<[number, number]> = [];
      const stack: Array<[number, number]> = [[x, y]];
      seen[y][x] = true;
      while (stack.length > 0) {
        const [cx, cy] = stack.pop()!;
        region.push([cx, cy]);
        for (const [dx, dy] of steps) {
          const nx = cx + dx;
          const ny = cy + dy;
          if (nx >= 0 && ny >= 0 && nx < size && ny < size && mask[ny][nx] && !seen[ny][nx]) {
            seen[ny][nx] = true;
            stack.push([nx, ny]);
          }
        }
      }
      found.push(region);
    }
  }
  return found.sort((a, b) => b.length - a.length);
}

/**
 * The inside of a closed outline: the transparent pixels that no path through
 * transparent pixels, stepping sideways or up and down, joins to the border.
 */
export function enclosed(outline: Mask): Mask {
  const size = outline.length;
  const inside = outline.map((row) => row.map((on) => !on));
  for (const region of regions(inside, 4)) {
    if (region.some(([x, y]) => x === 0 || y === 0 || x === size - 1 || y === size - 1)) {
      for (const [x, y] of region) {
        inside[y][x] = false;
      }
    }
  }
  return inside;
}
