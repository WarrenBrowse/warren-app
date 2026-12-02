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
| The read after the mark appears (about 75 to 110 s after the stop) | `the list read withdraws the exit; moving to another`, then a dial of A2 and Connected on A2. No `exit-down report` for A1 on this move. |
| While on A2 | No list read leaves beside the tunnel: the bench API sees none from the phone's own address. |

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
| Connected elsewhere | The banner `SERVER MAINTENANCE` / `The servers of the location you chose are under maintenance. You are connected through another country until they are back.` (French: `MAINTENANCE DU SERVEUR` / `Les serveurs de l'emplacement que vous avez choisi sont en maintenance. Vous êtes connecté(e) par un autre pays jusqu'à leur retour.`). The location picker still shows country A selected. |
| Off the pin | List reads through the tunnel 30 s after leaving, then 60 s, then every 120 s (each within 20 %), every 30 min after an hour. |

## 7. Undrain

From the end of 5 or 6, `warren-rollout undrain --node A1`.

| Step | Expected observation |
|---|---|
| A1's next heartbeat (up to 30 s) | The API lists A1 active again. |
| From 6, the next read off the pin | The hold of 60 s starts (120 s, then up to 16 min, if A was lost again within 30 min of a return). |
| The read that ends the hold | `PinFallback: the pinned location served through the hold; returning`, a reconnect onto A1, the banner gone. Expected between 60 s and about 3 min 30 s after the undrain. |
| From 5 | The session stays on A2: both exits serve the pin. |

## Record

For each step: the device time, the log line, the card state, and the bench
API's access log for the phone's address. A read seen beside an established
tunnel, a dial of an exit the list withdrew, or a banner while on the pinned
country is a failure to report with those three.
