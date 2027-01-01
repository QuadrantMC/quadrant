#!/usr/bin/env bash
# Two homes behind routers of their own, which reach each other directly or don't: the same code as in
# the app with the real iroh relay server, in a network that is only in this computer and has no way
# out. Runs the ignored test in quadrant-host's play_together/tests/direct.rs once for each case, as
# Quadrant's relay, a host and a guest. Nothing needs root, and no container runs.
#
#   host  192.168.1.2 - router 203.0.113.1 \
#                                           203.0.113.10: Quadrant's relay and iroh's
#   guest 192.168.1.2 - router 203.0.113.2 /
#
# Both homes have the same addresses on purpose. The routers drop what nobody asked for, or an early
# packet would take the port that the answer needs.
# Needs docker, unshare, nsenter, ip, ss, nft, openssl, jq and python3. The iroh relay's configuration
# is play-relay/iroh-relay.toml of quadrant_api, which is looked for beside this checkout unless
# IROH_RELAY_CONFIG says where it is.
# Usage: scripts/play-direct-linux.sh <new folder> [case]
set -euo pipefail

image=n0computer/iroh-relay:v1.7.0@sha256:078355bb51c14833cdf023563767df6e76d72d08f19c47e983c27608b4f229c0
cases=(plain symmetric no-udp dies relay-gone all-gone no-consent quit-guest quit-host)
cd "$(dirname "$0")/.."
self=$PWD/scripts/play-direct-linux.sh

in_net() { # of whom, command...
  local pid
  pid=$(cat "$QUADRANT_TEST_DIRECT_FILES/$1.net")
  nsenter -t "$pid" -n "${@:2}"
}

