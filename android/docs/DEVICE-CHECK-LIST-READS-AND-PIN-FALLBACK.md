# Device check: list reads, stale marks, absent exits and the pin fallback

What an emulator or a phone must show for the Android client to carry the
desktop daemon's rules on the signed exit list (branches
`fix/roster-read-never-gates-a-dial`, `fix/stale-exit-is-never-a-candidate`,
`fix/android-judges-stale-marks`). Every step is run by the operator who holds
the bench: nothing here is run against a fleet node without that booking.

## Setup

1. A build of `fix/android-judges-stale-marks` on the device, connected to the
   bench API, with a wallet that holds a subscription.
2. A bench fleet of at least four exits: two in country A (call them A1, A2),
   one in B, one in C. Country A is the one the tests pin.
3. The device log, filtered on the app:
   `adb logcat -v time | grep -E "WarrenQuinnAdapter|PinFallback|listRelays|ListReads"`.
   Every step names the line it expects; none of them carries an address or a key.
4. A second device or a laptop on the bench API to read the list as the API
   serves it: `curl -s <api>/v2/exits | jq -r '.nodes[] | "\(.name) \(.active) \(.stale)"'`.
5. Settings on the device: lockdown on, multi-hop as the bench requires.

Times below are from the event on the exit; the API marks an exit stale 61 to
91 s after its last heartbeat and drops it from the list once that heartbeat is
690 s old.

## 1. A stale mark within 600 s

Pin A1 (the exit itself) and connect. Stop A1 without a drain (kill the exit
process, or block its heartbeat and its data port).

| Step | Expected observation |
|---|---|
| The tunnel is lost (about 15 s after the stop) | The card leaves Connected; the log shows `native status 3` or `0`. |
| 15 s, 45 s, then every 15 s from 60 s to 105 s into the outage | One list read each (each at most 20 % early or late), on the physical network while the blackhole is up: the bench API's access log shows them from the phone's own address. |
| The outside read reaches the API while the blackhole is up | Each read appears in the bench API's access log within a second of its due time. The API host is resolved on the physical network, never through the tunnel: a capture on the physical interface shows a DNS query for the API host to the network's own resolver (at most one per 5 min per network), then a TCP connection to the API on 443. A read that does not arrive and a log line `protected request: the API host did not resolve on the physical network` mean that network's resolver did not answer: report it with the network the phone was on. |
| The read after the mark appears (about 75 to 110 s after the stop) | `the list read withdraws the exit; moving to another`, then a dial of A2 and Connected on A2. No `exit-down report` for A1 on this move. |
| While on A2 | No list read leaves beside the tunnel: the bench API sees none from the phone's own address. A read whose connect came first may finish beside it (at most 15 s); one that had not connected when the engine published Connected logs `outside request: a tunnel is up, not connecting beside it`. |

## 2. A stale mark past 600 s

Same as 1, but with the device offline (airplane mode) from before the stop
until 11 min after it, then back online.

| Step | Expected observation |
|---|---|
| Back online, the reads start | The first answered read still carries the mark if A1 is still silent but younger than 690 s: A1 is withdrawn and the session moves to A2. |
| A list held without a new read for more than 600 s | A1 is not withdrawn by its old mark: with no answered read, the redials of A1 go on. |

## 3. A list that drops one exit

Pin country A, connect on A1, stop A1 and leave it silent for more than 690 s.

| Step | Expected observation |
|---|---|
| Before 690 s | As in 1: the session moves to A2 on the stale mark. |
| After 690 s, a disconnect then a connect | The connect never dials A1: the list no longer carries it while B, C and A2 are fresh. |

## 4. A list that loses most of the fleet at once

Stop the bench API's heartbeat recording (or block the heartbeats of three of
the four exits at the API) for more than 690 s, the exits still serving.

| Step | Expected observation |
|---|---|
| The read that carries the loss | `listRelays: the verified list lost most of the fleet at once; keeping the last list`. |
| Any dial during the stall | It goes to the pinned exit as before; nothing is withdrawn and the card never shows the maintenance notice. |

## 5. A drained pinned country with a second exit in it

