import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { TRAY_HIDDEN_MS, TRAY_SETTLE_MS, TrayScaleFollower } from '../../src/main/tray-scale';

function follower(sizes: Array<number | undefined>, canHide = true) {
  const drawSize = vi.fn();
  for (const size of sizes) {
    drawSize.mockReturnValueOnce(size);
  }
  const reload = vi.fn();
  const hideIcon = vi.fn();
  const scale = new TrayScaleFollower({
    drawSize,
    reload,
    hideIcon: canHide ? hideIcon : undefined,
  });
  return { scale, reload, hideIcon };
}

describe('TrayScaleFollower', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('starts at the size the tray draws at', () => {
    const { scale } = follower([20]);

    expect(scale.size).toBe(20);
  });

  it('hands the tray images of the new size as soon as the scale changes', () => {
    const { scale, reload } = follower([16, 20]);

    scale.displayMetricsChanged();

    expect(reload).toHaveBeenCalledExactlyOnceWith(20);
    expect(scale.size).toBe(20);
  });

  it('leaves the tray alone when the size it draws at stays the same', () => {
    const { scale, reload, hideIcon } = follower([16, 16]);

    scale.displayMetricsChanged();
    vi.advanceTimersByTime(10 * TRAY_SETTLE_MS);

    expect(reload).not.toHaveBeenCalled();
    expect(hideIcon).not.toHaveBeenCalled();
  });

  it('hides the icon once the taskbar has settled at the new scale, then shows it again', () => {
    const { scale, hideIcon } = follower([16, 20]);

    scale.displayMetricsChanged();
    vi.advanceTimersByTime(TRAY_SETTLE_MS - 1);
    expect(hideIcon).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(hideIcon.mock.calls).toEqual([[true]]);
    vi.advanceTimersByTime(TRAY_HIDDEN_MS - 1);
    expect(hideIcon.mock.calls).toEqual([[true]]);
    vi.advanceTimersByTime(1);

    expect(hideIcon.mock.calls).toEqual([[true], [false]]);
  });

  it('hides and shows the icon once after a run of changes, counting from the last one', () => {
    const { scale, reload, hideIcon } = follower([16, 20, 24]);

    scale.displayMetricsChanged();
    vi.advanceTimersByTime(TRAY_SETTLE_MS / 2);
    scale.displayMetricsChanged();
    vi.advanceTimersByTime(TRAY_SETTLE_MS - 1);
    expect(hideIcon).not.toHaveBeenCalled();
    vi.advanceTimersByTime(TRAY_HIDDEN_MS + 1);

    expect(reload.mock.calls).toEqual([[20], [24]]);
    expect(hideIcon.mock.calls).toEqual([[true], [false]]);
  });

  it('only reloads where the platform has nothing to hide', () => {
    const { scale, reload } = follower([22, 44], false);

    scale.displayMetricsChanged();
    vi.advanceTimersByTime(10 * TRAY_SETTLE_MS);

    expect(reload).toHaveBeenCalledExactlyOnceWith(44);
  });

  it('drops a pending hide when disposed', () => {
    const { scale, hideIcon } = follower([16, 20]);

    scale.displayMetricsChanged();
    scale.dispose();
    vi.advanceTimersByTime(10 * TRAY_SETTLE_MS);

    expect(hideIcon).not.toHaveBeenCalled();
  });

  it('never leaves the icon hidden when disposed while it is', () => {
    const { scale, hideIcon } = follower([16, 20]);

    scale.displayMetricsChanged();
    vi.advanceTimersByTime(TRAY_SETTLE_MS);
    scale.dispose();
    vi.advanceTimersByTime(10 * TRAY_HIDDEN_MS);

    expect(hideIcon.mock.calls).toEqual([[true], [false]]);
  });
});
