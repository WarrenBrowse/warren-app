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
the extension, outside the tunnel, like the directory's, at an address a TLS
handshake proved earlier or one baked into the build (check 13): an observer
on the local network sees a TLS connection to the API host at each read, and
a DNS lookup of it only when a tunnel starts.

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
- A capture of everything the phone sends, from the Mac: find the phone's
  UDID (`xcrun devicectl list devices`), then `rvictl -s <udid>` creates
  `rvi0`, which mirrors every interface of the phone (Wi-Fi, cellular and the
  tunnel). `sudo tcpdump -ni rvi0 -w "$S_DIR/<check>.pcap"` while a check
  runs; `rvictl -x <udid>` when done. Read a capture with
  `tcpdump -nr "$S_DIR/<check>.pcap" '<filter>'`.
- The phone's own addresses (Settings, Wi-Fi, the network's (i); Settings,
  Cellular for the cellular one), the bench entry exits' addresses, and the
  API's addresses for this build: for beta, `185.146.232.126` and
  `2a06:1700:0:909::f6a6:7e98` (the baked ones), both on port 443.
- The extension's saved addresses, copied off the phone (a build installed
  from Xcode): `xcrun devicectl device copy from --device <udid>
  --domain-type appGroupDataContainer --domain-identifier
  group.com.warrenbrowse.vpn.beta --source warren-outside-addresses
  --destination "$S_DIR/addresses"`. Each line is `host address
  unix-seconds`: an address a TLS handshake for that host proved, and when.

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
    API endpoints (one IPv4, one IPv6), then what the start-time lookup
    returned, which is dialled only once no proven or baked address takes a
    connection. Setup: a bench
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

## Before merge: the phone list

Every check below must pass on a phone before this branch merges. Each names
what to capture; in every capture, the extension's requests outside the
tunnel go only to the API's addresses (and `itunes.apple.com` for the version
check), on port 443.

14. **Proofs are written after a first connect.** Delete the app, install
    this build, log in, connect, browse for a minute (a list read and a token
    refresh happen within it). Copy the saved addresses. Expected: one or
    more lines for the API host, each an address of the API (the baked ones
    above, or another the host publishes) with a time within the last few
    minutes; no line for any other address; no address starting with
    `64:ff9b:`.

15. **The start-time query leaves on the physical interface, at every
    start.** Capture `port 53` while connecting. Expected: queries for the
    API host, A and AAAA both, and for `itunes.apple.com`, from the phone's
    Wi-Fi address to the network's resolver, before the first packet to the
    entry exit. Disconnect and connect again within 10 s. Expected: the same
    queries again. If the second start sends none, the system answered from
    its cache: write that in the report (check 13b depends on it).

16. **No DNS for the API host after the freeze.** Capture for 10 minutes
    while connected, with a drain of the serving exit in the middle (it makes
    the extension read the list) and a token refresh. Expected: no query for
    the API host from the phone's physical addresses after the start, and on
    the bench entry's DNS forwarder log, no query for the API host from this
    session except one Safari makes if it was used. The extension's
    connections to the API keep going to the addresses of check 14.

17. **An IPv6-only network, and a Wi-Fi to cellular handover.** a. Share
    the Mac's connection as an IPv6-only network (System Settings, General,
    Sharing, Internet Sharing, with Option held: "Create NAT64 Network"),
    join it, delete and reinstall the app (nothing proven), connect. Expected:
    connected; the capture shows the extension's API connections to the baked
    IPv6 address `[2a06:1700:0:909::f6a6:7e98]:443` and to no `64:ff9b::`
    address; check 14's file then holds that IPv6 address and no `64:ff9b:`
    line. b. On ordinary Wi-Fi, connected, with cellular data on, turn Wi-Fi
    off. Expected: connected again on cellular within about 10 s; the next
    list read and token refresh succeed (the log shows no two read failures
    in a row); the capture shows the extension's API connections leaving on
    the cellular address to the same API addresses.

18. **The bench drain, the notice and the return.** Checks 3 and 4, with a
    capture running. Expected, beyond those checks: nothing leaves the
    phone's physical addresses but packets to the entry exits, to the API's
    addresses, and the start-time queries of check 15.

19. **Stops.** Checks 10 and 11. Then redo check 11 twice more, stopping the
    tunnel each time from Settings, VPN instead of the app, then by turning on
    another VPN profile. Expected: each of the three stops ends the way back
    (connected on `B1` at once after the undrain, no notice). Then redo check
    3 up to the notice and lock the phone until the system stops the tunnel
    for sleep (or toggle airplane mode on and off): expected, the next start
    keeps the hold (the notice comes back, the return waits for the hold).

20. **Restarts send nothing outside the tunnel.** With a capture running and
    Safari reloading a page every few seconds, cause three restarts: a
    refusal (check 2), a directory refresh (publish a new directory
    generation on the bench), and a Wi-Fi off and on. Expected:
    `tcpdump -nr "$S_DIR/restarts.pcap" 'not host <entry> and not host
    185.146.232.126 and not host 2a06:1700:0:909::f6a6:7e98 and not port 53'`
    shows no packet from the phone's physical addresses, apart from Apple's
    own services (push on 5223, `*.apple.com`), which iOS may send outside
    any VPN: list each such destination in the report.

21. **Low Power Mode.** Turn Low Power Mode on, connect on `A1` with `A` pinned,
    drain `A1`, force a redial. Expected: as check 2, connected on `A2`
    within about 10 s, and the log shows the list reads on the same schedule
    as with Low Power Mode off.

22. **A start before the first unlock reaches the API at a baked address.**
    Connected through the app (which arms the on-demand rule), restart the
    phone and do not unlock it. Expected: the tunnel starts on its own; the
    bench entry's log shows this wallet's session established before the
    time of the first unlock; the bench API's access log shows the phone's
    requests on the baked address. If the Mac cannot capture before the
    first unlock (rvictl needs the phone trusted and may refuse while it is
    locked), rely on those two server logs and note it.

23. **A day without a crash.** Use the phone for 24 hours, connected, moving
    between networks. Then copy its crash logs:
    `xcrun devicectl device copy from --device <udid> --domain-type
    systemCrashLogs --source / --destination "$S_DIR/crashes"`. Expected: no
    crash and no `JetsamEvent` report naming `PacketTunnel` or the app,
    dated within the day.

Clean up: undrain every bench exit, and leave the bench list as it was found.
