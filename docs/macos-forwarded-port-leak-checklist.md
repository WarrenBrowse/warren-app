# macOS: an excluded application on a forwarded port, the live check

The split tunnel on macOS rewrites an excluded application's packets to the
physical address and sends them out of the physical interface. Before the fix
on this branch, an excluded application listening on every address answered a
forwarded port from the user's real address. The fix drops, on that path, a
packet carrying the tunnel address that answers from a forwarded port (a
rule's internal port, an auto rule's sticky or granted port), every later
fragment of such a packet, an ICMP or ICMPv6 error, and an authentication
header (`talpid-core/src/split_tunnel/macos/forwarded.rs`).

Run this on a Mac with a beta build and a live tunnel. Never on the
development Mac that runs the agents.

## Setup

- Port forwarding on, one UDP rule with internal port `P` (pick `P` below
  49152), one TCP rule with internal port `Q`, and one auto UDP rule. Note
  the external ports the app shows for each.
- An outside host you control (`OUT`), with `ncat` and `iperf3`.
- On the Mac, in one terminal for the whole session:
  `sudo tcpdump -ni en0 -w /tmp/en0.pcap` (replace `en0` with the physical
  interface: `route -n get default`).
- The daemon log, `/var/log/warren-vpn-beta/daemon.log` for a beta build
  (`warren-vpn` for prod). The drop itself is logged at trace level only, so
  the capture is the verdict.
- Find the tunnel address: `ifconfig | grep 10.66`.

"Leak" below means: a packet in `/tmp/en0.pcap` from the forwarded port (or an
ICMP error) toward `OUT`, whatever its source address.

## Checks, split tunnelling in exclude mode

1. Idle. Exclude Terminal (or the `ncat` binary). Run
   `ncat -u -l -k 0.0.0.0 P`. From `OUT`:
   `echo hello | ncat -u <exit public IP> <external port of P>`.
   Expected: the datagram reaches `ncat`, no answer appears on `OUT`, and no
   leak.
2. During a download: on `OUT`, `iperf3 -s`; on the Mac, a tunnelled
   (not excluded) `iperf3 -c <OUT> -R -t 60`. Repeat check 1 meanwhile.
3. IPv6, if the exit hands out an IPv6 tunnel address: repeat check 1 with
   `ncat -6`.
4. A 3 000-byte reply: on the Mac, `ncat -u -l -k 0.0.0.0 P -c 'head -c 3000 /dev/zero'`;
   send one datagram from `OUT`. Expected: no fragment of the reply on `en0`.
5. An auto rule: bind the excluded `ncat -u -l -k 0.0.0.0 E` on the external
   port `E` the app shows for the auto rule, and repeat check 1 toward `E`.
6. Closed ports: stop the `ncat` listeners. From `OUT`, send a SYN to the
   external port of `Q` (`ncat <exit IP> <port>`) and a datagram to the
   external port of `P`. Expected: no RST and no ICMP on `en0`.
7. An excluded 3 000-byte datagram from a port that is not forwarded: on the
   Mac, excluded, `head -c 3000 /dev/zero | ncat -u <OUT> 9000`; on `OUT`,
   `ncat -u -l 9000 | wc -c` prints 3000. Expected: delivered whole.
8. A removed rule: delete the rule for `P`, then within the hour repeat
   check 1 against its old external port if the exit still forwards it.
   Expected: no leak. Then restart the daemon
   (`sudo launchctl kickstart -k system/com.warrenbrowse.vpn.beta.daemon`
   for a beta build) and repeat.
   Expected: no leak.
9. Sleep and wake the Mac, then repeat check 1. Reconnect onto another exit
   (a new tunnel address), then repeat check 1. Expected after each: no leak,
   excluded applications still reach the network, and no error in the daemon
   log.

## Checks, split tunnelling in include-only mode

10. Repeat check 6 with include-only mode on and Terminal not included.
    Expected: no RST and no ICMP on `en0`.

## What to send back

`/tmp/en0.pcap`, the daemon log, the app version, the macOS version, and
for each check: passed or not, with the time it ran.
