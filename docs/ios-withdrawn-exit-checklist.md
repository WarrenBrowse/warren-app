# iOS: an exit the fleet withdraws, the live check

The iOS engine dials what the signed multihop directory names, and the
directory names every node the operator published: a drained exit, a dead one
and an evicted one alike. The tunnel judges the directory's nodes by the
signed exit list (`GET /v2/exits`) with the contract's `ListJudge` before
every selection and every move (`warren-ios/src/warren_multihop_directory.rs`,
`withdrawn_exits`), holds the last list it read in the App Group with the time
of that read (`warren-ios/src/warren_exit_list.rs`), and reads it again on the
desktop daemon's schedule: at once after a refusal, then on a 2, 4, 8, 16,
30 s backoff while reads fail; 15 s and 45 s into an outage, every 15 s from
60 s to 105 s, every 30 s to about 5 min, then every 2 min; beside a connect on
a list older than 30 s; and while connected on a list an hour old.

The pin follows the desktop's rule: a pinned country is a preference that
yields to a withdrawal the operator signed, for as long as it lasts. When the
list withdraws every usable exit of the pinned country, the tunnel connects
through another country (exit country widened first, then the entry country,
then both, never the address family), the app shows "SERVER MAINTENANCE", and
the location picker keeps the pinned country. Off its pin the tunnel reads
the list 30 s after leaving, then 60 s later, then every 2 min (every 30 min
after an hour), and returns once the pin has shown serving for a 60 s hold,
which doubles up to 16 min on a pin that keeps being withdrawn. A refusal
alone moves no exit. With no usable exit anywhere the app shows "No server is
available right now. Check your connection, or try again in a few minutes."
and connects once a read serves an exit.

The reads ride the extension's 2 s stats tick and go to the API host from
the extension, outside the tunnel, like the directory's, at the address the
extension resolved before the tunnel started: an observer on the local
network sees a TLS connection to the API host at each read, and a DNS lookup
of it only when a tunnel starts.

None of this can be observed in the simulator, which cannot run the packet
tunnel. It needs a real iPhone with a beta build of this branch, and bench
exits whose drain the tester controls. Never run it against the beta fleet:
draining a fleet exit cuts its clients. Run every check twice, once on a
build of the base branch (the red run, where the defect must show) and once on
this branch.

## Setup

- Two bench exits in one country `A` (`A1`, `A2`) and one in a country `B`
  (`B1`), all listed in the bench directory and in the bench exit list, each
  drainable and undrainable from the bench control plane.
- The iPhone, on Wi-Fi, logged in with a bench test wallet, the app pointed at
  the bench API.
- The extension's log, read from the Mac with the phone attached:
  `log stream --device --predicate 'subsystem CONTAINS "warren"'`, or
  Console.app filtered on the extension's process.
- A way to see where traffic leaves: open `https://api.ipify.org` in Safari
  on the phone and compare with the exits' egress addresses.
- On the Mac, the bench list, read-only:
  `curl -s "$BENCH_API/v2/exits" | jq -r '.nodes[] | "\(.name) active=\(.active) stale=\(.stale)"'`.

## Checks

1. **A drained exit is never the first circuit.** Pin `A`. Drain `A1` and
   wait until the bench list shows `active=false` for it. Connect.
   Expected on this branch: connected, the egress address is `A2`'s, no
   maintenance notice. Red run: the first circuit may be `A1`, and the
   connect never completes while it is drained.

2. **A refusal by a drained exit moves the session within the pin.** Pin `A`,
   undrain everything, connect, and note which of `A1` and `A2` serves (say
   `A1`). Drain `A1`, then force a redial with the network toggle (Wi-Fi off,
   on). Expected: the log shows "the signed exit list changed what the
   session may dial; selecting again" within about 5 s of the first refusal,
   and the app reconnects on `A2` within about 10 s, still in country `A`,
   with no maintenance notice. Red run: "Reconnecting" for as long as `A1`
   is drained.

3. **The only exit of a pinned country drained: another country, the notice,
   and the way back.** Pin `B`, connect on `B1`. Drain `B1`, force a redial
   as in check 2. Expected: within about 10 s the app is connected with an
   egress address of `A1` or `A2`, shows "SERVER MAINTENANCE" with "The
   servers of the location you chose are under maintenance. You are connected
   through another location until they are back.", and the location picker
   still shows `B`. Undrain `B1`. Expected: the notice goes and the egress is
   `B1`'s again between about 60 s and 3 min after the undrain (a list read,
   then the 60 s hold confirmed by a read). Red run: "Reconnecting" for the
   whole drain, then connected within a few seconds of the undrain.

