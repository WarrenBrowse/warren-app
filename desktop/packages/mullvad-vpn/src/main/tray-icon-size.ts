// The tray icon is drawn for every size from 16 to 80 px, its edges smoothed
// for that size (scripts/menubar-icon-frames.py), and each size only stays
// sharp when the tray shows it at exactly that size. Windows and the Linux panels never ask for
// one: Electron hands Windows LoadImage(SM_CXSMICON), which follows the scale
// the session signed in with and not the one the taskbar draws at after a
// change, and on Linux it passes a single bitmap that the panel rescales to
// its own size. So the app picks the size the tray will draw at, and hands it
// that image and no other.

const SMALLEST = 16;
const LARGEST = 80;

// GNOME's AppIndicator extension, and the shells that carry it, draw tray
// icons at PANEL_ICON_SIZE (16) times the whole scale factor. Plasma draws them
// at its smallMedium icon size (22) unless set to scale them to the panel; the
// other panels are assumed to do the same.
const GNOME_FAMILY = /gnome|unity|pantheon|budgie/i;
const GNOME_ICON_SIZE = 16;
const PANEL_ICON_SIZE = 22;

/** The size, in pixels, the tray draws its icon at on a display of `scaleFactor`. */
export function trayIconPixelSize(platform: string, scaleFactor: number, desktop = ''): number {
  // Scale factors arrive as dpi / 96 or as a setting in hundredths.
  const scale = Math.round(scaleFactor * 10000) / 10000;
  let size: number;
  if (platform === 'linux') {
    size = GNOME_FAMILY.test(desktop)
      ? GNOME_ICON_SIZE * Math.ceil(scale)
      : Math.round(PANEL_ICON_SIZE * scale);
  } else {
    // MulDiv(16, dpi, 96), the size of a notification area slot.
    const dpi = Math.round(96 * scale);
    size = Math.floor((16 * dpi + 48) / 96);
  }
  return Math.min(LARGEST, Math.max(SMALLEST, size));
}

/**
 * An image's pixels with each colour divided back by its opacity. Electron
 * keeps colours multiplied by the opacity of their pixel, and copies them as
 * they are into the icon it makes for the Windows tray, where Windows takes
 * them for plain colours and multiplies them again: every soft edge pixel of
 * the icon then shows darker than drawn. The channel order is left as it is.
 */
export function unpremultiplied(bitmap: Buffer): Buffer {
  const straight = Buffer.alloc(bitmap.length);
  for (let at = 0; at < bitmap.length; at += 4) {
    const alpha = bitmap[at + 3];
    if (alpha === 0) {
      continue;
    }
    for (let channel = 0; channel < 3; channel++) {
      straight[at + channel] = Math.min(0xff, Math.round((bitmap[at + channel] * 0xff) / alpha));
    }
    straight[at + 3] = alpha;
  }
  return straight;
}

interface Bitmapped {
  toBitmap(): Buffer;
}

/** The part of Electron's nativeImage the tray image is made with. */
export interface TrayImageMaker<Image extends Bitmapped> {
  createFromBuffer(buffer: Buffer): Image;
  createFromBitmap(buffer: Buffer, options: { width: number; height: number }): Image;
}

/**
 * The image to hand the tray for the PNG drawn at `size` px. On Windows it is
 * built from the decoded pixels with their colours divided back by their
 * opacity (`unpremultiplied`), which Electron stores and copies untouched.
 */
export function trayImage<Image extends Bitmapped>(
  images: TrayImageMaker<Image>,
  platform: string,
  png: Buffer,
  size: number,
): Image {
  const image = images.createFromBuffer(png);
  if (platform !== 'win32') {
    return image;
  }
  return images.createFromBitmap(unpremultiplied(image.toBitmap()), {
    width: size,
    height: size,
  });
}

/** The PNG an .ico holds for `size` px, or undefined when it was not drawn at that size. */
export function icoImage(ico: Buffer, size: number): Buffer | undefined {
  for (let entry = 0; entry < ico.readUInt16LE(4); entry++) {
    const at = 6 + 16 * entry;
    if ((ico[at] || 256) === size && ico.readUInt16LE(at + 6) === 32) {
      const offset = ico.readUInt32LE(at + 12);
      return ico.subarray(offset, offset + ico.readUInt32LE(at + 8));
    }
  }
  return undefined;
}
