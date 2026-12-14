#!/usr/bin/env bash
#
# Updates a CONNECTED Linux install from one release to another the way the
# app's Update button does, and fails unless the host has its egress back
# through the tunnel within a stated bound, with nothing on the physical
# interface outside the tunnel and the API endpoint meanwhile.
#
# An in-app update while connected once left every Linux host with no network
# until the user pressed Disconnect, and no check looked at that path: the
# package removed the persisted API address, the new daemon started behind the
# update's restart lockdown and could reach neither DNS nor the API
# (incidents/2026-12-05-an-in-app-update-while-connected-leaves-the-linux-host-
# blocked-until-a-disconnect.md in the workspace). This is the check that finds
# it in minutes. The release procedure requires it (docs/RUNBOOK-RELEASE.md).
#
# It changes the machine's firewall, routes and installed packages, so it runs
# in a throwaway VM, never on a workstation. On a Mac:
#
#   limactl create --tty=false --name=upd --memory=2 --cpus=2 --disk=12 \
#       --mount-none template://debian-13 && limactl start upd
#   limactl copy <previous>.deb <candidate>.deb this-script upd:/tmp/
#   limactl shell upd -- env -u HTTPS_PROXY -u https_proxy -u HTTP_PROXY \
#       -u http_proxy -u ALL_PROXY -u all_proxy \
#       WARREN_MNEMONIC="$(cat <wallet file>)" \
#       bash /tmp/check-update-while-connected.sh \
#       --from /tmp/<previous>.deb --to /tmp/<candidate>.deb --runs 5
#   limactl delete --force upd
#
# Lima copies the Mac's proxy variables into the VM, pointed at the Mac. Once
# the VM is connected its firewall rightly refuses the Mac's address, so every
# egress probe fails and each run reads "no egress through the tunnel before
# the update" while the tunnel carries traffic. Hence the `env -u`. When the
# Mac itself egresses through an exit, keep the VM off that exit
# (`warren-beta relay set location <another country>`): its egress would then
# equal the host's own address, which the check counts as no egress.
#
# Options:
#   --from PKG       the release the host runs before the update (.deb). It is
#                    installed while disconnected before each run.
#   --to PKG         the candidate package, installed through a transient
#                    systemd unit exactly as the daemon's upgrade job runs it
#                    (mullvad-update/src/linux.rs, upgrade_script).
#   --to manifest    run the CLI's own `upgrade` instead: what the update
#                    channel serves, through the daemon's download, signature
#                    check and job. For validating a published release.
#   --runs N         repeat the update N times (default 1).
#   --bound SECONDS  the longest blackout: from the last egress through the
#                    tunnel before the swap to the first one after it
#                    (default 120). The package manager's own work before it
#                    seals the host is not an outage; the run waits for it up
#                    to 600 s more.
#   --out DIR        where the samples, captures and summary go
#                    (default a fresh directory under /tmp).
#   --cli NAME       the CLI (default warren-beta); the daemon unit, the API
#                    host and the package name follow from it.
#   --forget-address remove the stored API address before each update: the
#                    host whose daemon last started before its network, or
#                    behind its own kill switch, and so holds none.
#
# The wallet comes from WARREN_MNEMONIC, read only when the install is logged
# out, and is never printed. Use a fresh test wallet.
#
# Exit status: 0 every run passed, 1 a run failed, 2 bad usage.

set -uo pipefail

FROM=""
TO=""
RUNS=1
BOUND=120
OUT=""
CLI=warren-beta
FORGET=0

usage() {
    sed -n '/^# Options:/,/^# Exit status/p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

while [ $# -gt 0 ]; do
    case "$1" in
    --from) FROM="${2:-}" && shift 2 ;;
    --to) TO="${2:-}" && shift 2 ;;
    --runs) RUNS="${2:-}" && shift 2 ;;
    --bound) BOUND="${2:-}" && shift 2 ;;
    --out) OUT="${2:-}" && shift 2 ;;
    --cli) CLI="${2:-}" && shift 2 ;;
    --forget-address) FORGET=1 && shift ;;
    *) usage ;;
    esac
done
[ -n "$FROM" ] && [ -n "$TO" ] || usage
[ -f "$FROM" ] || { echo "no such package: $FROM" >&2; exit 2; }
[ "$TO" = manifest ] || [ -f "$TO" ] || { echo "no such package: $TO" >&2; exit 2; }
case "$RUNS$BOUND" in *[!0-9]*) usage ;; esac

case "$CLI" in
warren-beta)
    UNIT=warren-daemon-beta
    PACKAGE=warren-vpn-beta
    API_HOST=api.beta.warrenbrowse.com
    ;;
warren)
    UNIT=warren-daemon
    PACKAGE=warren-vpn
    API_HOST=api.warrenbrowse.com
    ;;
*) echo "unknown CLI $CLI" >&2 && exit 2 ;;
esac

