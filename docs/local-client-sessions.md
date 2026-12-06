# Local client sessions beside the system tunnel

Status: **proposed**, an optional feature, off by default. Written
2026-12-05, rewritten 2026-12-06 after poka's review of pull request #20 and
the measurements of section 2, then after his second review the same day
(the destination under multihop, poka's own measurements, the bench and the
code slice). Nothing here is decided; it reopens part of
the 2026-09-29 decision ("kill switch unchanged", incident
`2026-09-29-connected-no-internet-sockets-opened-before-the-connect-hang-silently`)
and needs the owner's arbitration. It fixes no defect: the one that
started it is fixed by nesting (section 1). Whether it is worth building at
all is a measurement on a fast link (section 3).

## 1. Where it started, and what fixed it

A local Warren SDK client (`warren-proxy`, the extension's helper, any host
embedding `warren-sdk-rs`) runs its own Warren session as an unprivileged
process. While this app is connected, on macOS, a `warren-proxy` pinned to
the exit the app is connected to never came up: the app routes its own node
outside its tunnel (a `/32` via the physical interface) and passes that
address for root alone
(`tunnel_state_machine/backend_params.rs::relay_peers`,
`firewall/macos.rs::get_allow_relay_rule`), and the proxy's dial followed that
route (warren-workspace incident
`2026-12-05-a-multi-circuit-proxy-dials-the-exit-directly-...`).

warren-sdk-rs pull request #5 fixes it without this repository: while the
host routes through a Warren system tunnel, every dial and every
network-change rebind of a userland proxy is bound into that tunnel
(`IP_BOUND_IF` on macOS, `IP_UNICAST_IF` on Windows; Linux routing nests on
its own). The proxy reaches the app's own node inside the app's tunnel, like
any other.

## 2. Measured (2026-12-06, macOS, beta app, `single` proxies)

Every proxy binary ran from a path the host's application firewall allowed,
so no time includes a person's click, and **every one with
`WARREN_TUNNEL_INITIAL_MTU=1200` in its environment**, as a supervisor that
sees a system VPN gives it. Probes are HTTPS requests through the proxy's
HTTP CONNECT port, one per second.

| Scenario | 0.2.0 (before) | with warren-sdk-rs #5 |
|---|---|---|
| App on Paris, proxy on Paris | `/healthz` 503 for 63 s | up in 2 s, egress FR |
| App on Paris, proxy on Falkenstein | up in 2 s | up in 2 s |
| App switches Paris, Falkenstein, Paris under live proxies on both | (first-dial fix only) the Falkenstein proxy loses 20 to 45 s when the app moves onto its exit | 0 failed probes of 65 on each, no redial |
| App disconnects, then reconnects, under live proxies (MTU 1200 from the start) | Falkenstein: 1 failed probe; Paris, started while the app was on Paris: never up, even once the app is gone | Falkenstein: 2 failed probes; Paris: 3 failed probes |

What these answer of the review:

- **A live proxy survives the app's changes.** Connect, disconnect and exit
  switches cost 0 to 3 failed one-second probes, no redial (poka's point 1,
  his own scenario S4 on a VM: one request lost over 6 s). The 2026-12-05
  version of this page claimed the opposite: it was wrong.
- **The app's own node is reachable through the app's tunnel**, QUIC
  included, once the dial is bound into it (point 7; on Linux the bench
  already showed it, point 2). The 2026-12-05 version set nesting aside on a
  TCP connect: wrong too.
- **Without that variable a nested dial may not come up.** poka, the same
  day, in a macOS 26 VM (beta app 1.1.65, the app's tunnel interface at MTU
  1280, the proxy run by an unprivileged account with a default
  environment): a cold start beside the connected app was not healthy after
  45 s in 8 cells of 12 and took 14 to 24 s in the other 4, the client
  profile sending 1280-byte datagrams the app's interface refuses. The fourth
  commit of warren-sdk-rs #5 (`2c44710`) starts every dial carried inside
  the system tunnel at 1200 bytes: 12 cells of 12 healthy in 1 s, 4 `multi`
  circuits in 2 s at most, with no variable. The rows above had the
  variable, which is why this machine never showed it.
