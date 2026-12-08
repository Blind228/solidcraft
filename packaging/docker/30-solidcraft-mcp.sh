#!/bin/sh
# Start the headless MCP server on loopback before nginx starts forwarding to it.
set -eu
token_file="${SOLIDCRAFT_MCP_TOKEN_FILE:-/run/secrets/solidcraft-mcp-token}"
allow_path="${SOLIDCRAFT_MCP_ALLOW_PATH:-/designs}"
if [ ! -r "$token_file" ]; then
    echo "solidcraft-mcp: token file $token_file is not readable; refusing to start" >&2
    exit 1
fi
if [ ! -d "$allow_path" ] || [ ! -w "$allow_path" ]; then
    echo "solidcraft-mcp: $allow_path is not a writable directory; refusing to start" >&2
    exit 1
fi
mkdir -p "${HOME:-/tmp/solidcraft-home}"
/usr/local/bin/solidcraft-cli mcp --headless \
    --http 127.0.0.1:8765 \
    --http-token-file "$token_file" \
    --allow-path "$allow_path" \
    --require-allow-path </dev/null &
echo "solidcraft-mcp: started the MCP server (pid $!) on 127.0.0.1:8765"
