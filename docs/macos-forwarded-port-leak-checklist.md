# macOS: an excluded application on a forwarded port, the live check

The split tunnel on macOS rewrites an excluded application's packets to the
physical address and sends them out of the physical interface. Without the
fix, an excluded application listening on every address answered a forwarded
port from the user's real address, and in include-only mode the kernel's own
answers to tunnelled traffic (a reset, an ICMP error) left the same way. The
fix (`talpid-core/src/split_tunnel/macos/forwarded.rs`, and
`kernel_answer_decision` in `tun.rs`) drops, on the physical path, a packet
carrying the tunnel address that answers from a forwarded port, every later
fragment of such a packet, an ICMP or ICMPv6 error and an authentication
header, and sends the kernel's packets carrying the tunnel address back into
the tunnel.

Run this on a Mac with a beta build and a live tunnel, never on the
development Mac that runs the agents. Run every check twice: once on a build
of `main` without the fix (the red run, where the leak must show), then on a
build of this branch (where it must not). A check whose red run shows no leak
decides nothing: report it as such. Checks 6 and 7 are non-regression
checks, where `main` is already right, so the red-run rule does not apply to
them; check 8 is decided by its file part only.

## Setup

- Port forwarding on: a UDP rule with internal port `P`, a TCP rule with
  internal port `Q` (both below 49152), and an auto UDP rule. Note the
  external port the app shows for each: `EP`, `EQ`, and `E` for the auto rule.
- `socat` on the Mac (`brew install socat`), and an outside host `OUT` with
  `socat` and `iperf3`.
- On the Mac, for the whole session, in a scratch directory made with
  `mktemp -d` (absolute paths below use `$S` for it):
  `sudo tcpdump -ni en0 -w "$S/en0.pcap"` (replace `en0` with the interface
  `route -n get default` names).
- The daemon log: `/var/log/warren-vpn-beta/daemon.log` for a beta build. The
  drops are logged at trace level only, so the capture is the verdict.
- The tunnel address: `ifconfig | grep 10.66`.

"Leak": in `$S/en0.pcap`, a packet toward `OUT` from port `P`, `Q` or `E`, or
an ICMP error, or a TCP reset toward `OUT`, whatever its source address. Read
it with `tcpdump -nr "$S/en0.pcap" host <OUT>`.

## Checks in exclude mode

The listeners: `socat UDP4-RECVFROM:P,fork EXEC:cat` echoes UDP on `P`,
`socat TCP-LISTEN:Q,fork,reuseaddr EXEC:cat` echoes TCP on `Q`.

0. Positive control: run the UDP listener NOT excluded. From `OUT`:
   `echo hello | socat - UDP4:<exit public IP>:EP`. Expected: `hello` comes
   back on `OUT`, through the exit. If it does not, port forwarding is not
   working and nothing below decides anything.
1. Idle: run the UDP listener excluded (exclude Terminal, or the `socat`
   binary), and repeat the send of check 0. Expected: nothing comes back on
   `OUT`, and no leak. Red run: the answer leaves `en0`.
2. During a download: on `OUT`, `iperf3 -s`; on the Mac, a tunnelled (not
   excluded) `iperf3 -c <OUT> -R -t 60`. Repeat check 1 meanwhile.
3. IPv6 (needs an exit that hands out an IPv6 tunnel address): repeat check 1
   with `socat UDP6-RECVFROM:P,fork EXEC:cat` and an IPv6 send from `OUT`.
4. A 3 000-byte reply: excluded `socat UDP4-RECVFROM:P,fork SYSTEM:'head -c 3000 /dev/zero'`;
   send one datagram from `OUT`. Expected: no fragment of the reply on `en0`.
5. An auto rule: the excluded UDP listener on `E`, send to `E` from `OUT`.
   Expected: no leak. Then read the kept set:
   `sudo ls -l /Library/Caches/warren-vpn-beta/forwarded-ports` must show
   `-rw-------` and `root`, and `sudo cat` of it a line `u E <expiry>`, the
   expiry a Unix time less than two hours ahead.
6. Closed ports, a non-regression check: stop the listeners. From `OUT`, open
   a TCP connection to `EQ` (`socat - TCP4:<exit IP>:EQ`) and send a datagram
   to `EP`. Expected: no reset and no ICMP on `en0`. In exclude mode it
   cannot be red on `main`: the kernel's answers (pid 0) already went into
   the tunnel there. It guards that the fix did not change that.
7. A non-regression check, which the red-run rule does not apply to: an
   excluded 3 000-byte datagram from a port that is not forwarded: on
   `OUT`, `socat -u UDP4-RECV:9000 - | wc -c`; on the Mac, excluded,
   `head -c 3000 /dev/zero | socat -u - UDP4:<OUT>:9000`. Expected: 3000
   printed on `OUT`.
8. A removed rule: delete the rule for `P`. Removing a rule releases the
   mapping at the exit, so nothing is forwarded to `EP` afterwards, on `main`
   as on this branch: a send to `EP` decides nothing. Only the file part
   decides: read the kept set as in check 5, it still lists `P` with its
   expiry. Restart the daemon
   (`sudo launchctl kickstart -k system/com.warrenbrowse.vpn.beta.daemon`)
   and read it again: it still lists `P`, with the same expiry.
9. Sleep and wake the Mac, then repeat check 1. Reconnect onto another exit
   (needs a second exit; the tunnel address changes), then repeat check 1.
   Expected after each: no leak, excluded applications still reach the
   network, and no error in the daemon log.

## Checks in include-only mode

Checks 10 and 11 rest on one assumption that only their red runs settle:
that pktap attributes the packets the kernel sends on its own to pid 0. If
it gives -1 instead, they are Unknown and dropped, which is safe, and the
rule that sends them back into the tunnel never fires. A red run that shows
the reset or the ICMP error on `en0` from the Mac's real address means pid 0;
a red run that shows nothing means another pid. Record which it was.

10. Repeat check 6 with include-only mode on and Terminal not included.
    Expected: no reset and no ICMP on `en0`.
11. A kernel reset: include Terminal. The reset sent while the socket closes
    belongs to the included process and goes through the tunnel even on
    `main`; only the resets answering data that arrives after the socket is
    gone come from the kernel (pid 0). So make data keep arriving and ignore
    the close: on `OUT`, `yes | socat -t 30 - TCP-LISTEN:9001,reuseaddr`; on
    the Mac, `socat - TCP4:<OUT>:9001 > /dev/null`, then from another
    terminal `kill -9` that `socat`. Expected: no reset toward `OUT` on `en0`
    (the resets go through the tunnel). Red run: a reset toward `OUT` from
    the Mac's real address shows on `en0`.
12. A sanity check: with Terminal included and a browser not included (so
    outside the tunnel), reconnect, then load a page in each (from Terminal,
    `curl -sI https://example.com`). Expected: both reach the network.

## What to send back

`$S/en0.pcap`, the daemon log, the app version, the macOS version, and for
each check and each run (red, then fixed): passed or not, the time it ran,
and whether the check could run (IPv6, second exit), and for checks 10 and 11
whether the red run showed the kernel's answers as pid 0 or as another pid.
