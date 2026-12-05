import { EventEmitter } from 'events';
import { describe, expect, it, vi } from 'vitest';

import { installTrayClickHandlers, TrayClickEvent } from '../../src/main/tray-click';

class FakeTray extends EventEmitter {
  public readonly popUpContextMenu = vi.fn();

  public click(event: TrayClickEvent = {}) {
    this.emit('click', event);
  }
}

class FakeWindow {
  public visible = false;
  public readonly updatePosition = vi.fn();

  public show() {
    this.visible = true;
  }
  public hide() {
    this.visible = false;
  }
  public toggle() {
    this.visible = !this.visible;
  }
  public isVisible() {
    return this.visible;
  }
}

function install(platform: NodeJS.Platform, unpinnedWindow = false) {
  const tray = new FakeTray();
  const window = new FakeWindow();
  const openContextMenu = vi.fn();
  installTrayClickHandlers(tray, window, { platform, unpinnedWindow, openContextMenu });
  return { tray, window, openContextMenu };
}

describe('installTrayClickHandlers', () => {
  // A menu popped up from the icon, even an empty one, goes through the status
  // item's performClick on macOS, and that left the space bar bound to the
  // icon: every space typed in a text field then clicked it and hid the
  // window (beta 1.1.63, the problem report field).
  it.each([
    ['darwin', false],
    ['win32', false],
    ['win32', true],
    ['linux', false],
  ] as const)(
    'shows the hidden window on a %s icon click (unpinned: %s) without popping up a tray menu',
    (platform, unpinnedWindow) => {
      const { tray, window } = install(platform, unpinnedWindow);

      tray.click();

      expect(window.isVisible()).toBe(true);
      expect(tray.popUpContextMenu).not.toHaveBeenCalled();
    },
  );

  it('hides the visible window on a macOS icon click', () => {
    const { tray, window } = install('darwin');
    window.show();

    tray.click();

    expect(window.isVisible()).toBe(false);
  });

  it('only moves the window back under the icon on a macOS command-click', async () => {
    const { tray, window } = install('darwin');

    tray.click({ metaKey: true });
    await new Promise((resolve) => setImmediate(resolve));

    expect(window.updatePosition).toHaveBeenCalledTimes(1);
    expect(window.isVisible()).toBe(false);
  });

  it('opens the tray context menu on a Windows right-click', () => {
    const { tray, openContextMenu } = install('win32');

    tray.emit('right-click');

    expect(openContextMenu).toHaveBeenCalledTimes(1);
  });

  it('keeps an unpinned Windows window open on a second icon click', () => {
    const { tray, window } = install('win32', true);

    tray.click();
    tray.click();

    expect(window.isVisible()).toBe(true);
  });
});
