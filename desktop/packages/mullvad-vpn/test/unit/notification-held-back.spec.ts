import { describe, expect, it, vi } from 'vitest';

import NotificationController from '../../src/main/notification-controller';
import {
  SystemNotification,
  SystemNotificationCategory,
  SystemNotificationSeverityType,
} from '../../src/shared/notifications';

function createController() {
  class TestNotificationController extends NotificationController {
    // @ts-expect-error Way too many methods to mock.
    private createElectronNotification() {
      return { show: vi.fn(), close: vi.fn(), on: vi.fn(), removeAllListeners: vi.fn() };
    }
  }

  const showNotificationIcon = vi.fn();
  const controller = new TestNotificationController({
    openApp: vi.fn(),
    openLink: vi.fn().mockReturnValue(Promise.resolve()),
    openRoute: vi.fn(),
    showNotificationIcon,
  });
  return { controller, showNotificationIcon };
}

// Every provider builds a fresh object, which is how the version check run on
// each window focus hands the controller the same update notice again.
function update(): SystemNotification {
  return {
    message: 'Update available',
    category: SystemNotificationCategory.newVersion,
    severity: SystemNotificationSeverityType.medium,
  };
}

function lastReason(showNotificationIcon: ReturnType<typeof vi.fn>): string | undefined {
  const calls = showNotificationIcon.mock.calls;
  return calls[calls.length - 1][1];
}

describe('a notification held back from the desktop', () => {
  // Beta 1.1.63 listed "Update available" once more behind the tray dot each
  // time the window was shown, six times after six openings.
  it('replaces the one of its category held back before while the window is visible', () => {
    const { controller, showNotificationIcon } = createController();

    controller.notify(update(), true, true);
    controller.notify(update(), true, true);
    controller.notify(update(), true, true);

    expect(lastReason(showNotificationIcon)).toBe('"Update available"');
  });

  it('keeps the ones held back in other categories', () => {
    const { controller, showNotificationIcon } = createController();
    const expired: SystemNotification = {
      message: 'Subscription expired',
      category: SystemNotificationCategory.expiry,
      severity: SystemNotificationSeverityType.high,
    };

    controller.notify(expired, true, true);
    controller.notify(update(), true, true);

    expect(lastReason(showNotificationIcon)).toBe('"Subscription expired","Update available"');
  });
});
