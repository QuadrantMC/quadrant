#!/usr/bin/env bash
# Two homes behind routers of their own, which reach each other directly or don't: the same code as in
# the app with Quadrant's real relay, in a network that is only in this computer and has no way out.
# Runs the ignored test in quadrant-host's play_together/tests/direct.rs once for each case, as a host
# and as a guest. Nothing needs root, and no container runs.
#
#   host  192.168.1.2 - router 203.0.113.1 \
#                                           203.0.113.10: the relay, and who answers it for the API
#   guest 192.168.1.2 - router 203.0.113.2 /
#
# Both homes have the same addresses on purpose. The routers drop what nobody asked for, or an early
# packet would take the port that the answer needs.
# The cases that begin with "only" are of a world whose game the relay may not carry: it gives such
# homes its slow rates, and there is no other way than the direct one.
# Needs unshare, nsenter, ip, ss, nft, jq and python3, and a checkout of quadrant_api, whose relay is
# built. It is looked for beside this one unless API_CHECKOUT says where it is.
# Usage: scripts/play-direct-linux.sh <new folder> [case]
set -euo pipefail

cases=(plain symmetric no-udp dies relay-gone all-gone no-consent quit-guest quit-host
  only-plain only-symmetric only-break only-dies)
cd "$(dirname "$0")/.."
self=$PWD/scripts/play-direct-linux.sh

in_net() { # of whom, command...
  local pid
  pid=$(cat "$QUADRANT_TEST_DIRECT_FILES/$1.net")
  nsenter -t "$pid" -n "${@:2}"
}
listens() { in_net wan ss -Hltn sport = :7780 | grep -q .; }
start_relay() {
  # By name, because the program's own level counts for the rest.
  local all=qntapi,play_relay,mjolnir,iroh_relay,noq,noq_proto,noq_udp,rustls,hyper,hyper_util,reqwest
  in_net wan env -i NO_COLOR=1 RUST_LOG="${all//,/=trace,}=trace" PLAY_RELAY_ADDRESS=relay.test:7780 \
    PLAY_RELAY_KEY_FILE="$QUADRANT_TEST_DIRECT_FILES/relay.secret" PLAY_RELAY_API=http://127.0.0.1:6000 \
    PLAY_RELAY_SECRET="$secret" "$work/qntapi" play-relay >>"$QUADRANT_TEST_DIRECT_FILES/relay.log" 2>&1 &
  echo $! >"$QUADRANT_TEST_DIRECT_FILES/relay.pid"
  disown # or bash tells when a case kills it
  until listens; do
    kill -0 "$(cat "$QUADRANT_TEST_DIRECT_FILES/relay.pid")" || { cat "$QUADRANT_TEST_DIRECT_FILES/relay.log" >&2; exit 1; }
    sleep 0.05
  done
}
said() { # name: what the relay logs for the API
  sed -n "s/.*PLAY_RELAY_$1 of the API: //p" "$QUADRANT_TEST_DIRECT_FILES/relay.log" | head -n 1
}

case ${1:-} in
  # The test calls this script again to do something to the network.
  do)
    case $2 in
      seen) # packets between the homes, bytes of tunnels at the relay, of iroh and of its questions, by both routers together
        for router in router-a router-b; do in_net $router nft -j list counters; done |
          jq -rs '[.[].nftables[].counter // empty] | group_by(.name) | map({(.[0].name): .}) | add
            | "\(.homes | map(.packets) | add) \(.play | map(.bytes) | add) \(.iroh | map(.bytes) | add) \(.asks | map(.bytes) | add)"' ;;
      cut)
        in_net router-a nft 'add rule ip home cut ip saddr 203.0.113.2 drop; add rule ip home cut ip daddr 203.0.113.2 drop'
        in_net router-b nft 'add rule ip home cut ip saddr 203.0.113.1 drop; add rule ip home cut ip daddr 203.0.113.1 drop' ;;
      mend) for router in router-a router-b; do in_net $router nft flush chain ip home cut; done ;;
      kill-relay)
        kill -KILL "$(cat "$QUADRANT_TEST_DIRECT_FILES/relay.pid")"
        for _ in $(seq 100); do
          listens || exit 0
          sleep 0.05
        done
        echo "the relay still listens" >&2
        exit 1 ;;
      start-relay) start_relay ;;
    esac
    exit ;;
  # One case, in namespaces of its own. All that it starts ends with it, as this is their first process.
  case)
    name=$2 test=$4
    export work=$3 secret='only for these tests, 32 characters'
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
      [[ "$name" != *symmetric ]] || masquerade='masquerade random,fully-random'
      # Names go on to be answered, as in a home whose network blocks UDP.
      [ "$name" != no-udp ] || rule='udp dport != 53 udp sport != 53 drop'
      in_net "$1" nft -f - <<NFT
