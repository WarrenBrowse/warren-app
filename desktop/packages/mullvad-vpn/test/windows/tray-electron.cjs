// Puts tray icons in the notification area through Electron itself, the way
// the app does on Windows: the image an .ico holds for the size the taskbar
// draws at, picked and made into a tray image by the app's own
// src/main/tray-icon-size.ts, and followed
// through display scale changes by the app's own src/main/tray-scale.ts (both
// built to CommonJS by the workflow). It writes the size it handed the tray
// to a file, then "<size> hide" and "<size> show" when the follower hides the
// icons a moment: the app does that through windows-utils, which this harness
// does not build, so tray-icon-rendering.ps1 makes the same calls.
const { app, nativeImage, screen, Tray } = require('electron');
const fs = require('fs');
const path = require('path');

const { icoImage, trayIconPixelSize, trayImage } = require(process.env.TRAY_ICON_SIZE_MODULE);
const { TrayScaleFollower } = require(process.env.TRAY_SCALE_MODULE);

const icons = process.env.TRAY_ICONS.split(';');
const shownFile = process.env.TRAY_SHOWN_FILE;
const trays = [];

function show(size) {
  icons.forEach((icon, index) => {
    trays[index].setImage(
      trayImage(nativeImage, 'win32', icoImage(fs.readFileSync(icon), size), size),
    );
  });
  fs.writeFileSync(shownFile, String(size));
}

void app.whenReady().then(() => {
  for (const icon of icons) {
    const tray = new Tray(nativeImage.createEmpty());
    tray.setToolTip(path.basename(icon));
    trays.push(tray);
  }
  const scale = new TrayScaleFollower({
    drawSize: () => trayIconPixelSize('win32', screen.getPrimaryDisplay().scaleFactor),
    reload: show,
    hideIcon: (hidden) => fs.writeFileSync(shownFile, `${scale.size} ${hidden ? 'hide' : 'show'}`),
  });
  show(scale.size);
  screen.on('display-metrics-changed', scale.displayMetricsChanged);
});