Pin country A, connect on A1, then `warren-rollout drain --node A1`.

| Step | Expected observation |
|---|---|
| A1 announces its drain to the live session | The session leaves A1 for A2 at once, blackhole first; the card goes Connected on A2. |
| A dial of A1 while drained (if the session was down) | A refusal: one list read at once, then no more than one per 30 s while answered (2, 4, 8, 16, 30 s with up to half added while the reads fail). The read shows A1 drained and the session moves to A2. |
| While on A2 | No maintenance notice: the pinned country still serves. |

## 6. A drained pinned country with no other exit

Pin country A on a fleet where A has one exit (stop or drain A2 first), connect
on A1, then `warren-rollout drain --node A1`.

| Step | Expected observation |
|---|---|
| The drain or the refusal | A list read; it shows A1 drained and no exit left in A, so the session moves to an exit in B or C. |
| Connected elsewhere | The banner `SERVER MAINTENANCE` / `The servers of the location you chose are under maintenance. You are connected through another location until they are back.` (French: `MAINTENANCE DU SERVEUR` / `Les serveurs de l'emplacement que vous avez choisi sont en maintenance. Vous êtes connecté(e) par un autre emplacement jusqu'à leur retour.`). The location picker still shows country A selected. |
| Off the pin | List reads through the tunnel 30 s after leaving, then 60 s, then every 120 s (each within 20 %), every 30 min after an hour. |

## 7. Undrain

From the end of 5 or 6, `warren-rollout undrain --node A1`.

| Step | Expected observation |
|---|---|
| A1's next heartbeat (up to 30 s) | The API lists A1 active again. |
| From 6, the next read off the pin | The hold of 60 s starts (120 s, then up to 16 min, if A was lost again within 30 min of a return). |
| The read that ends the hold | `PinFallback: the pinned location served through the hold; returning`, a reconnect onto A1 behind the blackhole (nothing reaches the network between the two sessions), the banner gone. Expected between 60 s and about 3 min 30 s after the undrain. |
| A read answered from the API's shared cache | Expected, not a failure: the cache in front of the API (`max-age=60`) can hand back the list already held. A read only counts as fresh when its list is newer than the one held, so such a read renews nothing and the return waits for the next read, one poll later. |
| A capture on the physical interface during the return (procedure in "Leak capture" below) | Nothing but the tunnels' own packets (UDP to the old and the new entry) and the API read (TCP 443 to the API). No packet on port 53, no packet of the test traffic to its destination. |
| From 5 | The session stays on A2: both exits serve the pin. |

## 8. A withdrawn entry

Multi-hop on, entry country pinned to a country with one node (E1), exit
country A.

| Step | Expected observation |
|---|---|
| E1 drained, marked stale while the list is believed, or dropped from the list (the list read at the dial) | The circuit takes an entry in another country; the exit stays in A. No dial reaches E1. The maintenance banner shows, as on the desktop, whose pin carries the entry country. |
| E1 serves again (the list off the pin shows it as a candidate) | After the hold, a reconnect takes E1 again and the banner goes. The return waits while E1 is the exit the return goes to, or this network does not route E1: the dial would not take it. |
| Only E1 refuses (a drain the list does not show yet) | The session stays on E1's backoff: a refusal alone never leaves the pinned entry country. |
| E1 serves, and the entry is elsewhere for another reason (E1 is the pinned exit itself, or a relay pubkey hint names another entry) | No banner, and no return is waited for: only a withdrawal of every node of the pinned entry country leaves the pin. |

## 9. A parked exit

`weight: 0` on the pinned exit, the list read since.

| Step | Expected observation |
|---|---|
| A dial | It never goes to the parked exit, as for a drained one. |

## 10. A reconnect while the user wants the VPN