- **Nesting divides throughput by three on poka's VM.** The app's tunnel
  alone carries 2.6 to 2.8 MB/s; a proxy with the app off, 12 downloads of
  10 MB, 1.9 to 2.8 MB/s, median 2.5; a nested proxy, 42 downloads of 10 MB,
  0.21 to 2.4 MB/s, median 0.79, 29 of them under 1 MB/s. The cause is not
  known; an unverified hypothesis is two stacked QUIC congestion controllers
  and their datagram queues. On this Mac's ~5 Mbit/s link two nested
  proxies moved 0.35 to 0.59 MB/s, and the link hid any cost. (A "direct"
  row measured here that night went through another local proxy inherited
  from the shell, and is discarded.)

## 3. The measurement that decides

Poka's numbers already exceed the rule below, but they add two things: the
cost a double encapsulation has by nature, and a defect of nesting. Nesting
is the path of every client that cannot reach the management socket, on
every system, so a throughput divided by three is fixed there first (poka
takes that diagnosis). The bench then measures what is left, which is the
only gain this proposal can claim.

`scripts/dev/bench-local-client-nesting.sh` measures six paths on one
machine: with the app connected to an exit SAME, the app's tunnel alone, a
proxy on SAME nested, a proxy on another exit nested; with the app
disconnected, the physical link, a proxy on SAME alone, a proxy on the other
exit alone. A proxy alone on the physical link is the data path a local
client session would take (one encapsulation, no 1200 MTU), so
`nested-same` against `alone-same` is the whole gain this proposal can bring.

It needs a link fast enough for the encapsulation to matter (hundreds of
Mbit/s), a `warren-proxy` with warren-sdk-rs #5 including `2c44710` (an
older build needs `--nested-mtu 1200`), and a wallet nothing else uses
during the run. A download that did not complete is left out of a median,
and the table says how many were kept. Proposed rule, applied once nesting's
own defect is fixed: under 15 % of throughput and 20 ms of request time
lost, nesting stays the only mechanism and this page closes.

## 4. The proposal, if the measurement calls for it

**One local client session may be a Warren session of its own, beside the
app's, when both sides opt in; nesting stays the default and the fallback in
every other case.**

- **Off by default, twice.** The SDK asks only when its host enables it (an
  option of the supervised proxy, `WARREN_LOCAL_SESSION=prefer`), and the
  daemon grants only while its owner enabled "local client sessions" in the
  settings, shown with the live grants (point 4).
- **Fallback to nesting.** A management socket the client cannot reach
  (another account, a container, a sandboxed helper: point 3), a daemon that
  does not know the call, a refusal, an expired lease: the client dials
  nested, as it does today (point 8). The feature can only remove nesting's
  cost, never reachability.
