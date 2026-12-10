#!/bin/bash
# Runs inside a throwaway Linux container (see README.md): a self-hosted exit
# deployed the way an operator would, `warrenguard serve` plus the three things
# the serve CLI leaves to its deployer, IP forwarding (the container's sysctl),
# NAT for the tunnel subnet and a resolver on the tunnel gateway, which is where
# the app sends its DNS. The seed and the exit id are fresh random values that
# live only in this container's /tmp.
set -euo pipefail
apt-get update -qq
apt-get install -y -qq iptables dnsmasq iproute2 >/dev/null
umask 077
od -An -tx1 -N32 /dev/urandom | tr -d ' \n' > /tmp/seed
exit_id=$(od -An -tx1 -N16 /dev/urandom | tr -d ' \n')
umask 022
# The output carries the exit string, read by the client container from the
# shared volume.
/target/wg/debug/warrenguard serve --listen 0.0.0.0:4433 --allow-open-exit --seed-file /tmp/seed --multihop-exit-id "$exit_id" > /target/serve.out 2>&1 &
serve_pid=$!
for _ in $(seq 1 60); do
  ip -4 -o addr show | grep -q 'inet 10.66.0.1/' && break
  sleep 1
done
iptables -t nat -A POSTROUTING -s 10.66.0.0/24 -o eth0 -j MASQUERADE
dnsmasq --listen-address=10.66.0.1 --bind-interfaces --log-queries --log-facility=/target/dnsmasq.log
echo "exit ready"
wait "$serve_pid"