for tool in jq tcpdump curl getent systemd-run python3; do
    command -v "$tool" > /dev/null || {
        echo "missing $tool (apt-get install -y jq tcpdump curl python3)" >&2
        exit 2
    }
done

OUT="${OUT:-$(mktemp -d /tmp/update-while-connected.XXXXXX)}"
mkdir -p "$OUT"
IFACE="$(ip -o route show default | awk '{print $5; exit}')"
FROM_VERSION="$(dpkg-deb -f "$FROM" Version)"
TO_VERSION="manifest"
[ "$TO" = manifest ] || TO_VERSION="$(dpkg-deb -f "$TO" Version)"

now() { date +%s.%N; }
installed_version() { dpkg-query -W -f='${Version}' "$PACKAGE" 2> /dev/null; }
state() { timeout 3 "$CLI" status --json 2> /dev/null | jq -r '.state // "none"' 2> /dev/null || echo none; }
egress() { curl -s -m 1 https://api.ipify.org 2> /dev/null; }

wait_for() { # wait_for <seconds> <command...>: poll once a second
    local deadline=$((SECONDS + $1))
    shift
    until "$@"; do
        [ "$SECONDS" -lt "$deadline" ] || return 1
        sleep 1
    done
}
connected() { [ "$(state)" = connected ]; }
daemon_answers() { timeout 3 "$CLI" status > /dev/null 2>&1; }

# The addresses a packet on the physical interface may go to while the tunnel
# is meant to carry everything: the exits of the signed list (the tunnel and
# its TCP fallback) and the API. Read once, with the network open.
"$CLI" disconnect --wait > /dev/null 2>&1 || true
curl -s -m 10 "https://$API_HOST/v1/exits" |
    jq -r '.nodes[].endpoints[].addr' > "$OUT/allowed-peers" || true
getent ahosts "$API_HOST" | awk '{print $1}' | sort -u >> "$OUT/allowed-peers"
[ -s "$OUT/allowed-peers" ] || { echo "could not read the exit list and the API address" >&2; exit 1; }
HOST_EGRESS="$(curl -s -m 10 https://api.ipify.org)"
[ -n "$HOST_EGRESS" ] || { echo "the host has no egress before the test" >&2; exit 1; }

# One prober per signal, each once a second with a timeout under a second, so
# a hung probe never stretches the cadence of the others.
probe_loop() { # probe_loop <name> <function>
    while :; do
        printf '%s %s\n' "$(now)" "$("$2" | tr ' \n' '_ ')" >> "$OUT/run$RUN.$1"
        sleep 1
    done
}
dns_probe() { timeout 1 getent hosts example.org > /dev/null 2>&1 && echo ok || echo none; }
egress_probe() { local e; e="$(egress)"; echo "${e:-none}"; }

run_update() {
    if [ "$TO" = manifest ]; then
        "$CLI" upgrade > "$OUT/run$RUN.upgrade.log" 2>&1 &
    else
        # The daemon's own upgrade job, started the same way: a transient unit
        # outside the daemon's cgroup, so stopping the daemon does not kill it.
        sudo systemd-run --unit="update-while-connected-$RUN-$$" --collect --quiet \
            /bin/sh -c "DEBIAN_FRONTEND=noninteractive apt-get install -y \
                -o DPkg::Lock::Timeout=600 -o Dpkg::Options::=--force-confold \
                --allow-downgrades '$TO' > '$OUT/run$RUN.upgrade.log' 2>&1"
    fi
}

summary="$OUT/summary.txt"
: > "$summary"
failed=0
RUN=0
while [ "$RUN" -lt "$RUNS" ]; do
    RUN=$((RUN + 1))
    echo "run $RUN: $FROM_VERSION -> $TO_VERSION" | tee -a "$summary"

    # The starting point, installed while disconnected so the previous run's
    # version cannot carry anything into this one.
    "$CLI" disconnect --wait > /dev/null 2>&1 || true
    if [ "$(installed_version)" != "$FROM_VERSION" ]; then
        sudo DEBIAN_FRONTEND=noninteractive apt-get install -y --allow-downgrades \
            "$FROM" > "$OUT/run$RUN.from-install.log" 2>&1 || {
            echo "  FAIL could not install $FROM" | tee -a "$summary"
            failed=1 && continue
        }
    fi
    wait_for 60 daemon_answers || { echo "  FAIL the daemon does not answer" | tee -a "$summary"; failed=1; continue; }
    # Read whole before matching: `grep -q` closing the pipe early fails the
    # pipeline under pipefail, which would read as logged out.
    account="$(timeout 10 "$CLI" account get 2> /dev/null)"
    if ! grep -q '^Address:' <<< "$account"; then
        [ -n "${WARREN_MNEMONIC:-}" ] || { echo "  FAIL logged out and WARREN_MNEMONIC is unset" | tee -a "$summary"; exit 1; }
        printf '%s\n' "$WARREN_MNEMONIC" | "$CLI" account login > /dev/null 2>&1
    fi
    timeout 90 "$CLI" connect --wait > /dev/null 2>&1
    if ! wait_for 60 connected; then
        echo "  FAIL $FROM_VERSION does not connect before the update" | tee -a "$summary"
        failed=1 && continue
    fi
    before="$(egress)"
    if [ -z "$before" ] || [ "$before" = "$HOST_EGRESS" ]; then
        echo "  FAIL no egress through the tunnel before the update" | tee -a "$summary"
        failed=1 && continue
    fi

    sudo tcpdump -i "$IFACE" -nn -U -w "$OUT/run$RUN.pcap" 'not tcp port 22' > /dev/null 2>&1 &
    sleep 2
    probe_loop state state &
    p1=$!
    probe_loop egress egress_probe &
    p2=$!
    probe_loop dns dns_probe &
    p3=$!
    sleep 3
    [ "$FORGET" -eq 0 ] || sudo rm -f "/var/cache/${PACKAGE}/api-ip-address.txt"
    t0="$(now)"
    run_update

    back=""
    while :; do
        elapsed="$(python3 -c "import sys; print(int(float(sys.argv[2]) - float(sys.argv[1])))" "$t0" "$(now)")"
        if [ "$(installed_version)" != "$FROM_VERSION" ] && connected; then
            e="$(egress)"
            if [ -n "$e" ] && [ "$e" != "$HOST_EGRESS" ] && [ "$(dns_probe)" = ok ]; then
                back="$elapsed"
                break
            fi
        fi
        [ "$elapsed" -lt $((BOUND + 600)) ] || break
        sleep 1
    done
    sleep 10
    kill "$p1" "$p2" "$p3" 2> /dev/null
    sudo pkill -INT -f "tcpdump -i $IFACE -nn -U -w $OUT/run$RUN.pcap"
    sleep 1

    # Packets outside the tunnel: anything this host sent on the physical
    # interface to a peer that is neither an exit nor the API, the link layer
    # (ARP, neighbour discovery, DHCP) the kill switch keeps on purpose aside.
    # Only what leaves counts: a host on the internet receives scans it never
    # answers.
    local_addrs="$(ip -o addr show dev "$IFACE" | awk '{split($4, a, "/"); printf "%s ", a[1]}')"
    outside="$(sudo tcpdump -nn -r "$OUT/run$RUN.pcap" 2> /dev/null | python3 -c '
import re, sys
allowed = set(open(sys.argv[1]).read().split())
local = set(sys.argv[2].split())
count = 0
for line in sys.stdin:
    if " ARP," in line or "ICMP6" in line or ".67 >" in line or ".68 >" in line:
        continue
    m = re.search(r"IP6? (\S+) > (\S+):", line)
    if not m:
        continue
    src, dst = (a.rsplit(".", 1)[0] for a in m.groups())
    if src not in local or dst in allowed:
        continue
    count += 1
    if count <= 5:
        sys.stderr.write("    outside: " + line)
print(count)
' "$OUT/allowed-peers" "$local_addrs" 2>> "$summary")"
    leaked="$(awk -v h="$HOST_EGRESS" '$2 == h' "$OUT/run$RUN.egress" | wc -l | tr -d ' ')"
    # The blackout, from the samples: the longest stretch between two egress
    # samples through the tunnel. A one-second probe can miss under load, so
    # it is the longest gap, not the first one, that is judged.
    blackout="$(python3 -c '
import sys
host = sys.argv[2]
rows = [line.split() for line in open(sys.argv[1])]
good = [float(r[0]) for r in rows if len(r) > 1 and r[1] not in ("none", host)]
if not good or (rows and float(rows[-1][0]) - good[-1] > 5):
    print("never")
else:
    print(round(max([b - a for a, b in zip(good, good[1:])] or [0])))
' "$OUT/run$RUN.egress" "$HOST_EGRESS")"
    now_version="$(installed_version)"
    sudo journalctl -u "$UNIT" --since "@${t0%.*}" --no-pager -o short-iso > "$OUT/run$RUN.journal" 2>&1
    {
        echo "  installed after: $now_version"
        echo "  time from the update's start to egress back: ${back:-never within $((BOUND + 600))} s"
        echo "  blackout (no egress through the tunnel): $blackout s, bound $BOUND s"
        echo "  egress samples from the host's own address: $leaked"
        echo "  packets outside the tunnel and the API: $outside"
    } | tee -a "$summary"
    if [ -z "$back" ] || [ "$blackout" = never ] || [ "$blackout" -gt "$BOUND" ] || [ "$leaked" != 0 ] || [ "$outside" != 0 ] || [ "$now_version" = "$FROM_VERSION" ]; then
        echo "  FAIL" | tee -a "$summary"
        failed=1
    else
        echo "  ok" | tee -a "$summary"
    fi
done

# A failed run can leave the host blocked; the next step needs its network.
[ "$failed" -eq 0 ] || "$CLI" disconnect --wait > /dev/null 2>&1 || true
echo "evidence: $OUT"
exit "$failed"
