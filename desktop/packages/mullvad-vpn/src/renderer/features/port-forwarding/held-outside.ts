import { sprintf } from 'sprintf-js';

import { NatPmpMapping } from '../../../shared/daemon-rpc-types';
import { messages } from '../../../shared/gettext';
import { linuxLauncherName } from '../../../shared/linux-launcher';

/** `judge`, run only while the document shows: a hidden window that keeps
 * the view mounted asks the daemon for no walk of every process. */
export function whileShown(
  judge: () => void,
  doc: Pick<Document, 'hidden'> = document,
): () => void {
  return () => {
    if (!doc.hidden) {
      judge();
    }
  };
}

/** The line shown under a rule whose port an application holds that cannot
 * answer on it: excluded from the tunnel, its answers never leave with the
 * tunnel's address, and routed to another exit, they leave through that exit.
 * `undefined` when the daemon named nobody, which is also what a system that
 * cannot tell who holds a port says. */
export function heldOutsideNotice(mapping: NatPmpMapping | undefined): string | undefined {
  const held = mapping?.heldOutside;
  if (held === undefined) {
    return undefined;
  }
  switch (held.kind) {
    case 'excluded':
      return sprintf(
        // TRANSLATORS: Shown under a port forwarding rule whose port an
        // TRANSLATORS: application excluded from the tunnel holds. Keep
        // TRANSLATORS: "split tunneling" and "port forwarding" in English.
        // TRANSLATORS: Available placeholders:
        // TRANSLATORS: %(app)s - the name of the application
        messages.pgettext(
          'port-forwarding-view',
          '%(app)s holds this port, and split tunneling keeps it outside the tunnel, so it cannot answer port forwarding traffic. Put it back in the tunnel to use this rule.',
        ),
        { app: held.app },
      );
    case 'not-included':
      return sprintf(
        // TRANSLATORS: Shown under a port forwarding rule whose port an
        // TRANSLATORS: application holds that stays outside the tunnel, since
        // TRANSLATORS: it was not started in it while only chosen apps use the
        // TRANSLATORS: VPN. The quoted mode is the translation of "VPN only
        // TRANSLATORS: for chosen apps" (connect-view), as the user sees it.
        // TRANSLATORS: Keep "port forwarding" as it is.
        // TRANSLATORS: Available placeholders:
        // TRANSLATORS: %(app)s - the name of the application
        // TRANSLATORS: %(command)s - the command that starts a program in the
        // TRANSLATORS: tunnel, as this installation names it (warren-include,
        // TRANSLATORS: warren-include-beta)
        messages.pgettext(
          'port-forwarding-view',
          '%(app)s holds this port but was not started in the tunnel, so with "VPN only for chosen apps" it stays outside and cannot answer port forwarding traffic. Start it with %(command)s to use this rule.',
        ),
        { app: held.app, command: linuxLauncherName('warren-include') },
      );
    case 'routed':
      return sprintf(
        // TRANSLATORS: Shown under a port forwarding rule whose port an
        // TRANSLATORS: application routed to another exit holds. Keep
        // TRANSLATORS: "port forwarding" in English.
        // TRANSLATORS: Available placeholders:
        // TRANSLATORS: %(app)s - the name of the application
        messages.pgettext(
          'port-forwarding-view',
          '%(app)s holds this port and goes through another exit, so it cannot answer port forwarding traffic. Remove its exit to use this rule.',
        ),
        { app: held.app },
      );
    case 'exit-unavailable':
      return sprintf(
        // TRANSLATORS: Shown under a port forwarding rule whose port an
        // TRANSLATORS: application holds that was given an exit of its own
        // TRANSLATORS: which is unavailable (no server there, for one), so
        // TRANSLATORS: its traffic is blocked. Keep "port forwarding" in
        // TRANSLATORS: English.
        // TRANSLATORS: Available placeholders:
        // TRANSLATORS: %(app)s - the name of the application
        messages.pgettext(
          'port-forwarding-view',
          '%(app)s holds this port but is blocked, as the exit it was given is unavailable, so it cannot answer port forwarding traffic. Remove its exit or choose one that is available to use this rule.',
        ),
        { app: held.app },
      );
  }
}
