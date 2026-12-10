import { messages } from '../../../../shared/gettext';

/**
 * Why a device on the local network answers on its address and not on the
 * name the router gave it: DNS never leaves the tunnel, so the router's own
 * names are unknown to the resolver that answers.
 */
export function localNamesNote(): string {
  // TRANSLATORS: Part of the description of Local network sharing. "livebox" is the name a
  // TRANSLATORS: common home router answers to; keep it, or use a router name your readers know.
  return messages.pgettext(
    'vpn-settings-view',
    'Reach these devices by their IP address, such as 192.168.1.20. Names your router gives them, such as livebox, do not resolve while connected, because DNS lookups stay in the tunnel.',
  );
}