table ip home {
  counter homes { }
  counter play { }
  counter iroh { }
  counter asks { }
  chain comes {
    type filter hook prerouting priority mangle; policy accept;
    ip saddr $4 counter name homes
    ip saddr 203.0.113.10 th sport 7780 ct mark 1 counter name play
    ip saddr 203.0.113.10 tcp sport 7780 ct mark != 1 counter name iroh
    ip saddr 203.0.113.10 udp sport 7780 counter name asks
  }
  chain goes {
    type filter hook forward priority filter - 1; policy accept;
    ip daddr $4 counter name homes
    # Both are on one port. A tunnel begins with MJLN, and all before that counts as iroh's.
    ip daddr 203.0.113.10 tcp dport 7780 @ih,0,32 0x4d4a4c4e ct mark set 1
    ip daddr 203.0.113.10 th dport 7780 ct mark 1 counter name play
    ip daddr 203.0.113.10 tcp dport 7780 ct mark != 1 counter name iroh
    # How the outside sees them is asked by UDP, which the relay never passes on.
    ip daddr 203.0.113.10 udp dport 7780 counter name asks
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

    # Answers the relay's two questions as the API would, from what host and guest wrote down.
    in_net wan python3 -c '
import http.server, pathlib, sys, urllib.parse
files, secret = pathlib.Path(sys.argv[1]), sys.argv[2]
relayed, host = not files.name.startswith("only"), "0123456789abcdef" * 2
def wrote(name):
    file = files / name
    return file.read_text() if file.exists() else None
class Api(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_): pass
    def answer(self, path, text, headers={}):
        known = self.headers["Authorization"] == f"Bearer {secret}"
        status = 401 if not known else 200 if urllib.parse.urlsplit(self.path).path == path else 404
        self.send_response(status)
        self.send_header("Content-Length", str(len(text)))
        for header in headers.items():
            self.send_header(*header)
        self.end_headers()
        self.wfile.write(text.encode())
    def do_GET(self):
        key = urllib.parse.parse_qs(urllib.parse.urlsplit(self.path).query)["key"][0]
        ports = lambda name: "[20001]" if key == wrote(name) else "[]"
        keys = "{\"listen\": %s, \"open\": %s, \"relayed\": %s, \"host\": %s}" % (
            ports("host.key"), ports("guest.key"), *(("true", "null") if relayed else ("false", f"\"{host}\"")))
        self.answer("/api/v3/play/relay/keys", keys)
    def do_POST(self):
        known = self.headers["X-Iroh-Endpoint-Id"] in (wrote("host.id"), wrote("guest.id"))
        kind = {"X-Play-Relayed": "true"} if relayed else {"X-Play-Relayed": "false", "X-Play-Host": host}
        self.answer("/api/v3/play/relay/endpoints", "true" if known else "false", kind if known else {})
http.server.ThreadingHTTPServer(("127.0.0.1", 6000), Api).serve_forever()' "$files" "$secret" &
    until in_net wan ss -Hltn sport = :6000 | grep -q .; do sleep 0.05; done

    start_relay
    # It says this right after it listens, and never if it goes on without direct connections.
    for _ in $(seq 200); do
      [ -z "$(said CERT)" ] || break
      sleep 0.05
    done
    [ -n "$(said CERT)" ] || { cat "$files/relay.log" >&2; echo "the relay has no direct connections" >&2; exit 1; }
    export QUADRANT_TEST_DIRECT_DO=$self QUADRANT_TEST_DIRECT_CASE=$name
    export QUADRANT_TEST_DIRECT_RELAY=relay.test:7780
    QUADRANT_TEST_DIRECT_RELAY_KEY=$(said PUBLIC_KEY) QUADRANT_TEST_DIRECT_CERTIFICATE=$(said CERT)
    export QUADRANT_TEST_DIRECT_RELAY_KEY QUADRANT_TEST_DIRECT_CERTIFICATE
    role() { # with all that the app can be made to log
      in_net "$1" env RUST_LOG=trace,iroh::socket=trace QUADRANT_TEST_DIRECT_ROLE="$1" \
        "$test" --exact play_together::tests::direct::two_homes --ignored --nocapture
    }
    role host >"$files/host.log" 2>&1 &
    passed=0
    role guest >"$files/guest.log" 2>&1 || passed=1
    grep '^== ' "$files/guest.log" | sed 's/^== /     /' || true
    # The relay's own address is no secret.
    if grep -HE '203\.0\.113\.[12]([^0-9]|$)|192\.168\.1\.' "$files"/{relay,host,guest}.log; then
      echo "     a player's address is in a log" >&2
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
api=${API_CHECKOUT:-../quadrant_api}
[ -d "$api/play-relay" ] || { echo "$api has no relay, set API_CHECKOUT" >&2; exit 1; }
mkdir -p "$work"
work=$(realpath "$work")

cargo build --locked --manifest-path "$api/Cargo.toml" -p qntapi --bin qntapi
cp "$(cargo metadata --manifest-path "$api/Cargo.toml" --format-version 1 --no-deps | jq -r .target_directory)/debug/qntapi" "$work/"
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
