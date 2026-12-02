import { expect, test } from '@playwright/test';
import { ElectronApplication, Page } from 'playwright';

import { getDefaultSettings } from '../../../src/main/default-settings';
import { NatPmpProto, NatPmpRule, NatPmpSettings } from '../../../src/shared/daemon-rpc-types';
import { RoutePath } from '../../../src/shared/routes';
import { RoutesObjectModel } from '../route-object-models';
import { MockedTestUtils, startMockedApp } from './mocked-utils';

let app: ElectronApplication;
let page: Page;
let util: MockedTestUtils;

const OPTION = 'Stable source port, for direct peer-to-peer';
const SET_NAT_PMP = 'settings-setNatPmpSettings';

function rule(port: number, protocol: NatPmpProto, stableSource?: boolean): NatPmpRule {
  return { protocol, suggestedExternalPort: port, internalPort: port, stableSource };
}

async function pushRules(rules: NatPmpRule[]) {
  const settings = getDefaultSettings();
  await util.ipc.settings[''].notify({
    ...settings,
    warrenNatPmp: { ...settings.warrenNatPmp, enabled: true, rules },
  });
}

// Every settings write the renderer sends, answered and kept for the test.
async function recordWrites() {
  await app.evaluate(({ ipcMain }, event) => {
    const store = globalThis as unknown as { natPmpWrites: unknown[] };
    store.natPmpWrites = [];
    ipcMain.removeHandler(event);
    ipcMain.handle(event, (_event, arg) => {
      store.natPmpWrites.push(arg);
      return { type: 'success', value: undefined };
    });
  }, SET_NAT_PMP);
}

async function writes(): Promise<NatPmpSettings[]> {
  // Let a second write, if the click sends one, reach the main process.
  await page.waitForTimeout(300);
  return app.evaluate(
    () => (globalThis as unknown as { natPmpWrites: NatPmpSettings[] }).natPmpWrites,
  );
}

// A UDP rule can ask the exit for a stable source port. The option makes the
// socket linkable across destinations, so it is off until the user turns it
// on, and one click is one settings write.
test.describe('Stable source port of a rule', () => {
  test.beforeAll(async () => {
    ({ app, page, util } = await startMockedApp());
    const routes = new RoutesObjectModel(page, util);
    await util.expectRoute(RoutePath.main);
    await pushRules([rule(50000, NatPmpProto.udp)]);
    await routes.main.gotoSettings();
    await page.getByRole('button', { name: 'Port forwarding' }).click();
    await util.expectRoute(RoutePath.portForwardingSettings);
  });

  test.afterAll(async () => {
    await util?.closePage();
  });

  test('is offered on a UDP rule and not on a TCP one', async () => {
    await pushRules([rule(50000, NatPmpProto.udp, true), rule(50001, NatPmpProto.tcp)]);
    const option = page.getByRole('checkbox', { name: OPTION });
    await expect(option).toHaveCount(1);
    await expect(option).toBeChecked();
    await expect(
      page.getByText(
        'Whatever uses this port can be recognized as the same by every destination it talks to.',
      ),
    ).toBeVisible();
    // An application learns its public address when it starts: one already
    // running keeps the one it had before the option.
    await expect(
      page.getByText(
        'Start the application that uses this port, or restart it, after turning this on.',
      ),
    ).toBeVisible();
  });

  test('is off on a new rule, which shows it', async () => {
    await pushRules([]);
    await recordWrites();
    await page.getByRole('button', { name: '+ Add a port' }).click();
    const sent = await writes();
    expect(sent).toHaveLength(1);
    expect(sent[0].rules).toHaveLength(1);
    expect(sent[0].rules[0].stableSource).toBe(false);

    await pushRules(sent[0].rules);
    await expect(page.getByRole('checkbox', { name: OPTION })).not.toBeChecked();
  });

  test('one click on the box is one write', async () => {
    await pushRules([rule(50000, NatPmpProto.udp, false)]);
    await recordWrites();
    await page.getByRole('checkbox', { name: OPTION }).click();
    const sent = await writes();
    expect(sent).toHaveLength(1);
    expect(sent[0].rules[0].stableSource).toBe(true);
  });

  test('one click on the label is one write', async () => {
    await pushRules([rule(50000, NatPmpProto.udp, true)]);
    await recordWrites();
    await page.getByText(OPTION, { exact: true }).click();
    const sent = await writes();
    expect(sent).toHaveLength(1);
    expect(sent[0].rules[0].stableSource).toBe(false);
  });
});