- **The app's posture wins.** No grant in lockdown mode, where the owner
  expects zero packets outside the tunnel, nor while the app runs multihop:
  the ISP then sees the app's entry alone, and a direct flow to any other
  verified relay would show a node the owner reaches only through that entry
  (poka's second review). A grant carries the transport the app itself uses
  right now, so when the app fell back to the TLS/TCP carrier because UDP is
  filtered, the local session uses it too, and a QUIC flow never shows what
  the app hides (point 4).

### 4.1 A grant

| Field | Taken from | Why |
|---|---|---|
| caller | the management connection (`getpeereid`, `SO_PEERCRED`, the pipe token), never the request | the request cannot speak for another account |
| local port | the request: the client binds its socket first | names one socket |
| destination | the request, checked against the relay endpoints the daemon itself verified | a pass reaches Warren listeners only, never an arbitrary host |
| transport | the app's current carrier, UDP for QUIC or TCP for `:443/tcp`, never the request | no other protocol to that address: the transport shows nothing the app's own flow does not (the destination is bounded by the multihop refusal above) |
| address family | the destination: IPv4 and IPv6 alike | point 5 |
| lease | the daemon, 60 s, renewed by the client every 20 s | a dead client's pass lapses on its own |

The request is a **class 2** RPC (it changes the firewall): the wallet's
owner and administrators only (`docs/security.md`, "Who may use the
management interface"). A caller holds at most 5 live grants, the sessions a
wallet holds at once (point 5).

### 4.2 Enforcement

The client binds its socket to the physical interface itself, with the
`SocketBypass` the SDK already has (`BoundIf` on macOS, `UnicastIf` on
Windows): no `route-to` and no gateway to rewrite on a network change
(points 5 and 6). The daemon only opens the firewall for that one flow:

- **macOS**: `pass out quick on <physical if> proto <udp|tcp> from any port
  <local port> to <relay> port <relay port> user <uid> keep state`, ahead of
  the drop rules. A revocation removes the rule **and** kills its state
  (`kill_state`, `firewall/macos.rs`): a `keep state` rule removed alone
  leaves its flow alive (point 5).
- **Linux**: an nftables accept on `meta skuid <uid> <proto> sport <port>
  ip[6] daddr <relay> dport <relay port>`, plus a conntrack delete on
  revocation. An unprivileged socket cannot set the fwmark that escapes the
  app's routing, so the daemon adds an `ip rule` for `uidrange <uid>-<uid>
  sport <port>` to the main table. Assumption: not tried against the app's
  fwmark rules.
- **Windows**: a WFP permit on the client's application id, local port and
  remote address and port, beside the daemon's own (`relay_peers` already
  scopes by executable there).

### 4.3 What it keeps from the 2026-09-29 decision

That review refused to open the next hop to every uid because "a web page's
`fetch` could send a flow the page controls to the entry from the real
address". A grant opens one source port of one account to one Warren
listener, on the app's own transport, at the request of a process that holds
the management socket's class 2, and only while the owner enabled it.

What remains, stated plainly:

- **Another program of the same account** can request a grant: one flow from
  the real address to a Warren listener, which tells an observer no more than
  the app's own tunnel does.
- **A port reused** between the client closing its socket and the lease
  lapsing (at most 60 s) lets a program that binds that port reach the same
  listener. The client releases its grant when it closes; the window is the
  crash case.
- **The ISP sees one more flow to a Warren node** per local session, where a
  nested session hides inside the app's.

## 5. Poka's review, point by point

| Point (2026-12-05) | Answer |
|---|---|
| 1. A connected proxy survives the app's changes | Confirmed on macOS (section 2); the claim is gone. |
| 2. Linux reaches the same node through the tunnel | macOS too, once the dial is bound (section 1). |
| 3. Containers, other accounts, sandboxed helpers cannot reach the socket | Nesting is the default and the fallback; the feature is optional on top (section 4). |
| 4. Posture: QUIC beside a TCP carrier, lockdown | Off by default twice, refused in lockdown and under multihop, the app's transport (section 4). |
| 5. No cap, `keep state` survives, `route-to` rewritten, no IPv6 | 5 grants per caller, `kill_state`, no `route-to`, both families (4.1, 4.2). |
| 6. The SDK already binds sockets | The client binds, the daemon only opens (4.2). |
| 7. Alternatives set aside without measurement | Nesting measured (section 2); app routing still not measured (section 6). |
| 8. A new coupling | Clean fallback to nesting on every failure (section 4). |

## 6. Alternatives

- **Nesting** (warren-sdk-rs #5): the default, measured in section 2. Its
  remaining cost is the subject of section 3.
- **Stand aside** (the extension's way since 2026-09-29): the client gives up
  its own session and uses the app's. Right for a browser that only wants
  "through Warren"; wrong for a client that must leave by a given exit.
- **App routing, "Outside the VPN" for the client's executable**: it
  identifies an executable, not a session, persists a user-visible rule, and
  an excluded app's flows to the app's own node meet the same `/32` route and
  root-only pass. Not measured; nesting now binds a proxy back into the tunnel
  even when excluded, so it would need its own opt-out.
- **Open the next hop to every uid** (`AllowedClients::All`): the hole the
  2026-09-29 review closed.

## 7. Open questions

1. Is a grant honoured in the error and blocked states? Proposed: no; there
   the client nests, and nesting fails closed with the app.
2. Where the request's wire format lives so the SDK does not depend on this
   repository: proposed in warren-contract, served by the daemon on its
   management socket.
3. The SDK option's name and its place among the supervised proxy's options.

## 8. Code on the proposal branch

`talpid-types::net::local_client::admit`: the admission of a grant request,
pure and platform-free, aligned on 4.1 (the second review): the caller from
the connection; refused in lockdown, under multihop, and past
`MAX_GRANTS_PER_CALLER` (5) live grants; the local port; the transport taken
from the app's carrier (`AppPosture`), never from the request; the
destination, IPv4 or IPv6, against the relay endpoints the daemon verified
on that transport. Nothing calls it yet: the firewall rules, the RPC and
the SDK client come after the arbitration, and it ships with its caller,
not before.
