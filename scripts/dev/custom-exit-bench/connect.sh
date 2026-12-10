#!/bin/bash
# Runs inside a throwaway Linux container (see README.md): the beta daemon
# mints a fresh wallet, is pointed at the exit of serve.sh through
# settings.json (the CLI has no custom exit command; the desktop app writes the
# same field over gRPC), connects, and checks that routes, DNS and HTTPS go
# through the tunnel while the direct path stays blocked.
# Argument: the host name of the serve container.
set -uo pipefail
apt-get update -qq
apt-get install -y -qq libdbus-1-3 libmnl0 libnftnl11 iproute2 curl jq dnsutils >/dev/null
export WARREN_SETTINGS_DIR=/w/settings WARREN_CACHE_DIR=/w/cache WARREN_LOG_DIR=/w/log WARREN_RPC_SOCKET_PATH=/w/rpc.sock WARREN_RESOURCE_DIR=/w/res
mkdir -p /w/settings /w/cache /w/log /w/res
B=/target/app/debug
serve_ip=$(getent hosts "$1" | awk '{print $1}')
for _ in $(seq 1 60); do
  grep -q '^exit string' /target/serve.out && break
  sleep 1
done
exit_string=$(awk '/^exit string/{print $3}' /target/serve.out)
[ -n "$exit_string" ] || { echo "no exit string from serve"; exit 1; }

run_daemon() {
  "$B/warren-daemon" -vv --disable-log-to-file > "/out/daemon-$1.log" 2>&1 &
  daemon_pid=$!
  for _ in $(seq 1 60); do
    [ -S /w/rpc.sock ] && return 0
    sleep 1
  done
  echo "daemon $1 never opened its socket"
  return 1
}

echo "== a fresh beta wallet"
run_daemon mint || exit 1
"$B/warren" account create | grep -v '^Address'
kill -TERM "$daemon_pid"
wait "$daemon_pid"
rm -f /w/rpc.sock

echo "== the custom exit, written into settings.json"
jq --arg ep "$serve_ip:4433" --arg es "$exit_string" '.warren_custom_exit = {enabled: true, endpoint: $ep, pubkey_hex: "", x25519_multihop_pubkey_hex: "", exit_id_hex: "", cover_domain: null, label: "bench", exit_string: $es}' /w/settings/settings.json > /w/settings.new
mv /w/settings.new /w/settings/settings.json

echo "== connect"
run_daemon connect || exit 1
timeout 120 "$B/warren" connect -w
echo "connect exit code $?"
"$B/warren" status -v
ip route get 1.1.1.1
cat /etc/resolv.conf
echo "== DNS through the tunnel"
timeout 20 getent hosts example.com
echo "getent exit code $?"
echo "== HTTPS through the tunnel"
curl -sS -o /dev/null -w 'https %{http_code}\n' --max-time 20 https://example.com
echo "curl exit code $?"
echo "== the direct path stays blocked"
curl -sS -o /dev/null -w 'direct %{http_code}\n' --max-time 8 --interface eth0 https://1.1.1.1
echo "direct curl exit code $? (7 expected)"
timeout 60 "$B/warren" disconnect -w
kill -TERM "$daemon_pid"
wait "$daemon_pid"
