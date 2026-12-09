import { app, BrowserWindow } from 'electron';
import * as path from 'path';

import { getDefaultSettings } from '../../../src/main/default-settings';
import { changeIpcWebContents, IpcMainEventChannel } from '../../../src/main/ipc-event-channel';
import { loadTranslations } from '../../../src/main/load-translations';
import {
  DeviceState,
  IAccountData,
  IAppVersionInfo,
  ILocation,
} from '../../../src/shared/daemon-rpc-types';
import { messages, relayLocations } from '../../../src/shared/gettext';
import { IGuiSettingsState } from '../../../src/shared/gui-settings-state';
import { ITranslations, MacOsScrollbarVisibility } from '../../../src/shared/ipc-schema';
import { ICurrentAppVersionInfo } from '../../../src/shared/ipc-types';
import { WINDOW_HEIGHT, WINDOW_WIDTH } from '../../../src/shared/window-size';
import { mockData } from '../mock-data';

const DEBUG = false;
const TEST_SHOW_WINDOW = process.env.TEST_SHOW_WINDOW === '1';
const CI_E2E = process.env.CI === 'e2e';

class ApplicationMain {
  private guiSettings: IGuiSettingsState = {
    preferredLocale: 'en',
    autoConnect: false,
    enableSystemNotifications: true,
    monochromaticIcon: false,
    startMinimized: false,
    unpinnedWindow: process.platform !== 'win32' && process.platform !== 'darwin',
    browsedForSplitTunnelingApplications: [],
    changelogDisplayedForVersion: '',
    updateDismissedForVersion: '',
  };

  private settings = getDefaultSettings();

  private translations: ITranslations = { locale: this.guiSettings.preferredLocale };

  private isConnectedToDaemon = true;

  private accountData: IAccountData = {
    expiry: new Date(Date.now() + 30 * 24 * 60 * 60 * 1000).toISOString(),
  };

  private deviceState: DeviceState = {
    type: 'logged in',
    warrenIdentity: {
      pubkey: '1234123412341234123412341234123412341234123412341234123412341234',
    },
  };

  private currentVersion: ICurrentAppVersionInfo = {
    gui: '2000.1',
    daemon: '2000.1',
    isConsistent: true,
    isBeta: false,
  };
  private upgradeVersion: IAppVersionInfo = {
    supported: true,
    suggestedUpgrade: undefined,
  };

  private location: ILocation = {
    country: 'Sweden',
    city: 'Gothenburg',
    latitude: 58,
    longitude: 12,
    mullvadExitIp: false,
  };

  public constructor() {
    app.enableSandbox();
    app.on('ready', this.onReady);
  }

  private onReady = async () => {
    // A spec can open straight in any catalog without going through the language picker.
    this.updateCurrentLocale((CI_E2E && process.env.WARREN_E2E_LOCALE) || 'en');

    const window = new BrowserWindow({
      useContentSize: true,
      width: WINDOW_WIDTH,
      height: WINDOW_HEIGHT,
      resizable: false,
      maximizable: false,
      fullscreenable: false,
      show: DEBUG,
      titleBarStyle: 'hidden',
      frame: true,
      webPreferences: {
        offscreen: CI_E2E && !TEST_SHOW_WINDOW,
        preload: path.join(import.meta.dirname, 'preload.cjs'),
        nodeIntegration: false,
        nodeIntegrationInWorker: false,
        nodeIntegrationInSubFrames: false,
        sandbox: true,
        contextIsolation: true,
        spellcheck: false,
        devTools: DEBUG,
      },
    });

    changeIpcWebContents(window.webContents);

    this.registerIpcListeners();

    await window.loadFile(path.join(import.meta.dirname, 'index.html'));

    if (process.argv.includes('--show-window')) {
      window.show();
    }

    if (DEBUG) {
      window.webContents.openDevTools({ mode: 'detach' });
    }
  };

  private registerIpcListeners() {
    IpcMainEventChannel.state.handleGet(() => ({
      isConnected: this.isConnectedToDaemon,
      autoStart: false,
      accountData: this.accountData,
      betaGrantPending: false,
      accountHistory: undefined,
      tunnelState: { state: 'disconnected', location: this.location, lockedDown: false },
      settings: this.settings,
      isPerformingPostUpgrade: false,
      daemonAccessRefusal: null,
      deviceState: this.deviceState,
      relayList: {
        relayList: mockData.relayList,
        wireguardEndpointData: mockData.wireguardEndpointData,
      },
      currentVersion: this.currentVersion,
      upgradeVersion: this.upgradeVersion,
      guiSettings: this.guiSettings,
      translations: this.translations,
      splitTunnelingApplications: [],
      splitTunnelingSupported: true,
      appRouteStatus: [],
      macOsScrollbarVisibility: MacOsScrollbarVisibility.whenScrolling,
      changelog: [],
      navigationHistory: undefined,
      scrollPositions: {},
      isMacOs13OrNewer: true,
      purchaseInFlight: false,
      forumUnread: 0,
      natPmpStatus: undefined,
      torrentClient: { kind: 'none', url: '', username: '', hasPassword: false },
    }));

    // The renderer holds no settings state of its own: it sends a change and
    // waits for the broadcast to come back, so the onboarding gate only moves
    // in the renderer once main has echoed it.
    IpcMainEventChannel.guiSettings.handleSetOnboardingPending((pending) => {
      this.guiSettings = { ...this.guiSettings, onboardingPending: pending };
      IpcMainEventChannel.guiSettings.notify?.(this.guiSettings);
    });

    IpcMainEventChannel.guiSettings.handleSetPreferredLocale((locale) => {
      this.updateCurrentLocale(locale);
      IpcMainEventChannel.guiSettings.notify?.(this.guiSettings);
      return Promise.resolve({ translations: this.translations, changelog: [] });
    });
  }

  private updateCurrentLocale(locale: string) {
    this.guiSettings.preferredLocale = locale;

    const messagesTranslations = loadTranslations(this.guiSettings.preferredLocale, messages);
    const relayLocationsTranslations = loadTranslations(
      this.guiSettings.preferredLocale,
      relayLocations,
    );

    this.translations = {
      locale: this.guiSettings.preferredLocale,
      messages: messagesTranslations,
      relayLocations: relayLocationsTranslations,
    };
  }
}

new ApplicationMain();
