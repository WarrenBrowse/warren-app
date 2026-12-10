/**
 * Why the daemon refuses this account, as far as the app words it:
 * - `ownedByAnotherAccount`: another account set Warren up here, and only it
 *   may use it until it signs out (root and an elevated administrator token
 *   pass too, but no GUI session carries either);
 * - `claimNeedsConsoleUser`: Warren was set up before it recorded an owner, and
 *   only the account at the computer's own screen may take it over.
 */
export type DaemonAccessRefusal = 'ownedByAnotherAccount' | 'claimNeedsConsoleUser';
