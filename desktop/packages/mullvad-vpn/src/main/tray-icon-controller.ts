import { exec as execAsync } from 'child_process';
import { NativeImage, screen, Tray } from 'electron';
import { promisify } from 'util';

import log from '../shared/logging';
import KeyframeAnimation from './keyframe-animation';
import { TrayIcon, trayIconDrawSize } from './tray-icon';
import { TrayScaleFollower } from './tray-scale';

const exec = promisify(execAsync);

export type TrayIconType = 'unsecured' | 'securing' | 'secured';

type IconParameters = { monochromatic: boolean; notification: boolean };

// The frames scripts/menubar-icon-frames.py draws: the inside of the W filling
// from empty (unsecured) to the base under the ears (securing) to full
// (secured). The tray steps one frame per tick towards its target, so
// connecting shows the fill rising through the securing state, and
// disconnecting drains it back. Both numbers follow BASE_STEPS and EAR_STEPS
// in that script.
export const TRAY_ICON_FRAME_COUNT = 14;
const SECURING_FRAME = 5;
// Per frame, so a whole connect takes 13 ticks, about 0.7 s.
const FRAME_DURATION_MS = 55;

export function trayIconTargetFrame(type: TrayIconType): number {
  switch (type) {
    case 'unsecured':
      return 0;
    case 'securing':
      return SECURING_FRAME;
    case 'secured':
      return TRAY_ICON_FRAME_COUNT - 1;
  }
}

export function trayIconFileName(frame: number, suffix: string): string {
  return `tray-${frame + 1}${suffix}`;
}

// The file-name suffix that picks one cell of the icon matrix. Exported so the
// asset gates can enumerate every icon the controller may ask for from the
// matrix itself, instead of from a copy of it that drifts.
export function trayIconSuffix(
  platform: string,
  monochromatic: boolean,
  notification: boolean,
  systemUsesLightTheme?: boolean,
): string {
  const notificationIcon = notification ? '_notification' : '';
  if (!monochromatic) {
    return notificationIcon;
  }
  switch (platform) {
    case 'darwin':
      return `${notificationIcon}Template`;
    case 'win32':
      return systemUsesLightTheme ? `_black${notificationIcon}` : `_white${notificationIcon}`;
    case 'linux':
    default:
      return `_white${notificationIcon}`;
  }
}

export default class TrayIconController {
  private animation?: KeyframeAnimation;
  private iconSet: NativeImage[] = [];
  private iconParameters: IconParameters;
  // A scale changed in the display settings reaches the taskbar at once,
  // without signing out, so the icons are reloaded at the size it now draws.
  private scale: TrayScaleFollower;

  private updateThrottlePromise?: Promise<void>;

  private previousNotificationIconReason?: string;

  constructor(
    private tray: Tray,
    private iconTypeValue: TrayIconType,
    monochromaticIcon: boolean,
    notificationIcon: boolean,
    hideIcon?: (hidden: boolean) => void,
  ) {
    this.iconParameters = { monochromatic: monochromaticIcon, notification: notificationIcon };
    this.scale = new TrayScaleFollower({
      drawSize: trayIconDrawSize,
      reload: () => void this.updateTheme(),
      hideIcon,
    });
    screen.on('display-metrics-changed', this.scale.displayMetricsChanged);
    void this.updateTheme();
  }

  public dispose() {
    screen.removeListener('display-metrics-changed', this.scale.displayMetricsChanged);
    this.scale.dispose();
    if (this.animation) {
      this.animation.stop();
      this.animation = undefined;
    }
  }

  get iconType(): TrayIconType {
    return this.iconTypeValue;
  }

  public updateTheme(): Promise<void> {
    // For some reason the icon doesn't update if the iconSet is changed to quickly. Adding a
    // throttle fixes this issue.
    this.updateThrottlePromise ??= new Promise((resolve) => {
      setTimeout(() => {
        this.updateThrottlePromise = undefined;
        void this.updateThemeImpl().then(resolve);
      }, 200);
    });

    return this.updateThrottlePromise;
  }

