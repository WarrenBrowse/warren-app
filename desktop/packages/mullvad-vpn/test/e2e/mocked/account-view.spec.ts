import { expect, test } from '@playwright/test';
import { Page } from 'playwright';

import { WarrenStatus } from '../../../src/shared/daemon-rpc-types';
import { RoutesObjectModel } from '../route-object-models';
import { MockedTestUtils, startMockedApp } from './mocked-utils';

let page: Page;
let util: MockedTestUtils;
let routes: RoutesObjectModel;

// The flavour `build/` was compiled for: vite bakes the same variable in, and
// defaults it the same way.
const BETA = (process.env.WARREN_PRODUCT_ENV ?? 'prod') === 'beta';
const SCREENSHOTS = process.env.ACCOUNT_VIEW_SCREENSHOTS ?? 'test-results/account-view';

const CAP_MBPS = 20;

const status: WarrenStatus = {
  reconnectCount: 0,
  lastReconnectAgeMs: null,
  obfuscationActive: false,
  failoverCount: 0,
  lastFailoverAgeMs: null,
  pubkeyMismatchPending: null,
  maintenanceMigrationActive: false,
  portMigrationCancellations: 0,
  portMigrationCancellationActive: false,
  hostOffline: false,
  exitEgressDead: false,
  restoredAfterUncleanShutdown: false,
  networkInfo: {
    environment: BETA ? 'beta' : 'production',
    degraded: BETA,
    defaultRateBps: BETA ? CAP_MBPS * 1_000_000 : undefined,
    paymentsEnabled: !BETA,
  },
  notices: [],
  forumDigest: null,
  foreignEnvironments: [],
  envYield: null,
  announcements: [],
  accountStanding: null,
  tokenClockSkew: null,
  deviceRevocationUnconfirmed: false,
  pinFallbackActive: false,
  accountClosed: false,
};

// The account screen is the same on the three clients: a beta build names the
// free capped network under its BETA chip and offers no payment (payments are
// closed on beta), a prod build offers both and names no beta, and both open
// the recovery phrase under the one name Android and iOS use.
test.describe(`Account view (${BETA ? 'beta' : 'prod'} build)`, () => {
  test.beforeAll(async () => {
    ({ page, util } = await startMockedApp());
    routes = new RoutesObjectModel(page, util);
    await routes.main.waitForRoute();
    await util.ipc.warrenStatus[''].notify(status);
    await routes.main.gotoAccount();
  });

  test.afterAll(async () => {
    await util?.closePage();
  });

  test('names the recovery phrase entry the way the other clients do', async () => {
    await expect(page.getByRole('button', { name: 'View recovery phrase' })).toBeVisible();
    await expect(page.getByText('Backup keys')).toHaveCount(0);
  });

  test('shows the beta notice and no payment on beta, the reverse on prod', async () => {
    const notice = page.getByText(`Free beta network, speed capped at ${CAP_MBPS} Mbps`);
    const buy = page.getByRole('button', { name: 'Buy more credit' });
    const redeem = page.getByRole('button', { name: 'Redeem voucher' });

    if (BETA) {
      await expect(notice).toBeVisible();
      await expect(page.getByRole('button', { name: 'About the Warren beta' })).toBeVisible();
      await expect(buy).toHaveCount(0);
      await expect(redeem).toHaveCount(0);
    } else {
      await expect(buy).toBeVisible();
      await expect(redeem).toBeVisible();
      await expect(page.getByText('Free beta network')).toHaveCount(0);
    }
    await page.screenshot({ path: `${SCREENSHOTS}/${BETA ? 'beta' : 'prod'}.png` });
  });
});