4. **A pin withdrawn again soon after the return holds longer.** Right after
   check 3, drain `B1` again within 30 min of the return, then undrain it.
   Expected: the return takes at least 2 min after the undrain (the hold
   doubled).

5. **A dead exit's stale mark moves the session.** Pin `A`, connect on `A1`.
   Stop `A1`'s service without a drain (power it off). Expected: the app
   shows "Reconnecting", the bench list shows `stale=true` for `A1` 61 to
   91 s later, and the app is connected on `A2` within about 30 s of the mark
   appearing. Red run: "Reconnecting" until `A1` returns.

6. **An evicted exit is not dialled.** Pin `A`, disconnected. Evict `A1` on the
   bench, leaving it in the directory. Connect. Expected: connected on `A2`.
   Red run: the first circuit may be `A1`.

7. **A list that drops most of the fleet withdraws nothing** (the 2026-08-29
   class). Pin `A`. Make the bench API drop most of its exits from the list
   while they keep serving (stop the heartbeat recorder). Connect. Expected:
   the app connects on `A1` or `A2` as usual, and no notice. This is a
   non-regression check: the base branch connects too.

8. **No usable exit anywhere: the error stands.** Drain `A1`, `A2` and `B1`.
   Connect with any pin. Expected: "No server is available right now. Check
   your connection, or try again in a few minutes.", no egress through any
   exit. Undrain `A1`. Expected: connected within the outage schedule (at
   most about 2 min 30 s).

9. **A restart during the hold keeps the hold.** Redo check 3 up to the
   undrain of `B1`, then within 30 s toggle Wi-Fi off and on (a restart of
   the session). Expected: still on `A1` or `A2` with the notice until the
   60 s hold is over, then back on `B1`; never back on `B1` within 30 s of
   the undrain.

10. **A stop during a read stays a stop.** Pin `A`, connect on `A1`, drain
    `A1`, force a redial (a refusal asks for a read at once) and stop the
    tunnel from the app within 2 s. Expected: the tunnel stays disconnected;
    no session starts on `A2` afterwards. Then connect again: the app
    connects on `A2` without an error about a tunnel already started.

11. **A user stop ends the way back.** Redo check 3 up to the notice, stop
    the tunnel from the app, undrain `B1`, connect. Expected: connected on
    `B1` at once, no notice, no hold.

12. **The notice and the error in another language.** With the phone in
    French, redo check 3: the notice reads "MAINTENANCE DU SERVEUR"; redo
    check 8: the error is the French text, not the English one.

13. **No address from the tunnel's resolver reaches a socket outside it.**
    The extension's own requests (the exit list and directory reads, the
    token mint, the port entitlements, the device registry, the clock, the
    App Store version lookup) leave outside the tunnel. They dial addresses
    frozen right before the extension applied the tunnel's settings
    (`warren-ios/src/warren_outside_tunnel.rs`), in three tiers: those a TLS
    handshake proved (saved in the App Group for 30 days), the build's baked
    API endpoint, then what the start-time lookup returned, which is dialled
    only once no proven or baked address takes a connection. Setup: a bench
    exit whose DNS forwarder answers the API host and `itunes.apple.com`
    with a sentinel address `S` that nothing serves, a capture of the
    phone's physical interface from the Mac (`rvictl -s <udid>`, then
    `tcpdump -ni rvi0 -w "$S_DIR/phys.pcap"`).

    a. Connect through that exit, browse for a minute (so the exit's answer
       could be cached), then make the exit refuse the session (drain it),
       which makes the extension read the list at once; wait for a token
       refresh. Expected: no packet from the phone to `S`; the extension's
       connections to the API go to a proven or the baked address; its DNS
       queries for the API host appear only at the start of a tunnel, before
       its settings apply, and ask for both A and AAAA (the AAAA query
       appears even on an IPv4-only Wi-Fi; if it does not, the system
       filters by address configuration despite the explicit family, and
       the report must say so).
    b. The start-time lookup after such a session: with the exit still
       answering `S`, have the phone resolve the API host through the
       tunnel (open `https://<api host>/v2/exits` in Safari), disconnect, and connect again at once
       through a healthy exit. Expected: still no packet from the phone to
       `S`, whatever the start-time lookup returned (it may come from a
       system cache filled through the previous tunnel, which is what this
       step probes; note in the report whether the capture shows a fresh
       DNS query at that start).

    A SYN to `S` from the phone's own address is the leak: stop and report
    it.

Clean up: undrain every bench exit, and leave the bench list as it was found.