Every path that rebuilds the tunnel: the location picker, the shuffle, the
Reconnect button, the DAITA, multi-hop, port forwarding and VPN settings (DNS
included) screens, and a reconnect asked while the kill switch blocks (port
forwarding's "assign a free port" reconnects in any state).

| Step | Expected observation |
|---|---|
| Each of them, connected | The blackhole comes up before the old session stops and stays until the new tunnel's interface replaces it: in a capture (below), nothing but the tunnels' own packets and the API between the two sessions. |
| Asked while blocked | The kill switch holds until the new tunnel is up. |

## Leak capture (emulator on the operator's Mac)

Run only on the coordinator's go, with a wallet they hand over, while the
memory figure allows an emulator. The emulator's VPN lives inside the guest, so
the Mac's own network, routes and VPN are not touched.

1. An AVD of `system-images;android-35;google_apis;arm64-v8a` (a
   `google_apis` image, which `adb root` accepts):
   `avdmanager create avd -n warren-leak -k "system-images;android-35;google_apis;arm64-v8a" -d pixel_6`.
2. Start it with at most 3 GiB and a capture of its virtual Ethernet, which is
   the guest's physical uplink:
   `emulator -avd warren-leak -memory 3072 -no-snapshot -no-audio -no-boot-anim -tcpdump <dir>/leak-<build>.pcap`.
   Cross-check, rooted: `adb root`, then `adb shell tcpdump -i wlan0 -w /data/local/tmp/leak.pcap`
   when the image carries `tcpdump` (the emulator capture alone is enough otherwise).
3. Install the build under test (`adb install -r <apk>`), sign in with the
   wallet, pin country A, connect, and wait for Connected.
4. Start test traffic that needs DNS and leaves continuously:
   `adb shell 'while true; do ping -c1 -W1 example.org; sleep 0.2; done'`.
5. Note the device time, then change the location to country B in the picker
   and wait for Connected; repeat with the Reconnect button, a DAITA toggle and a
   DNS setting change, noting the time of each.
6. Stop the emulator, then list what left outside the tunnels in each window,
   the entry and API addresses read from the bench, never written down here:
   `tcpdump -nr leak-<build>.pcap "not (host $ENTRY_A or host $ENTRY_B or host $API) and not arp and not port 67 and not port 68"`.
7. Run it on the build before the fix (`081dc77c9d`) and on the tip. Before:
   packets to the emulator resolver on port 53 and ICMP to the test destination
   in each window. After: none.

## Residuals

- The return to the pinned location is a reconnect, not a move of the live
  session: a few seconds with the blackhole up, nothing leaving outside a
  tunnel. Android has no gap-free move to another exit (see the report of the
  branch); the drain failover to a sibling works the same way.
- The address families the retry parks on are those of the pinned entry
  country's nodes, withdrawn ones included.
- Every protected request (the outside reads, the incident reports, the token
  and entitlement mints, the forum, the device list) resolves its host on the
  physical network, the system's default one where a protected socket leaves
  (Android 12 and later; before, a validated physical network). The service
  registers its resolver with its first interface, so a kill switch up before
  any connect already resolves there. A TLS handshake that fails counts as a
  request that reached none of a resolution's addresses. A local
  network observer sees that DNS query, which says no more than the QUIC to the
  relays already does; the exit can no longer choose the address the phone dials from its
  real IP. A resolution is kept 5 min per physical network and dropped after 3
  requests in a row that reached none of its addresses.
- No interface is swapped while the user wants the VPN: a reconnect, a move, a
  handover and a kill switch keep the session's own interface (its pump stops
  with the session, so it drops everything) and the next session dials on it.
  Every `establish()` over an interface of the app opens a few milliseconds in
  which Android has moved the per-app rules and an app's packet leaves on the
  physical network (an ICMP echo 3.5 ms after a swap, and other apps' resets
  and a DNS query, in the 2026-12-02 captures). A swap still happens when the
  interface itself changes: local network sharing, the resolver, IPv6 or the
  per-app routing set since the last dial, and a kill switch while local
  network sharing or per-app routing is on.
- An outside read whose TCP connect came before the session's Connected
  finishes beside the tunnel, for at most the transport's 15 s.

## Record

For each step: the device time, the log line, the card state, and the bench
API's access log for the phone's address. A read seen beside an established
tunnel, a dial of an exit the list withdrew, or a banner while on the pinned
country is a failure to report with those three.
