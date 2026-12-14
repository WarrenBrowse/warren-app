import { nativeImage, screen } from 'electron';
import fs from 'fs';
import path from 'path';

import { nonProdAssetSegments } from '../shared/constants/product-env';
import { icoImage, trayIconPixelSize, trayImage } from './tray-icon-size';

/**
 * The size the tray draws its icon at, on the primary display, which holds the
 * notification area, or undefined on macOS, where the menu bar picks the
 * retina image itself.
 */
export function trayIconDrawSize(): number | undefined {
  if (process.platform === 'darwin') {
    return undefined;
  }
  return trayIconPixelSize(
    process.platform,
    screen.getPrimaryDisplay().scaleFactor,
    process.env.XDG_CURRENT_DESKTOP,
  );
}

// A non-prod build serves the whole menubar tree from a sibling directory whose
// coloured assets are drawn in another hue family, under file names identical
// to the prod ones, so the suffix matrix in tray-icon-controller.ts stays
// untouched. The directory name and the environment test are shared with every
// other non-prod asset tree (`nonProdAssetSegments`): staging is a non-prod
// install that has to be tellable from prod on the same machine, and there is
// no third palette.

export class TrayIcon {
  constructor(public fileName?: string) {}

  public get basePath() {
    const basePath = path.resolve(import.meta.dirname, 'assets/images/menubar-icons');

    return basePath;
  }

  // macOS picks the retina image off disk by name. Windows and Linux read an
  // .ico holding the icon drawn at every size from 16 to 80 px.
  public get extension() {
    const extension = process.platform === 'darwin' ? 'png' : 'ico';

    return extension;
  }

  public get environmentDirectory(): string | undefined {
    return nonProdAssetSegments[0];
  }

  public get filePath() {
    if (this.fileName) {
      const environmentDirectory = this.environmentDirectory;
      const filePath = path.join(
        this.basePath,
        process.platform,
        ...(environmentDirectory ? [environmentDirectory] : []),
        `${this.fileName}.${this.extension}`,
      );

      return filePath;
    }

    return null;
  }

  /**
   * The icon as the tray will show it. Given the size the tray draws at
   * (tray-icon-size.ts), an .ico yields the image drawn for that size alone, so
   * neither Windows nor a Linux panel has anything left to rescale.
   */
  public toNativeImage(size?: number) {
    if (this.filePath) {
      if (size !== undefined && this.extension === 'ico') {
        const image = icoImage(fs.readFileSync(this.filePath), size);
        if (image) {
          return trayImage(nativeImage, process.platform, image, size);
        }
      }
      return nativeImage.createFromPath(this.filePath);
    }

    return nativeImage.createEmpty();
  }
}
