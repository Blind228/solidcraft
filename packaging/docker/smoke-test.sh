#!/usr/bin/env bash
# Start the web app image and check that it serves the app the way browsers need it.
#
# Usage: packaging/docker/smoke-test.sh [IMAGE]     (default: solidcraft-web:test)
#
# Runs the container read-only (as compose.yaml does) and checks the page, the service worker
# and the wasm: their status, types and caching (nginx.conf). With the server folder opted in,
# it also checks the /designs/ endpoint.
set -euo pipefail

IMAGE="${1:-solidcraft-web:test}"
NAME="solidcraft-smoke-$$"
RUNTIME="${CONTAINER_RUNTIME:-docker}"
DATA="$(mktemp -d)"
PAYLOAD="$(mktemp)"
HEADERS="$(mktemp)"
READBACK="$(mktemp)"
chmod 777 "$DATA"
"$RUNTIME" run -d --rm --name "$NAME" --read-only --tmpfs /tmp --cap-drop ALL -p 127.0.0.1::8080 "$IMAGE" >/dev/null
trap '"$RUNTIME" rm -f "$NAME" >/dev/null 2>&1 || true; rm -rf "$DATA"; rm -f "$PAYLOAD" "$HEADERS" "$READBACK"' EXIT
PORT="$("$RUNTIME" port "$NAME" 8080/tcp | head -n1 | sed 's/.*://')"
BASE="http://127.0.0.1:$PORT"

for _ in $(seq 1 30); do
  curl -fs -o /dev/null "$BASE/" && break
  sleep 1
done

fail() { echo "error: $*" >&2; "$RUNTIME" logs "$NAME" >&2 || true; exit 1; }

# header URL NAME: the value of response header NAME for URL ("" when missing).
header() { curl -fsI "$1" | tr -d '\r' | awk -v h="$(echo "$2" | tr '[:upper:]' '[:lower:]')" -F': ' 'tolower($1) == h { print $2 }'; }

curl -fs "$BASE/" | grep -q 'solidcraft_canvas' || fail "index.html is not the app"
[ "$(header "$BASE/" Cache-Control)" = no-cache ] || fail "index.html must not be cached"
[ "$(header "$BASE/sw.js" Cache-Control)" = no-cache ] || fail "sw.js must not be cached"
curl -fs "$BASE/sw.js" | grep -q 'const VERSION = "dev"' && fail "sw.js is the unbuilt template (not a release build)"
[ "$(header "$BASE/build.json" Cache-Control)" = no-cache ] || fail "build.json must not be cached"

WASM="$(curl -fs "$BASE/" | grep -o 'solidcraft-web-[0-9a-f]\{8,16\}_bg\.wasm' | head -n1)"
[ -n "$WASM" ] || fail "index.html names no wasm"
[ "$(header "$BASE/$WASM" Content-Type)" = application/wasm ] || fail "$WASM is not served as application/wasm"
header "$BASE/$WASM" Cache-Control | grep -q immutable || fail "$WASM should be cached as immutable"
[ "$(header "$BASE/manifest.webmanifest" Content-Type)" = application/manifest+json ] || fail "wrong manifest type"
code="$(curl -s -o /dev/null -w '%{http_code}' "$BASE/no-such-file")"
[ "$code" = 404 ] || fail "a missing file answers $code, not 404"

echo "smoke test passed: $IMAGE serves $WASM"

# With no opt-in the endpoint is absent, including when probed by the web app.
[ "$(curl -s -o /dev/null -w '%{http_code}' -X OPTIONS "$BASE/designs/")" = 404 ] || fail "server folder is enabled by default"
"$RUNTIME" rm -f "$NAME" >/dev/null
"$RUNTIME" run -d --rm --name "$NAME" --read-only --tmpfs /tmp --cap-drop ALL \
  -e SOLIDCRAFT_SERVER_FOLDER=1 -v "$DATA:/designs:Z" -p 127.0.0.1::8080 "$IMAGE" >/dev/null
PORT="$("$RUNTIME" port "$NAME" 8080/tcp | head -n1 | sed 's/.*://')"
BASE="http://127.0.0.1:$PORT"
for _ in $(seq 1 30); do
  curl -fs -o /dev/null -X OPTIONS "$BASE/designs/" && break
  sleep 1
