import { expect, test } from '@playwright/test';
import { Page } from 'playwright';

import { getDefaultSettings } from '../../../src/main/default-settings';
import {
  NatPmpMapping,
  NatPmpProto,
  NatPmpRule,
  NatPmpSettings,
} from '../../../src/shared/daemon-rpc-types';
import { RoutePath } from '../../../src/shared/routes';
import { RoutesObjectModel } from '../route-object-models';
import { MockedTestUtils, startMockedApp } from './mocked-utils';

let page: Page;
let util: MockedTestUtils;

const SENDME = '/usr/bin/sendme';

function rule(port: number, protocol: NatPmpProto, stableSource?: boolean): NatPmpRule {
  return { protocol, suggestedExternalPort: port, internalPort: port, stableSource };
}

function mapped(internalPort: number, protocol: NatPmpProto, externalPort: number): NatPmpMapping {
  return {
    internalPort,
    protocol,
    status: { state: 'mapped', externalPort, lifetimeGrantedSecs: 3599, windowResetSecs: 60 },
  };
}

function application(internalPort: number, externalPort: number): NatPmpMapping {
  return { ...mapped(internalPort, NatPmpProto.udp, externalPort), origin: 'application' };
}

async function pushNatPmp(
  patch: Partial<NatPmpSettings>,
  mappings: NatPmpMapping[],
  directP2pNeedsNewerKernel = false,
) {
  const settings = getDefaultSettings();
  await util.ipc.settings[''].notify({
    ...settings,
    warrenNatPmp: { ...settings.warrenNatPmp, enabled: true, ...patch },
  });
  await util.ipc.natPmpStatus[''].notify({ mappings, directP2pNeedsNewerKernel });
}

