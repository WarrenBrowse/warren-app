export enum PaymentRecoveryAction {
  openBrowser,
  disconnect,
  disableLockdownMode,
}

// The external checkout opens in the system browser, which cannot
// reach the network while the app firewall blocks (connecting loop,
// blocking error state, lockdown). Deciding the unblocking step here
// keeps every paywall surface (account view, expired view, onboarding)
// consistent.
export function paymentRecoveryAction(
  lockdownMode: boolean,
  isBlocked: boolean,
): PaymentRecoveryAction {
  if (lockdownMode && isBlocked) {
    return PaymentRecoveryAction.disableLockdownMode;
  } else if (isBlocked) {
    return PaymentRecoveryAction.disconnect;
  } else {
    return PaymentRecoveryAction.openBrowser;
  }
}

export enum OutOfTimeRecoveryHint {
  buyOrRedeem,
  disconnect,
  none,
}

// The sentence the out-of-time view adds after "no more VPN time left". A
// beta build sells nothing and offers its refresh under the body, so naming
// the checkout or a voucher there would contradict it. While the firewall
// blocks, every build needs the disconnect step first: the refresh reaches
// the API like a purchase does.
export function outOfTimeRecoveryHint(
  action: PaymentRecoveryAction,
  isBeta: boolean,
): OutOfTimeRecoveryHint {
  if (action === PaymentRecoveryAction.disconnect) {
    return OutOfTimeRecoveryHint.disconnect;
  }
  return isBeta ? OutOfTimeRecoveryHint.none : OutOfTimeRecoveryHint.buyOrRedeem;
}
