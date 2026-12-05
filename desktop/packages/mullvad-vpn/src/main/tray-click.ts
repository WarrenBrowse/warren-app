export interface TrayClickEvent {
  metaKey?: boolean;
}

export interface TrayClickSource {
  on(event: 'click', listener: (event: TrayClickEvent) => void): unknown;
  on(event: 'right-click', listener: () => void): unknown;
}

export interface TrayWindow {
  show(): void;
  hide(): void;
  toggle(): void;
  updatePosition(): void;
}

export interface TrayClickOptions {
  platform: NodeJS.Platform;
  unpinnedWindow: boolean;
  // The tray's own context menu (connect, disconnect, quit).
  openContextMenu: () => void;
}

export function installTrayClickHandlers(
  tray: TrayClickSource,
  window: TrayWindow,
  options: TrayClickOptions,
) {
  switch (options.platform) {
    case 'win32':
      if (options.unpinnedWindow) {
        // This needs to be executed on click since if it is added to the tray icon it will be
        // displayed on left click as well.
        tray.on('right-click', options.openContextMenu);
        tray.on('click', () => window.show());
      } else {
        tray.on('right-click', options.openContextMenu);
        tray.on('click', () => window.toggle());
      }
      break;
    case 'darwin':
      tray.on('right-click', () => window.hide());
      tray.on('click', (event) => {
        if (event.metaKey) {
          setImmediate(() => window.updatePosition());
        } else {
          // Never through a menu popped up from the icon, even an empty one:
          // Electron opens it with the status item's performClick, after which
          // the space bar clicks the icon, so every space typed in a field hid
          // the window. The price is electron/electron#28776: another app's
          // open menu bar menu stays open when this icon is clicked.
          window.toggle();
        }
      });
      break;
    case 'linux':
      tray.on('click', () => window.show());
      break;
  }
}
