# Device check: list reads, stale marks and the pin fallback, what still needs a phone

The Android client reads the signed exit list when it chooses and keeps an
exit (a dial judges the list's stale marks, a refused dial and an outage read
the list outside the tunnel, a read that withdraws the exit moves the
session, a pinned location whose exits are all withdrawn falls back and
returns). This file keeps only the checks an emulator could not make.

## What the emulator showed (2026-12-05)

An android-35 `google_apis` arm64 emulator (2 GiB, rooted, mobile data off,
capture of the guest's `wlan0` with `tcpdump`, a `ping example.org` every
0.2 s as test traffic) against the staging API and its two exits, DE and FI,
pinned to DE, app lockdown on. The build before this work (`594b940fde`)
against the build with it (`ce6d3ea423`, the same Android code as the merge).
The host ran at a load of 20 to 200 on 24 cores, so the durations below are
ranges under that load, not targets.

| Case | Before | After |
|---|---|---|
| The pinned exit drained while connected (n=3 each) | stays on it, no service for 108 to 129 s, back 4 to 27 s after the undrain | moves to FI 1.5 to 4.9 s after the drain's hard close (120 s), with 3.3 to 8.6 s without a tunnel; notice shown; back on DE 89 and 149 s after the undrain (the third run was disturbed by an emulator Wi-Fi reset) |
| Drained while disconnected, then a connect (n=3) | blocked on DE until the undrain | on FI 6.0 to 7.2 s after the connect |
| The pinned exit silent, service stopped (n=3) | blocked until the restart | moves at 76 to 92 s (the stale mark); back on DE 160 and 176 s after the restart |
| The exit dropped from the list (silent past 690 s, 3 connects) | redials DE | 3 of 3 connects straight to FI |
| No exit and no API on the network for 300 s (n=1) | not run | 10 list reads, all failed, typed, nothing else on the uplink; tunnel back 7 s after |
| 6 location changes, 3 Reconnects | not run (the 2026-12-02 capture covers it) | 0 packets outside the tunnel, no interface established |
| Android "Always-on VPN" with "Block connections without VPN" (n=2) | not run | the outside read passes; moves and returns as above |

In every window with the VPN interface up, the uplink carried only the
tunnel, the API (TCP 443) and DNS for the API host, besides Android's own
network validation and private DNS probes. The notice reads "SERVER
MAINTENANCE" in English, "MAINTENANCE DU SERVEUR" in French and "MENTENANȚĂ
SERVER" in Romanian, with the body text of the string resources.

A return after an episode that started within 30 min of the previous return
waits a doubled hold (the shared rule), so in back-to-back runs it took 5 min
or more. The in-band drain notice does not move the session by itself: the
move happens at the exit's hard close (120 s after the drain by default).

## What only a phone can show

1. **A network change during an outage.** Wi-Fi to cellular and back while
   the pinned exit is silent: the outside read resolves the API host on the
   network it leaves on (one resolution per network), and the move still
   happens at the stale mark. Expect a DNS query for the API host to the new
   network's resolver.
2. **Cellular uplink.** The leak capture of the cases above with the phone on
   cellular only (capture on the tethering host or the carrier side is not
   possible; use a Wi-Fi access point you control for the Wi-Fi half).
3. **Doze and app standby.** Screen off on battery for an hour with the
   pinned exit drained, then undrained: the session moves and returns, and the
   reads do not stop while the phone dozes.
4. **An OEM battery manager** (Samsung, Xiaomi): the same, with the vendor's
   default battery settings.
5. **A stale mark past 600 s.** Airplane mode from before the stop until 11
   min after it: the first answered read still withdraws the exit if it is
   younger than 690 s, and a list held without a new read for more than 600 s
   withdraws nothing.

## What needs a bench fleet (more than two exits)

- A list that loses most of the fleet at once (four exits, three of them
  stopped at the API): the held list keeps serving, no notice.
- A withdrawn entry on two hops (an entry country with one node, the exit in
  another): the circuit takes another entry, the exit stays.
- A parked exit (`weight: 0`): never dialled.
- A drained pinned country with a second exit in it: the session moves to the
  sibling and shows no notice.

## Record

For each step: the device time, the log line, the card state, and a capture
of the uplink. A read seen beside an established tunnel, a dial of an exit
the list withdrew, or a notice while on the pinned country is a failure.
