// Puts tray icons in the notification area through Electron itself, the way
// the app does on Windows: the image an .ico holds for the size the taskbar
// draws at, picked by the app's own src/main/tray-icon-size.ts (built to
// CommonJS by the workflow), and picked again whenever the display scale
// changes. Each time it hands the tray new images it writes their size to a
// file, which is how tray-icon-rendering.ps1 knows the taskbar has them.
const { app, nativeImage, screen, Tray } = require('electron');
const fs = require('fs');
const path = require('path');

const { icoImage, trayIconPixelSize } = require(process.env.TRAY_ICON_SIZE_MODULE);

const icons = process.env.TRAY_ICONS.split(';');
const shownFile = process.env.TRAY_SHOWN_FILE;
const trays = [];
let shown;

function show() {
  const size = trayIconPixelSize('win32', screen.getPrimaryDisplay().scaleFactor);
  if (size === shown) {
    return;
  }
  icons.forEach((icon, index) => {
    trays[index].setImage(nativeImage.createFromBuffer(icoImage(fs.readFileSync(icon), size)));
  });
  shown = size;
  fs.writeFileSync(shownFile, String(size));
}

void app.whenReady().then(() => {
  for (const icon of icons) {
    const tray = new Tray(nativeImage.createEmpty());
    tray.setToolTip(path.basename(icon));
    trays.push(tray);
  }
  show();
  screen.on('display-metrics-changed', show);
});
