# Custom exit bench: the whole daemon against a real self-hosted exit

Three containers on one machine, nothing touching the host's network: a real
`warrenguard serve` exit, deployed with the forwarding, NAT and resolver an
operator adds, and the Linux daemon of this tree, built for beta, that mints a
wallet, is pointed at that exit and connects. It checks what unit tests cannot:
the tunnel comes up through the TUN, the routes and the firewall, DNS resolves
through the exit's gateway, HTTPS answers, and the direct path stays blocked. A
run takes about three minutes once the build cache is warm.

It found the two defects of 2026-12-10: every session to a custom exit refused
for want of a Warren token (`NoSessionToken(AllRefused)`), and the exit shown
under a key-derived name with an empty location instead of the name typed in
its form.

## Run it

The sources are copied under `$HOME`: colima shares only the home directory
with containers, so a bind mount from `/tmp` (a worktree there included)
arrives empty. Copy each sibling with its own `target/` left out (an exclude
anchored at the repo name); the scripts are mounted from that copy.

```sh
BENCH=~/.warren/custom-exit-bench
mkdir -p "$BENCH/src" "$BENCH/out"
for repo in warren-app warrenguard warren-sdk-rs warren-contract; do
  rsync -a --exclude="/$repo/target" "<workspace>/$repo" "$BENCH/src"
done
S="$BENCH/src/warren-app/scripts/dev/custom-exit-bench"

docker network create cexit-net
docker run --rm -v "$BENCH/src:/src:ro" -v "$S/build.sh:/build.sh:ro" \
  -v cexit-target:/target -v cexit-registry:/usr/local/cargo/registry \
  rust:1.100 bash /build.sh
docker run -d --name cexit-serve --network cexit-net --cap-add NET_ADMIN \
  --device /dev/net/tun --sysctl net.ipv4.ip_forward=1 \
  -v cexit-target:/target -v "$S/serve.sh:/serve.sh:ro" rust:1.100 bash /serve.sh
docker run --rm --network cexit-net --cap-add NET_ADMIN --device /dev/net/tun \
  -v cexit-target:/target -v "$BENCH/out:/out" -v "$S/connect.sh:/run.sh:ro" \
  rust:1.100 bash /run.sh cexit-serve
```

A passing run prints `Connected`, the relay named `bench`, a route to
`1.1.1.1` through `tun0`, `nameserver 10.66.0.1`, the addresses of
`example.com`, `https 200`, and a direct curl that fails with exit code 7. The
exit side confirms it: `docker exec cexit-serve iptables -t nat -L POSTROUTING
-v -n` counts the tunnel's connections and `/target/dnsmasq.log` in the volume
holds the tunnel's queries. The daemon logs land in `$BENCH/out`.

## What it costs, and the teardown

Each run creates a wallet on the beta backend, and `account create` asks for
its beta access, so it joins the launch cohort like any beta account (the
`warren-launch-announcement` skill says what that costs). Errors about cgroups,
`src_valid_mark`, `arp_ignore` and D-Bus in the daemon log come from the
container, which has no systemd and a read-only `/proc/sys`.

```sh
docker rm -f cexit-serve
docker network rm cexit-net
docker volume rm cexit-target cexit-registry
```
