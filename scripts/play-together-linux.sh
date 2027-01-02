#!/usr/bin/env bash
# Two Quadrants play together for real on this computer: Postgres in a throwaway container, the
# API and the relay from a checkout of quadrant_api, and a server of Minecraft 1.21.1 in place of
# the host's world. Runs the ignored test in quadrant-host's play_together/tests/live.rs, which
# says what happens, and removes the processes and the container again. The world is announced with
# a TTL of 0, so nobody else on the network hears of it.
# Needs docker, curl, jq, openssl, python3 and uuidgen. By running it you agree to Minecraft's EULA.
# WITHOUT_RELAY=1 plays with a host for whom the relay may carry no game at first: without the group
# relay, whose privilege says so.
# RELAY_IN_API=1 runs the relay in the API's process, as the API does by default, and not alone.
# Usage: scripts/play-together-linux.sh <quadrant_api> <server.jar of 1.21.1> <java 21> <new folder>
set -euo pipefail

# The test calls this script again to do something outside of the two Quadrants.
if [ "${1:-}" = do ]; then
  shift
  work=${QUADRANT_TEST_PLAY:?}
  . "$work/env"
  sql() { docker exec -i "$pg" psql -U postgres -v ON_ERROR_STOP=1 -qAtc "$1"; }
  b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }
  session() { # name: a token as the website's sign-in gives it
    local now head claims
    now=$(date +%s)
    head=$(jq -cj '{alg: "RS256", typ: "JWT", kid: .keys[0].kid}' "$work/jwks.json" | b64url)
    claims=$(jq -cjn --arg uid "$(cat "$work/$1.generation")" --arg iss "$api" --argjson now "$now" \
      '{sub: "profile:read profile:write", exp: ($now + 600), iss: $iss, iat: ($now - 5),
        cntry: "XX", device: "test", uid: $uid, ip: "127.0.0.1"}' | b64url)
    printf '%s.%s.' "$head" "$claims"
    printf %s "$head.$claims" | openssl dgst -sha256 -sign "$work/api/jwt_private_key.pem" -binary | b64url
  }
  groups() { # name change: what the admin page does
    curl -sSf -o /dev/null -X PATCH -H "Authorization: Bearer $(session admin)" \
      -H 'Content-Type: application/json' -d "$2" "$api/api/v3/admin/users/$1/groups"
  }
  said() { # name: what the relay alone logs for the API
    sed -n "s/.*PLAY_RELAY_$1 of the API: //p" "$work/relay.log" | tail -n 1
  }
  up() { # api|relay
    local play=(PLAY_RELAY_ADDRESS="127.0.0.1:$relay_port")
    if [ -n "$in_api" ]; then
      play+=(PLAY_RELAY_LISTEN="127.0.0.1:$relay_port" PLAY_RELAY_KEY_FILE="$work/relay.key")
    elif [ "$1" = api ]; then
      play+=(PLAY_RELAY_SECRET="$secret" PLAY_RELAY_PUBLIC_KEY="$(said PUBLIC_KEY)" PLAY_RELAY_CERT="$(said CERT)")
    fi
    case $1 in
      api) (cd "$work/api" && exec setsid env -i PATH="$PATH" HOME="$work/api" NO_COLOR=1 \
        DATABASE_URL="postgres://postgres@127.0.0.1:$pg_port/postgres" PORT="$api_port" \
        API_BASE_URL="$api" ALLOW_OIDC_KEY_AUTOGENERATE=1 \
        "${play[@]}" "$target/qntapi" </dev/null >>"$work/api.log" 2>&1) & ;;
      relay) (cd "$work" && exec setsid env -i PATH="$PATH" NO_COLOR=1 RUST_LOG=play_relay=debug \
        PLAY_RELAY_ADDRESS="127.0.0.1:$relay_port" \
        PLAY_RELAY_LISTEN="127.0.0.1:$relay_port" PLAY_RELAY_KEY_FILE="$work/relay.key" \
        PLAY_RELAY_API="$api" PLAY_RELAY_SECRET="$secret" \
        "$target/qntapi" play-relay </dev/null >>"$work/relay.log" 2>&1) & ;;
    esac
    echo $! >"$work/$1.pid"
  }
  case $1 in
    up)
      up "$2"
      [ "$2" = relay ] || for _ in $(seq 120); do
        curl -sf "$api/.well-known/jwks.json" >"$work/jwks.json" 2>/dev/null && exit
        sleep 0.25
      done
      [ "$2" = relay ] ;;
    down)
      pid=$(cat "$work/$2.pid" 2>/dev/null) || exit 0
      kill "$pid" 2>/dev/null || true
      for _ in $(seq 100); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
      rm "$work/$2.pid" ;;
    account) # name group...
      generation=$(uuidgen)
      sql "INSERT INTO qntdb.quadrant_accounts (id, session_generation, username, display_name, pass, email)
           VALUES ('$2', '$generation', '$2', initcap('$2'), '!', '$2@example.test')"
      echo "$generation" >"$work/$2.generation"
      for group in "${@:3}"; do
        sql "INSERT INTO qntdb.account_user_groups (account_id, group_id) VALUES ('$2', '$group')"
      done ;;
    give) groups "$2" "{\"add\":[\"$3\"]}" ;;
    take) groups "$2" "{\"remove\":[\"$3\"]}" ;;
    consent) # name address: what the website does when somebody allows the app
      answer=$(curl -sS -o "$work/consent" -w '%{redirect_url}' \
        -H "Authorization: Bearer $(session "$2")" "$api/api/v3/oauth2/authorize?${3#*\?}")
      [ -n "$answer" ] || { cat "$work/consent" >&2; exit 1; }
      curl -sS -o /dev/null "$answer" ;;
  esac
  exit
