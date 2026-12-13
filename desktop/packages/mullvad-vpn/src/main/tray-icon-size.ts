// The tray icon is drawn pixel by pixel at every size from 16 to 80 px
// (scripts/menubar-icon-frames.py), and each size is only sharp when the tray
// shows it at exactly that size. Windows and the Linux panels never ask for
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