done
[ "$(header "$BASE/designs/" X-SolidCraft-Folder)" = 1 ] || fail "missing server folder marker"
curl -fs -X MKCOL "$BASE/designs/Parts/" >/dev/null || fail "MKCOL failed"
curl -fs -X PUT -H 'If-None-Match: *' --data-binary 'first design' "$BASE/designs/Parts/test.sc" >/dev/null || fail "PUT failed"
curl -fs "$BASE/designs/Parts/" | grep -q 'test.sc' || fail "listing omits design"
[ "$(curl -fs "$BASE/designs/Parts/test.sc")" = 'first design' ] || fail "GET differs from PUT"
TAG="$(header "$BASE/designs/Parts/test.sc" ETag)"
[ -n "$TAG" ] || fail "no ETag"
curl -fs -X PUT -H "If-Match: $TAG" --data-binary 'other design' "$BASE/designs/Parts/test.sc" >/dev/null || fail "conditional PUT failed"
[ "$(curl -s -o /dev/null -w '%{http_code}' -X PUT -H "If-Match: $TAG" --data-binary 'stale design' "$BASE/designs/Parts/test.sc")" = 412 ] || fail "stale save was accepted"
[ "$(curl -fs "$BASE/designs/Parts/test.sc")" = 'other design' ] || fail "conflict overwrote design"
[ "$(curl -s -o /dev/null -w '%{http_code}' -X PUT -H 'If-None-Match: *' --data-binary 'duplicate' "$BASE/designs/Parts/test.sc")" = 412 ] || fail "new save replaced existing design"
# Browsers request compression. GET must still return a strong ETag usable for If-Match.
head -c 4096 /dev/zero | tr '\0' x > "$PAYLOAD"
curl -fs -X PUT --data-binary "@$PAYLOAD" "$BASE/designs/Parts/test.sc" >/dev/null || fail "large PUT failed"
curl -fs --compressed -D "$HEADERS" -o "$READBACK" "$BASE/designs/Parts/test.sc" || fail "compressed GET failed"
cmp "$PAYLOAD" "$READBACK" || fail "compressed GET changed the design"
TAG="$(tr -d '\r' < "$HEADERS" | awk -F': ' 'tolower($1) == "etag" { print $2 }')"
[ -n "$TAG" ] || fail "compressed GET has no ETag"
curl -fs -X PUT -H "If-Match: $TAG" --data-binary 'final design' "$BASE/designs/Parts/test.sc" >/dev/null || fail "GET ETag cannot be used for saving"
curl -fs -X DELETE "$BASE/designs/Parts/test.sc" >/dev/null || fail "DELETE failed"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/designs/Parts/test.sc")" = 404 ] || fail "trashed design still at the original path"
[ "$(curl -fs "$BASE/designs/.trash/Parts/test.sc")" = 'final design' ] || fail "DELETE did not keep the file in .trash"
listing="$(curl -fs "$BASE/designs/")" || fail "root listing failed"
case "$listing" in *".trash"*) fail "listing shows .trash" ;; esac
curl -fs -X MOVE -H 'Destination: /designs/Parts/restored.sc' "$BASE/designs/.trash/Parts/test.sc" >/dev/null || fail "MOVE restore failed"
[ "$(curl -fs "$BASE/designs/Parts/restored.sc")" = 'final design' ] || fail "restored bytes differ"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/designs/.trash/Parts/test.sc")" = 404 ] || fail "restore left the trash copy"
curl -fs -X MOVE -H 'Destination: /designs/Elsewhere/renamed.sc' "$BASE/designs/Parts/restored.sc" >/dev/null || fail "MOVE failed"
[ "$(curl -fs "$BASE/designs/Elsewhere/renamed.sc")" = 'final design' ] || fail "moved bytes differ"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/designs/Parts/restored.sc")" = 404 ] || fail "move left the source"
curl -fs -X PUT -H 'If-None-Match: *' --data-binary 'taken' "$BASE/designs/Elsewhere/taken.sc" >/dev/null || fail "PUT taken failed"
[ "$(curl -s -o /dev/null -w '%{http_code}' -X MOVE -H 'Destination: /designs/Elsewhere/taken.sc' -H 'Overwrite: T' "$BASE/designs/Elsewhere/renamed.sc")" = 412 ] || fail "MOVE overwrote an existing file"
[ "$(curl -fs "$BASE/designs/Elsewhere/taken.sc")" = 'taken' ] || fail "overwrite changed the existing file"
[ "$(curl -s -o /dev/null -w '%{http_code}' -X MOVE -H 'Destination: /designs/.trash/nope.sc' "$BASE/designs/Elsewhere/renamed.sc")" = 403 ] || fail "MOVE into .trash was accepted"
[ "$(curl -s -o /dev/null -w '%{http_code}' -X DELETE "$BASE/designs/.trash/Parts/")" = 403 ] || fail "DELETE inside .trash was accepted"
curl -fs -X DELETE "$BASE/designs/Parts/" >/dev/null || fail "folder DELETE failed"
for encoded in '%2e%2e/x' '%252e%252e/x' 'a%2Fx' 'a%5Cx'; do
  code="$(curl -s -o /dev/null -w '%{http_code}' --path-as-is "$BASE/designs/$encoded")"
  [ "$code" = 400 ] || fail "traversal $encoded answered $code, not 400"
done
# A nested save creates the missing folders itself.
curl -fs -X PUT -H 'If-None-Match: *' --data-binary 'deep design' "$BASE/designs/Deep/er/test.sc" >/dev/null || fail "nested PUT failed"
[ "$(curl -fs "$BASE/designs/Deep/er/test.sc")" = 'deep design' ] || fail "nested GET differs from PUT"
curl -fs "$BASE/designs/Deep/er/" | grep -q 'test.sc' || fail "nested listing omits design"
curl -fs "$BASE/designs/Deep/" | grep -q '"er"' || fail "nested listing omits folder"
curl -fs -X DELETE "$BASE/designs/Deep/er/test.sc" >/dev/null || fail "nested DELETE failed"
curl -fs -X DELETE "$BASE/designs/Deep/er/" >/dev/null || fail "nested folder DELETE failed"
curl -fs -X DELETE "$BASE/designs/Deep/" >/dev/null || fail "nested parent DELETE failed"
echo "server folder smoke test passed"
