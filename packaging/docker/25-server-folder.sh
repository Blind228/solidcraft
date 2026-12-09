#!/bin/sh
# The image remains read-only; only nginx's optional include lives in /tmp.
set -eu
mkdir -p /tmp/solidcraft-folder
rm -f /tmp/solidcraft-folder/location.conf
if [ "${SOLIDCRAFT_SERVER_FOLDER:-0}" = 1 ]; then
    test -d /designs || { echo 'SOLIDCRAFT_SERVER_FOLDER=1 requires a writable /designs mount' >&2; exit 1; }
    # Probe with a real write: busybox `test -w` judges by mode bits and wrongly fails on
    # ZFS/NFSv4-ACL shares that grant this uid access through an ACL entry.
    probe="/designs/.solidcraft-write-probe.$$"
    { : > "$probe"; } 2>/dev/null && rm -f "$probe" || { echo '/designs must be writable by the container user (uid 101)' >&2; exit 1; }
    cat > /tmp/solidcraft-folder/location.conf <<'NGINX'
# nginx decodes and merges dot segments before choosing a location, so an encoded
# "/designs/%2e%2e/x" would otherwise fall through to the static site. Refuse it here.
if ($request_uri ~* "^/designs/(.*/)?(\.|%2e)(\.|%2e)(/|%2f|%5c|\?|$)") { return 400; }
if ($request_uri ~* "^/designs/.*(%2f|%5c|%00)") { return 400; }
location = /designs { return 308 /designs/; }
location ^~ /designs/ {
    # Preserve strong content ETags for conditional writes.
    gzip off;
    client_max_body_size 256m;
    proxy_request_buffering on;
    proxy_buffering off;
    proxy_pass http://127.0.0.1:8081;
    proxy_http_version 1.0;
    proxy_set_header Connection close;
    proxy_set_header Destination $http_destination;
    proxy_read_timeout 60s;
    add_header X-Content-Type-Options nosniff always;
}
NGINX
    /usr/local/bin/solidcraft-web-folder &
fi
