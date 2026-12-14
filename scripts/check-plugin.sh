#!/usr/bin/env bash
# Puts the plugin in a real Navidrome beside the engine, and fails unless Navidrome loads it and it does its work:
# enrolls, writes playlists, and passes a play on. A build proves none of this.
#
#   scripts/check-plugin.sh NAVIDROME_VERSION ENGINE_IMAGE smartplay.ndp
#
# Needs Docker, curl and python3. What it starts, it removes.
set -euo pipefail

[ $# -eq 3 ] || { echo "usage: $0 NAVIDROME_VERSION ENGINE_IMAGE smartplay.ndp" >&2; exit 2; }
image="deluan/navidrome:$1" engine_image="$2" package="$(realpath "$3")"

id="smartplay-check-$$"
work="$(mktemp -d)"
password="only-for-this-check"

cleanup() {
  status=$?
  if [ "$status" -ne 0 ]; then
    echo "--- navidrome"; docker logs --tail 80 "$id-navidrome" 2>&1 || true
    echo "--- engine"; docker logs --tail 40 "$id-engine" 2>&1 || true
  fi
  docker rm -f "$id-navidrome" "$id-engine" >/dev/null 2>&1 || true
  docker network rm "$id" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

fail() { echo "FAILED: $*" >&2; exit 1; }

# Tries a command every two seconds until it succeeds: wait_for SECONDS WHAT COMMAND...
wait_for() {
  local until=$((SECONDS + $1)) what="$2"
  shift 2
  until "$@"; do
    [ "$SECONDS" -lt "$until" ] || fail "timed out waiting for $what"
    sleep 2
  done
}

# Prints one value of the JSON on stdin, or nothing: json 'a["b"]'
json() { python3 -I -c "import json,sys
a=json.load(sys.stdin)
try: print($1)
except (KeyError, IndexError): pass"; }

docker network create "$id" >/dev/null
range="$(docker network inspect "$id" --format '{{range .IPAM.Config}}{{.Subnet}}{{end}}')"

# The package as deploy/README.md has it installed: the range of the network added to the hosts the plugin may reach.
mkdir -p "$work/data/plugins" "$work/music"
python3 -I - "$package" "$work/data/plugins/smartplay.ndp" "$range" <<'PY'
import json, sys, zipfile
source, target, network = sys.argv[1:]
with zipfile.ZipFile(source) as old, zipfile.ZipFile(target, "w") as new:
    for name in old.namelist():
        data = old.read(name)
        if name == "manifest.json":
            manifest = json.loads(data)
            manifest["permissions"]["http"]["requiredHosts"].append(network)
            data = json.dumps(manifest)
        new.writestr(name, data)
PY

# A library of made-up songs: six artists of one genre, five silent songs each.
docker run --rm --user "$(id -u):$(id -g)" -v "$work/music:/out" --entrypoint sh "$image" -c '
  for a in 1 2 3 4 5 6; do
    for n in 1 2 3 4 5; do
      ffmpeg -loglevel error -f lavfi -i anullsrc=r=8000:cl=mono -t 1 \
        -metadata artist="Made Up $a" -metadata album="Album $a" -metadata title="Song $a.$n" \
        -metadata genre=Rock "/out/$a-$n.mp3" || exit 1
    done
  done'

docker run -d --name "$id-engine" --network "$id" --network-alias smartplay-engine "$engine_image" >/dev/null
docker run -d --name "$id-navidrome" --network "$id" -p 127.0.0.1::4533 --user "$(id -u):$(id -g)" \
  -e ND_PLUGINS_ENABLED=true -e ND_ENABLEINSIGHTSCOLLECTOR=false -e ND_ENABLEEXTERNALSERVICES=false -v "$work/data:/data" -v "$work/music:/music:ro" \
  "$image" >/dev/null
url="http://$(docker port "$id-navidrome" 4533/tcp | head -n 1)"

wait_for 60 "Navidrome to answer" curl -fs -o /dev/null "$url/ping"
token="$(curl -fsS "$url/auth/createAdmin" -d "{\"username\":\"admin\",\"password\":\"$password\"}" | json 'a["token"]')"
[ -n "$token" ] || fail "no admin token"

subsonic() { curl -fsS "$url/rest/$1?u=admin&p=$password&v=1.16.1&c=check&f=json${2:+&$2}"; }
song_count() { subsonic search3 'query=Song&songCount=100' | json 'len(a["subsonic-response"]["searchResult3"]["song"])'; }
all_songs_scanned() { [ "$(song_count)" = 30 ]; }
subsonic startScan >/dev/null
wait_for 60 "the scan of the 30 songs" all_songs_scanned
song="$(subsonic search3 'query=Song&songCount=1' | json 'a["subsonic-response"]["searchResult3"]["song"][0]["id"]')"
subsonic star "id=$song" >/dev/null

code=""
has_code() { code="$(docker logs "$id-engine" 2>&1 | sed -n "s/.*code: \([^ ]*\).*/\1/p" | head -n 1)"; [ -n "$code" ]; }
wait_for 30 "the enrollment code of the engine" has_code

# Settings and users first, then enable: Navidrome loads the plugin at that moment and says why when it cannot.
update() {
  local answer status
  answer="$(curl -sS -X PUT "$url/api/plugin/smartplay" -H "x-nd-authorization: Bearer $token" -d "$1" -w '\n%{http_code}')"
  status="${answer##*$'\n'}"
  [ "$status" = 200 ] || fail "Navidrome $2 ($status): ${answer%$'\n'*}"
}
config="{\\\"engine_url\\\":\\\"http://smartplay-engine:7788\\\",\\\"enrollment_code\\\":\\\"$code\\\"}"
update "{\"config\":\"$config\",\"allUsers\":true}" "refused the plugin's settings"
update '{"enabled":true}' "did not load the plugin"
echo "loaded"

# The plugin works on a timer, once a minute.
has_playlist() { subsonic getPlaylists | grep -qi 'smartplay"'; }
wait_for 150 "the plugin to write a playlist" has_playlist
echo "enrolled, library read, playlists written: $(subsonic getPlaylists |
  json '", ".join(p["name"] for p in a["subsonic-response"]["playlists"]["playlist"])')"

subsonic scrobble "id=$song&submission=true" >/dev/null
play_reached_engine() { docker exec "$id-engine" grep -rq '"scrobbler"' /state; }
wait_for 60 "the play to reach the engine" play_reached_engine
echo "play passed on to the engine"

if docker logs "$id-navidrome" 2>&1 | grep -E 'level=(error|fatal).*plugin=smartplay'; then
  fail "the plugin logged errors"
fi
