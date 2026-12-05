# Local client sessions beside the system tunnel

Status: **proposed** (2026-12-05). Nothing here is decided. It reopens part of
the 2026-09-29 decision ("kill switch unchanged", incident
`2026-09-29-connected-no-internet-sockets-opened-before-the-connect-hang-silently`),
so it needs the owner's arbitration before any of it ships. Code on the
proposal branch: section 7.

## 1. The problem

A local Warren SDK client (`warren-proxy`, the extension's helper, any host
embedding `warren-sdk-rs`) runs its own Warren session as an unprivileged
process. While this app is connected, that session can only exist **inside**
the app's tunnel:

- the default route is the app's tunnel, so the client's QUIC to any relay is
  nested: carried a second time, at a 1200-byte MTU, and torn down or
  restarted whenever the app's tunnel changes;
- the app's own next hop is routed outside the tunnel (a `/32` via the
  physical interface) and passed by pf **for root alone**
  (`tunnel_state_machine/backend_params.rs::relay_peers`,
  `firewall/macos.rs::get_allow_relay_rule`). A client whose session needs
  that relay, as its exit or its entry, is dropped there and never comes up.

So the same client behaves differently depending on which exit the app happens
to use. Seen on 2026-12-05: a `warren-proxy` pinned to the exit the app was
connected to stayed at `/healthz` 503 for as long as it ran, while proxies to
other exits worked nested (warren-workspace incident
`2026-12-05-a-multi-circuit-proxy-dials-the-exit-directly-...`).

## 2. The proposal

**One local client session is one Warren session of its own, beside the app's,
never inside it**, whatever exit either uses. The client asks the daemon, over
the management socket, for a narrow pass for the one flow it is about to open;
the daemon checks the request and installs it in the kill switch for as long
as the client renews it.

A grant is exactly:

| field | taken from | why |
|---|---|---|
| uid (Windows: the client's executable and user SID) | the management connection (`getpeereid`, `SO_PEERCRED`, the pipe token), never the request | the request cannot speak for another account |
| local port | the request: the client binds its socket first | names one socket: a browser or another program cannot pick that source port |
| destination | the request, checked against the relays and directory nodes the daemon itself verified | the pass reaches Warren nodes only, never an arbitrary host |
| protocol | the destination's listener (UDP for QUIC, TCP for the `:443/tcp` carrier) | no other protocol to that address |
| lease | the daemon, 60 s, renewed by the client every 20 s | a dead client's pass lapses on its own |

The request is a **class 2** RPC (it changes the firewall), so only the
wallet's owner and administrators may make it (`docs/security.md`, "Who may use
the management interface"). A web page never reaches the management socket.

The daemon turns each grant into, per platform:

- **macOS**: `pass out quick route-to (<physical if> <gateway>) proto udp
  from any port <local port> to <relay> port <relay port> user <uid> keep
  state`, ahead of the drop rules. `route-to` sends the flow out of the tunnel
  without the client binding an interface. pfctl-rs builds every part of it
  (`user`, a `from` endpoint with a port, `route_to`).
- **Linux**: an nftables accept on `meta skuid <uid> udp sport <port> ip daddr
  <relay> udp dport <relay port>`, and an `ip rule` with `uidrange <uid>-<uid>
  sport <port>` to the main table ahead of the tunnel's rules. Assumption:
  not yet tried against the app's fwmark rules.
- **Windows**: a WFP permit on the client's application id, local port and
  remote address and port, beside the daemon's own (`relay_peers` already
  scopes by executable there). Routing: the client binds the physical adapter
  (`IP_UNICAST_IF`), as the helper's migration already does.

## 3. What it keeps from the 2026-09-29 decision

That review refused to open the next hop to every uid because "a web page's
`fetch` could send a flow the page controls to the entry from the real
address". A grant opens nothing to a uid as a whole: it opens one source port
of one account to one Warren listener, at the request of a process that holds
the management socket's class 2. A page can neither choose its source port
nor reach that socket.

What remains, stated plainly:

- **Another program of the same account** can request a grant too. It gains
  one flow from the real address to a Warren listener, which only tells an
  observer that this address talks to Warren, as the app's own tunnel already
  does. A program of the owner's account can already do worse.
- **A port reused** between the client closing its socket and the lease
  lapsing (at most 60 s) would let a program that binds that port reach the
  same Warren listener. Same bound as above. The client releases its grant
  when it closes, so the window is the crash case.
- **The ISP sees one more flow to a Warren node** per local session. Today
  the nested session is hidden inside the app's.

## 4. Alternatives set aside

- **Open the next hop to every uid** (`AllowedClients::All`): the hole the
  2026-09-29 review closed.
- **Always nest** (bind the client's socket to the app's tunnel, as the
  helper's `MigrationPolicy::nest` does): uniform, but every local session pays
  the double encapsulation and the 1200 MTU, restarts with every change of the
  app's tunnel (the downstream proxy supervisor restarts every proxy on each
  such change, and each restart spends one of the wallet's five session
  tokens), and a session whose exit is the app's own exit has to cross that
  exit to reach its own address. A TCP connect to that address through the
  app's tunnel got no answer (2026-12-05); QUIC was not measured.
- **Stand aside** (the extension's way since 2026-09-29): the client gives up
  its own session and uses the app's. Right for a browser that only wants
  "through Warren"; wrong for a client that must leave by a given exit.
- **App routing, "Outside the VPN" for the client's executable**: it
  identifies an executable, not a session, persists a user-visible rule, and
  an excluded app's flows to the app's own next hop meet the same `/32` route
  and root-only pass. Not measured.
- **Multi-hop through an entry** (warren-sdk-rs PR #4, shipped for `multi`
  regardless): avoids the dead relay as long as the entry is not the app's own
  next hop, and keeps every cost of nesting.

## 5. Lifecycle

- The client binds its socket, requests the grant, dials. A rebind (QUIC
  migration, a new socket after a failure) is a new grant; the old one is
  released.
- A failover to another relay is a grant per relay.
- The daemon drops every grant of a client whose management connection
  closes, at lease expiry, at a disconnect, and at its own restart; it
  re-applies the live ones whenever it reasserts its policy (a reloaded
  `pf.conf` included).
- While the daemon is stopped or disconnected without lockdown, nothing
  blocks the client and no grant is needed.

## 6. Open questions

1. Is a grant honoured in the error and blocked states, or only while
   Connecting and Connected? Proposed: in every state, since the client's
   session fails closed by itself and the grant names a Warren listener only.
2. A setting for the owner to refuse local client sessions? Proposed: on by
   default, shown in the GUI with the live grants.
3. Where the request's wire format lives so the SDK does not depend on this
   repository: proposed in warren-contract, served by the daemon on its
   management socket.
4. TCP carrier: the client must bind the TCP socket's source port before
   `connect`, which every platform allows.

## 7. First slice (proposal branch)

`talpid-types::net::local_client`: the admission of a grant request, pure and
platform-free (the caller's uid from the connection, the local port, the
destination against the verified relay endpoints, the protocol from the
listener), with its tests. The firewall rules, the RPC and the SDK client
come after the arbitration.
