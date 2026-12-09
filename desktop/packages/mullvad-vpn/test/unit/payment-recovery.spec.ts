import { describe, expect, it } from 'vitest';

import {
  OutOfTimeRecoveryHint,
  outOfTimeRecoveryHint,
  PaymentRecoveryAction,
  paymentRecoveryAction,
} from '../../src/renderer/lib/payment';

// The external checkout opens in the system browser, which cannot
// reach the network while the app firewall blocks: the flow must
// route the user through the unblocking step instead of a dead click.
describe('paymentRecoveryAction', () => {
  it('opens the browser directly when nothing blocks', () => {
    expect(paymentRecoveryAction(false, false)).toBe(PaymentRecoveryAction.openBrowser);
  });

  it('asks to disconnect first when blocked without lockdown (out of time, connecting loop)', () => {
    expect(paymentRecoveryAction(false, true)).toBe(PaymentRecoveryAction.disconnect);
  });

  it('requires disabling lockdown mode when blocked with lockdown on', () => {
    expect(paymentRecoveryAction(true, true)).toBe(PaymentRecoveryAction.disableLockdownMode);
  });

  it('opens the browser directly when lockdown is on but nothing is blocked (tunnel up)', () => {
    expect(paymentRecoveryAction(true, false)).toBe(PaymentRecoveryAction.openBrowser);
  });
});

// The sentence after "You have no more VPN time left on this account." A beta
// build sells nothing: its own line under the body offers the beta refresh, so
// the body must not send the user to the checkout or to a voucher.
describe('outOfTimeRecoveryHint', () => {
  it('offers buying credit or a voucher in a build that sells time', () => {
    expect(outOfTimeRecoveryHint(PaymentRecoveryAction.openBrowser, false)).toBe(
      OutOfTimeRecoveryHint.buyOrRedeem,
    );
    expect(outOfTimeRecoveryHint(PaymentRecoveryAction.disableLockdownMode, false)).toBe(
      OutOfTimeRecoveryHint.buyOrRedeem,
    );
  });

  it('offers neither credit nor a voucher in a beta build', () => {
    expect(outOfTimeRecoveryHint(PaymentRecoveryAction.openBrowser, true)).toBe(
      OutOfTimeRecoveryHint.none,
    );
    expect(outOfTimeRecoveryHint(PaymentRecoveryAction.disableLockdownMode, true)).toBe(
      OutOfTimeRecoveryHint.none,
    );
  });

  it('asks to disconnect while blocked, in every build, since the refresh needs the network too', () => {
    expect(outOfTimeRecoveryHint(PaymentRecoveryAction.disconnect, false)).toBe(
      OutOfTimeRecoveryHint.disconnect,
    );
    expect(outOfTimeRecoveryHint(PaymentRecoveryAction.disconnect, true)).toBe(
      OutOfTimeRecoveryHint.disconnect,
    );
  });
});