case ${1:-} in
  # The test calls this script again to do something to the network.
  do)
    case $2 in
      seen) # packets between the homes, bytes at Quadrant's relay and at iroh's, by both routers together
        for router in router-a router-b; do in_net $router nft -j list counters; done |
          jq -rs '[.[].nftables[].counter // empty] | group_by(.name) | map({(.[0].name): .}) | add
            | "\(.homes | map(.packets) | add) \(.play | map(.bytes) | add) \(.iroh | map(.bytes) | add)"' ;;
      cut)
        in_net router-a nft 'add rule ip home cut ip saddr 203.0.113.2 drop; add rule ip home cut ip daddr 203.0.113.2 drop'
        in_net router-b nft 'add rule ip home cut ip saddr 203.0.113.1 drop; add rule ip home cut ip daddr 203.0.113.1 drop' ;;
      mend) for router in router-a router-b; do in_net $router nft flush chain ip home cut; done ;;
      kill-iroh)
        kill -KILL "$(cat "$QUADRANT_TEST_DIRECT_FILES/iroh.pid")"
        for _ in $(seq 100); do
          [ -n "$(in_net wan ss -Hltn sport = :7781)" ] || exit 0
          sleep 0.05
        done
        echo "iroh's relay still listens" >&2
        exit 1 ;;
    esac
    exit ;;
  # One case, in namespaces of its own. All that it starts ends with it, as this is their first process.
  case)
    name=$2 work=$3 test=$4
    files=$work/$name
    mkdir "$files"
    export QUADRANT_TEST_DIRECT_FILES=$files
    mount --bind "$work/hosts" /etc/hosts
    mount --bind "$work/resolv.conf" /etc/resolv.conf
    mount --bind "$work/nsswitch.conf" /etc/nsswitch.conf

    for net in wan router-a router-b host guest; do
      unshare -n sleep infinity &
      echo $! >"$files/$net.net"
      until [ "$(readlink "/proc/$!/ns/net")" != "$(readlink /proc/self/ns/net)" ] \
        && [ "$(cat "/proc/$!/comm")" = sleep ]; do sleep 0.01; done
      in_net $net ip link set lo up
    done
    wire() { # net interface net interface
      ip link add wire-a type veth peer name wire-b
      ip link set wire-a netns "$(cat "$files/$1.net")" name "$2"
      ip link set wire-b netns "$(cat "$files/$3.net")" name "$4"
    }
    in_net wan ip link add street type bridge
    in_net wan ip addr add 203.0.113.10/24 dev street
    in_net wan ip link set street up
    home() { # router home own-address other-address
      wire "$1" out wan "$1"
      wire "$1" in "$2" eth0
      in_net wan ip link set "$1" master street up
      in_net "$1" sysctl -qw net.ipv4.ip_forward=1
      in_net "$1" ip addr add "$3/24" dev out
      in_net "$1" ip addr add 192.168.1.1/24 dev in
      in_net "$1" ip link set out up
      in_net "$1" ip link set in up
      in_net "$2" ip addr add 192.168.1.2/24 dev eth0
      in_net "$2" ip link set eth0 up
      in_net "$2" ip route add default via 192.168.1.1
      local masquerade=masquerade rule=
      [ "$name" != symmetric ] || masquerade='masquerade random,fully-random'
      # Names go on to be answered, as in a home whose network blocks UDP.
      [ "$name" != no-udp ] || rule='udp dport != 53 udp sport != 53 drop'
      in_net "$1" nft -f - <<NFT
table ip home {
  counter homes { }
  counter play { }
  counter iroh { }
  chain comes {
    type filter hook prerouting priority raw; policy accept;
    ip saddr $4 counter name homes
    ip saddr 203.0.113.10 tcp sport 7780 counter name play
    ip saddr 203.0.113.10 meta l4proto { tcp, udp } th sport 7781 counter name iroh
  }
  chain goes {
    type filter hook forward priority filter - 1; policy accept;
    ip daddr $4 counter name homes
    ip daddr 203.0.113.10 tcp dport 7780 counter name play
    ip daddr 203.0.113.10 meta l4proto { tcp, udp } th dport 7781 counter name iroh
    iifname "out" ct state new drop
  }
  chain cut {
    type filter hook forward priority filter; policy accept;
    $rule
  }
  chain unasked {
    type filter hook input priority filter; policy drop;
    ct state established,related accept
  }
  chain translates {
    type nat hook postrouting priority srcnat; policy accept;
    oifname "out" $masquerade
  }
}
NFT
    }
    home router-a host 203.0.113.1 203.0.113.2
    home router-b guest 203.0.113.2 203.0.113.1

    # Knows no name, which is an answer: the relay has no address for IPv6, and iroh asks for one.
    in_net wan python3 -c '
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(("203.0.113.10", 53))
while True:
    q, who = s.recvfrom(512)
    end = q.index(0, 12) + 5
    s.sendto(q[:2] + b"\x81\x80\0\1\0\0\0\0\0\0" + q[12:end], who)' &

    # As in production, without RUST_LOG.
    in_net wan env -i "$work/iroh-relay" --config-path "$work/iroh-relay.toml" >"$files/iroh.log" 2>&1 &
    echo $! >"$files/iroh.pid"
    disown # or bash tells when a case kills it
    until in_net wan ss -Hltn sport = :7781 | grep -q .; do
      kill -0 "$(cat "$files/iroh.pid")" || { cat "$files/iroh.log" >&2; exit 1; }
      sleep 0.05
    done

    export QUADRANT_TEST_DIRECT_DO=$self QUADRANT_TEST_DIRECT_CASE=$name
    export QUADRANT_TEST_DIRECT_RELAY=relay.test:7780 QUADRANT_TEST_DIRECT_IROH=https://relay.test:7781
    QUADRANT_TEST_DIRECT_CERTIFICATE=$(openssl x509 -in "$work/relay.crt" -outform DER | base64 -w0)
    export QUADRANT_TEST_DIRECT_CERTIFICATE
    role() { # role net: with all that the app can be made to log
      in_net "$2" env RUST_LOG=trace,iroh::socket=trace QUADRANT_TEST_DIRECT_ROLE="$1" \
        "$test" --exact play_together::tests::direct::two_homes --ignored --nocapture
    }
    for who in relay:wan host:host; do
      role ${who%:*} ${who#*:} >"$files/${who%:*}.log" 2>&1 &
    done
    passed=0
    role guest guest >"$files/guest.log" 2>&1 || passed=1
    grep '^== ' "$files/guest.log" | sed 's/^== /     /' || true
    # Killed or not, what it said is there.
    if grep -HE '203\.0\.113\.|192\.168\.1\.' "$files"/{iroh,relay,host,guest}.log; then
      echo "     an address is in a log" >&2
      passed=1
    fi
    [ $passed = 0 ] || tail -n 15 "$files/guest.log" >&2
    exit $passed ;;
esac

work=${1:?a folder to make}
[ ! -e "$work" ] || { echo "$work is there already" >&2; exit 1; }
if [ -n "${2:-}" ]; then
  [[ " ${cases[*]} " == *" $2 "* ]] || { echo "no case $2, only ${cases[*]}" >&2; exit 1; }
  cases=("$2")
fi
config=${IROH_RELAY_CONFIG:-../quadrant_api/play-relay/iroh-relay.toml}
[ -f "$config" ] || { echo "$config is missing, set IROH_RELAY_CONFIG" >&2; exit 1; }
mkdir -p "$work"
work=$(realpath "$work")

container=$(docker create "$image")
docker cp -q "$container:/iroh-relay" "$work/iroh-relay"
docker rm "$container" >/dev/null
# Who may use it is the API's to say, which isn't here.
{ echo 'access = "everyone"'; grep -vE '^(\[access\.http\]|url = .*)$' "$config"; } |
  sed "s|NAME:7781|relay.test:7781|; s|/etc/iroh-relay/|$work/|" >"$work/iroh-relay.toml"
# As it is deployed.
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 3650 \
  -keyout "$work/relay.key" -out "$work/relay.crt" -subj "/CN=relay.test" \
  -addext "subjectAltName=DNS:relay.test" -addext "basicConstraints=critical,CA:FALSE" 2>/dev/null
printf '127.0.0.1 localhost\n203.0.113.10 relay.test\n' >"$work/hosts"
echo 'nameserver 203.0.113.10' >"$work/resolv.conf"
echo 'hosts: files dns' >"$work/nsswitch.conf"

test=$(cargo test --locked -p quadrant-host --features launcher --lib --no-run --message-format json |
  jq -r 'select(.profile.test and .target.name == "quadrant_host") | .executable')
failed=()
for name in "${cases[@]}"; do
  if unshare -Urnm --pid --fork --kill-child --mount-proc "$self" case "$name" "$work" "$test"; then
    echo "ok   $name"
  else
    echo "FAIL $name ($work/$name)"
    failed+=("$name")
  fi
done
[ ${#failed[@]} = 0 ] || { echo "failed: ${failed[*]}"; exit 1; }
echo "all passed: ${cases[*]}"