fi

checkout=$(realpath "${1:?the checkout of quadrant_api}") jar=$(realpath "${2:?a server.jar}")
java=$(realpath "${3:?a java 21}") work=${4:?a folder to make}
[ ! -e "$work" ] || { echo "$work is there already" >&2; exit 1; }
mkdir -p "$work"/{api,server}
work=$(realpath "$work")
cd "$(dirname "$0")/.."
free_port() { # for TCP, and for UDP as the relay needs it
  python3 -c '
import socket
while True:
    tcp, udp = socket.socket(), socket.socket(type=socket.SOCK_DGRAM)
    tcp.bind(("127.0.0.1", 0))
    try: udp.bind(tcp.getsockname())
    except OSError: continue
    print(tcp.getsockname()[1])
    break'
}

export QUADRANT_TEST_PLAY=$work
pg=quadrant-play-$$-$RANDOM
self=$PWD/scripts/play-together-linux.sh
clean_up() {
  # A failed test leaves the game running.
  local game=$work/server/pid
  if [ -s "$game" ] && [ "$(readlink "/proc/$(cat "$game")/cwd")" = "$work/server" ]; then
    kill "$(cat "$game")" || true
  fi
  "$self" do down relay || true
  "$self" do down api || true
  docker rm -fv "$pg" >/dev/null 2>&1 || true
}
trap clean_up EXIT

cargo build --locked --manifest-path "$checkout/Cargo.toml" -p qntapi --bin qntapi
target=$(cargo metadata --manifest-path "$checkout/Cargo.toml" --format-version 1 --no-deps | jq -r .target_directory)/debug
docker run -d --name "$pg" -e POSTGRES_HOST_AUTH_METHOD=trust -p 127.0.0.1::5432 \
  "${PG_IMAGE:-postgres:19-alpine}" >/dev/null
api_port=$(free_port)
cat >"$work/env" <<ENV
pg=$pg
pg_port=$(docker port "$pg" 5432/tcp | head -n 1 | sed 's/.*://')
target='$target'
api_port=$api_port
api=http://127.0.0.1:$api_port
relay_port=$(free_port)
secret=$(openssl rand -hex 24)
in_api=${RELAY_IN_API:-}
ENV
for _ in $(seq 120); do
  docker exec "$pg" pg_isready -h 127.0.0.1 -U postgres >/dev/null 2>&1 && break
  sleep 0.5
done
docker exec "$pg" psql -U postgres -qc 'CREATE SCHEMA qntdb'

# A relay alone makes its key and certificate on its first start, and the API has to know them.
if [ -z "${RELAY_IN_API:-}" ]; then
  "$self" do up relay
  has_certificate() { grep -q 'PLAY_RELAY_CERT of the API: ' "$work/relay.log"; }
  for _ in $(seq 100); do
    has_certificate && break
    sleep 0.1
  done
  has_certificate || { cat "$work/relay.log" >&2; echo "the relay has no direct connections" >&2; exit 1; }
fi
"$self" do up api
secret_hash=$(printf secret | sha256sum | cut -d' ' -f1)
docker exec -i "$pg" psql -U postgres -v ON_ERROR_STOP=1 -q <<SQL
INSERT INTO qntdb.user_groups (group_id, group_name, privileges, priority)
VALUES ('admins', 'Admins', '{Admin}', 0);
INSERT INTO qntdb.quadrant_oauth2_apps (client_id, client_secret, display_name, description, image,
  user_notifications, redirect_uris, allowed_scopes, is_confidential)
VALUES ('client', 'sha256:$secret_hash', 'Quadrant', '', '', true,
  (SELECT array_agg('http://127.0.0.1:' || port) FROM generate_series(4000, 4005) port),
  '{profile:read,profile:write,sync:read,sync:write,share:read,share:write,settings:read,settings:write,notifications:read,minecraft:access}', true);
SQL
"$self" do account admin admins
groups=(launcher social p2p)
for name in sam kim; do "$self" do account "$name" "${groups[@]}"; done
test=friends_play_without_the_relay
[ -n "${WITHOUT_RELAY:-}" ] || { test=friends_play_together; groups+=(relay); }
"$self" do account alex "${groups[@]}"

world_port=$(free_port)
cp "$jar" "$work/server/server.jar"
echo eula=true >"$work/server/eula.txt"
cat >"$work/server/server.properties" <<PROPERTIES
server-ip=127.0.0.1
server-port=$world_port
online-mode=false
level-type=minecraft\:flat
generate-structures=false
view-distance=2
simulation-distance=3
motd=The world of Alex
PROPERTIES

QUADRANT_TEST_PLAY_DO=$self QUADRANT_TEST_PLAY_API=http://127.0.0.1:$api_port/api/v3 \
QUADRANT_TEST_PLAY_JAVA=$java QUADRANT_TEST_PLAY_WORLD=$world_port \
QUADRANT_TEST_PLAY_RELAY_IN_API=${RELAY_IN_API:-} \
  cargo test --locked -p quadrant-host --features launcher "play_together::tests::live::$test" -- --ignored --nocapture
