// Keeps the tray icon sharp when the display scale changes while the app
// runs. The tray is first handed the images drawn for the size it now draws
// at. On Windows that is not enough: after a scale change the Windows 11
// taskbar can lay its notification area out a fraction of a pixel off (0.5 px
// at 125 %, 0.25 px at 175 %, measured on a windows-2025 runner, Windows' own
// icons included) and blur every icon in it, whatever image it is handed.
// Hiding the icon for a moment once the taskbar has settled, then showing it
// again, makes the taskbar lay the area out afresh, on whole pixels.

/** How long after the last scale change the taskbar is left to settle. */
export const TRAY_SETTLE_MS = 2000;
/** How long the icon stays hidden; 0.5 s and 1.5 s both measured to work. */
export const TRAY_HIDDEN_MS = 1000;

export interface TrayScaleOptions {
  /** The size, in pixels, the tray draws its icon at now. */
  drawSize: () => number | undefined;
  /** Hands the tray the images drawn for `size`. */
  reload: (size: number | undefined) => void;
  /** Hides or shows the tray icon, where the platform needs it. */
  hideIcon?: (hidden: boolean) => void;
}

export class TrayScaleFollower {
  private sizeValue: number | undefined;
  private settleTimer?: NodeJS.Timeout;
  private showTimer?: NodeJS.Timeout;

  constructor(private readonly options: TrayScaleOptions) {
    this.sizeValue = options.drawSize();
  }

  get size(): number | undefined {
    return this.sizeValue;
  }

  public displayMetricsChanged = () => {
    const size = this.options.drawSize();
    if (size === this.sizeValue) {
      return;
    }
    this.sizeValue = size;
    this.options.reload(size);

    if (this.options.hideIcon) {
      clearTimeout(this.settleTimer);
      this.settleTimer = setTimeout(this.hide, TRAY_SETTLE_MS);
    }
  };

  public dispose() {
    clearTimeout(this.settleTimer);
    this.settleTimer = undefined;
    if (this.showTimer) {
      this.show();
    }
  }

  private hide = () => {
    this.settleTimer = undefined;
    clearTimeout(this.showTimer);
    this.options.hideIcon?.(true);
    this.showTimer = setTimeout(this.show, TRAY_HIDDEN_MS);
  };

  private show = () => {
    clearTimeout(this.showTimer);
    this.showTimer = undefined;
    this.options.hideIcon?.(false);
  };
}