// The two triggers of a stable source port: a UDP rule the user marks, and
// an application on the direct peer-to-peer list. Only the Linux daemon
// reads socket owners, so the list is offered there alone.
test.describe('Direct peer-to-peer on Linux', () => {
  test.beforeAll(async () => {
    process.env.WARREN_E2E_PLATFORM = 'linux';
    ({ page, util } = await startMockedApp());
    delete process.env.WARREN_E2E_PLATFORM;
    const routes = new RoutesObjectModel(page, util);
    await util.expectRoute(RoutePath.main);
    await pushNatPmp({ rules: [rule(50000, NatPmpProto.udp, true)], directP2pApps: [] }, []);
    await routes.main.gotoSettings();
    await page.getByRole('button', { name: 'Port forwarding' }).click();
    await util.expectRoute(RoutePath.portForwardingSettings);
  });

  test.afterAll(async () => {
    await util?.closePage();
  });

  test('offers the stable source port on a UDP rule and not on a TCP one', async () => {
    await pushNatPmp(
      { rules: [rule(50000, NatPmpProto.udp, true), rule(50001, NatPmpProto.tcp)] },
      [],
    );
    const option = page.getByRole('checkbox', {
      name: 'Stable source port, for direct peer-to-peer',
    });
    await expect(option).toHaveCount(1);
    await expect(option).toBeChecked();
    await expect(
      page.getByText(
        'Whatever uses this port can be recognized as the same by every destination it talks to.',
      ),
    ).toBeVisible();
  });

  test('turning the option off writes it to the rule', async () => {
    await pushNatPmp({ rules: [rule(50000, NatPmpProto.udp, true)] }, []);
    const [sent] = await Promise.all([
      util.ipc.settings.setNatPmpSettings.expect(),
      page.getByRole('checkbox', { name: 'Stable source port, for direct peer-to-peer' }).click(),
    ]);
    expect((sent as unknown as NatPmpSettings).rules[0].stableSource).toBe(false);
  });

  test('lists an application with its live mapping, and removing it revokes it', async () => {
    await pushNatPmp({ rules: [rule(50000, NatPmpProto.udp, true)], directP2pApps: [SENDME] }, [
      mapped(50000, NatPmpProto.udp, 50000),
      application(47033, 61000),
    ]);
    await expect(page.getByText('Direct peer-to-peer applications')).toBeVisible();
    await expect(page.getByText('sendme', { exact: true })).toBeVisible();
    await expect(page.getByText('UDP 47033 open: 61000')).toBeVisible();
    await expect(page.getByText('UDP 50000 open')).toHaveCount(0);

    const [sent] = await Promise.all([
      util.ipc.settings.setNatPmpSettings.expect(),
      page.getByRole('button', { name: 'Remove and close its ports' }).click(),
    ]);
    expect((sent as unknown as NatPmpSettings).directP2pApps).toEqual([]);
  });

  test('warns under an interpreter that every script it runs is listed', async () => {
    const warning = page.getByText(
      'This program runs other programs: every script it runs gets the same direct access.',
    );
    await pushNatPmp({ rules: [], directP2pApps: [SENDME, '/usr/bin/python3'] }, []);
    await expect(page.getByText('python3', { exact: true })).toBeVisible();
    await expect(warning).toHaveCount(1);

    await pushNatPmp({ rules: [], directP2pApps: [SENDME] }, []);
    await expect(warning).toHaveCount(0);
  });

  test('points a sandboxed application at a stable-source rule', async () => {
    await pushNatPmp({ rules: [], directP2pApps: [] }, []);
    await expect(
      page.getByText(
        'Flatpak, snap and AppImage applications cannot be listed. Give the port such an application uses a forwarding rule with a stable source port instead.',
      ),
    ).toBeVisible();
  });

  test('says the kernel is too old instead of offering the list', async () => {
    await pushNatPmp({ rules: [], directP2pApps: [SENDME] }, [], true);
    await expect(
      page.getByText('Direct peer-to-peer for applications needs Linux 5.7 or later.'),
    ).toBeVisible();
    await expect(page.getByRole('button', { name: '+ Add an application' })).toHaveCount(0);
    await expect(page.getByText('sendme', { exact: true })).toHaveCount(0);

    await pushNatPmp({ rules: [], directP2pApps: [SENDME] }, [], false);
    await expect(page.getByRole('button', { name: '+ Add an application' })).toBeVisible();
  });

  test('says when every entitlement is held', async () => {
    const notice = page.getByText(
      'All 5 port entitlements are in use. Remove a port to let these applications open one.',
    );
    await pushNatPmp(
      {
        rules: [50000, 50001, 50002, 50003].map((port) => rule(port, NatPmpProto.udp)),
        directP2pApps: [SENDME],
      },
      [application(47033, 61000)],
    );
    await expect(notice).toBeVisible();

    await pushNatPmp({ rules: [rule(50000, NatPmpProto.udp)], directP2pApps: [SENDME] }, [
      application(47033, 61000),
    ]);
    await expect(notice).not.toBeVisible();
  });
});

// Elsewhere the daemon cannot tell which process holds a socket, so only the
// rule option is offered.
test.describe('Direct peer-to-peer on macOS', () => {
  test.beforeAll(async () => {
    process.env.WARREN_E2E_PLATFORM = 'darwin';
    ({ page, util } = await startMockedApp());
    delete process.env.WARREN_E2E_PLATFORM;
    const routes = new RoutesObjectModel(page, util);
    await util.expectRoute(RoutePath.main);
    await pushNatPmp({ rules: [rule(50000, NatPmpProto.udp, true)], directP2pApps: [] }, []);
    await routes.main.gotoSettings();
    await page.getByRole('button', { name: 'Port forwarding' }).click();
    await util.expectRoute(RoutePath.portForwardingSettings);
  });

  test.afterAll(async () => {
    await util?.closePage();
  });

  test('offers the rule option and no application list', async () => {
    await expect(
      page.getByRole('checkbox', { name: 'Stable source port, for direct peer-to-peer' }),
    ).toBeChecked();
    await expect(page.getByText('Direct peer-to-peer applications')).toHaveCount(0);
  });
});
