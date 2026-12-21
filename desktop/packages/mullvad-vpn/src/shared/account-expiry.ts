import {
  dateByAddingComponent,
  DateComponent,
  DateType,
  FormatDateOptions,
  formatRelativeDate,
} from './date-helper';

export function hasExpired(expiry: DateType): boolean {
  return new Date(expiry).getTime() < Date.now();
}

// Unknown account data is not out of time: the daemon decides when the API
// could not be read.
export function accountOutOfTime(accountData: { expiry: DateType } | undefined): boolean {
  return accountData !== undefined && hasExpired(accountData.expiry);
}

// The expiry the account-data cache synthesises when the API answers 404
// for the wallet: no subscription row exists yet. Distinct from a real
// past expiry, which means an access that lapsed.
export const NEVER_ACTIVATED_EXPIRY = new Date(0).toISOString();

export function isNeverActivatedExpiry(expiry: DateType): boolean {
  return new Date(expiry).getTime() === 0;
}

// While the beta grant of a wallet just created in a beta build is pending,
// its never-activated read is the state the grant is about to replace, not an
// out-of-time verdict. A real past expiry stays one.
export function heldByBetaGrant(expiry: DateType | undefined, betaGrantPending: boolean): boolean {
  return betaGrantPending && expiry !== undefined && isNeverActivatedExpiry(expiry);
}

export function closeToExpiry(expiry: DateType, days = 3): boolean {
  return (
    !hasExpired(expiry) &&
    new Date(expiry) <= dateByAddingComponent(new Date(), DateComponent.day, days)
  );
}

export function formatDate(date: DateType, locale: string): string {
  if (window.env.development && locale === 'sv-rö') {
    locale = 'sv';
  }

  return new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeStyle: 'short' }).format(
    new Date(date),
  );
}

export function formatRemainingTime(expiry: DateType, options?: FormatDateOptions): string {
  return formatRelativeDate(new Date(), expiry, options);
}