  public setMonochromaticIcon(monochromaticIcon: boolean) {
    void this.updateIconParameters({ monochromatic: monochromaticIcon });
  }

  public showNotificationIcon(notificationIcon: boolean, reason?: string) {
    if (reason !== this.previousNotificationIconReason) {
      this.previousNotificationIconReason = reason;
      if (notificationIcon) {
        log.info('Showing notification icon:', reason);
      } else {
        log.info('Hiding notification icon');
      }
    }

    void this.updateIconParameters({ notification: notificationIcon });
  }

  public animateToIcon(type: TrayIconType) {
    if (this.iconTypeValue === type || !this.animation) {
      return;
    }

    this.iconTypeValue = type;

    const animation = this.animation;
    const frame = this.targetFrame();

    animation.play({ end: frame });
  }

  private async updateThemeImpl() {
    const systemUsesLightTheme = await this.getSystemUsesLightTheme();
    this.iconSet = this.loadImages(systemUsesLightTheme);

    if (this.animation === undefined) {
      this.initAnimation();
    } else if (!this.animation.isRunning) {
      this.animation.play({ end: this.targetFrame() });
    }
  }

  // This function uses a promise as a lock to prevent multiple simultaneous updates
  private updateIconParameters(parameters: Partial<IconParameters>) {
    if (
      (parameters.monochromatic !== undefined &&
        parameters.monochromatic !== this.iconParameters.monochromatic) ||
      (parameters.notification !== undefined &&
        parameters.notification !== this.iconParameters.notification)
    ) {
      this.iconParameters = { ...this.iconParameters, ...parameters };
      void this.updateTheme();
    }
  }

  private initAnimation() {
    const initialFrame = this.targetFrame();
    const animation = new KeyframeAnimation();
    animation.speed = FRAME_DURATION_MS;
    animation.onFrame = this.onFrame;
    animation.play({ start: initialFrame, end: initialFrame });

    this.animation = animation;
  }

  private onFrame = (frameNumber: number) => {
    const frame = this.iconSet[frameNumber];
    if (frame === undefined) {
      log.error('Failed to show tray icon due to the icon being undefined');
    } else {
      this.tray.setImage(frame);
    }
  };

  private loadImages(systemUsesLightTheme?: boolean): NativeImage[] {
    return this.loadImageSet(
      trayIconSuffix(
        process.platform,
        this.iconParameters.monochromatic,
        this.iconParameters.notification,
        systemUsesLightTheme,
      ),
    );
  }

  private loadImageSet(suffix: string): NativeImage[] {
    return Array.from({ length: TRAY_ICON_FRAME_COUNT }, (_, frame) =>
      new TrayIcon(trayIconFileName(frame, suffix)).toNativeImage(this.scale.size),
    );
  }

  private async getSystemUsesLightTheme(): Promise<boolean | undefined> {
    if (process.platform !== 'win32') {
      return undefined;
    }

    try {
      // This registry entry contains information about the tray background color. This is
      // needed to decide between white and black icons.
      const { stdout, stderr } = await exec(
        'reg query HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\\ /v SystemUsesLightTheme',
      );

      if (!stderr && stdout) {
        // Split the output into rows
        const rows = stdout.split('\n');
        // Select the row that contains the registry entry result
        const resultRow = rows.find((row) => row.includes('SystemUsesLightTheme'))?.trim();
        // Split the row into words
        const resultRowWords = resultRow?.split(' ').filter((word) => word !== '');
        // Grab value which is last word on the result row
        const value = resultRowWords && resultRowWords[resultRowWords.length - 1];

        if (value) {
          const parsedValue = parseInt(value);
          return parsedValue === 1 ? true : false;
        }
      }

      return undefined;
    } catch (e) {
      const error = e as Error;
      log.error('Failed to read SystemUsesLightTheme,', error.message);
      return undefined;
    }
  }

  private targetFrame(): number {
    return trayIconTargetFrame(this.iconTypeValue);
  }
}
