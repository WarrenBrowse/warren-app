import { sprintf } from 'sprintf-js';

import { NatPmpMapping } from '../../../shared/daemon-rpc-types';
import { messages } from '../../../shared/gettext';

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
        // TRANSLATORS: application holds that include-only split tunneling
        // TRANSLATORS: leaves outside the tunnel, since it was not started in
        // TRANSLATORS: it. Keep "port forwarding" and the command
        // TRANSLATORS: "warren-include" as they are.
        // TRANSLATORS: Available placeholders:
        // TRANSLATORS: %(app)s - the name of the application
        messages.pgettext(
          'port-forwarding-view',
          '%(app)s holds this port but was not started in the tunnel, which include-only mode leaves it outside of, so it cannot answer port forwarding traffic. Start it with warren-include to use this rule.',
        ),
        { app: held.app },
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
  }
}
