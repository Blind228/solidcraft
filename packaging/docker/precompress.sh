#!/bin/sh
# Precompress Trunk's hashed assets and write an nginx map of their plain sizes.
#
# Run after `cargo xtask web-offline`, which hashes the uncompressed files into build.json
# and must not list these sidecars. The final image does not need brotli installed: nginx
# serves the .br files this writes. POSIX sh, so the Debian slim compress stage needs no bash.
set -eu

site=${1%/}
map=${2:?map file}
[ -d "$site" ] || { echo "precompress: $site is not a directory" >&2; exit 1; }
: > "$map"

# Not a pipeline: a failing gzip or brotli must fail the image build (a pipe's status would not).
list=$(mktemp)
find "$site" -type f -regextype posix-extended \
    -regex '.*/[^/]*-[0-9a-f]{8,16}(_bg)?\.(js|wasm|css)$' > "$list"
found=0
while IFS= read -r file; do
    [ -n "$file" ] || continue
    gzip -9 -n -k -- "$file"
    brotli -q 11 -k -f -- "$file"
    [ -s "$file.gz" ] || { echo "precompress: $file.gz is missing" >&2; exit 1; }
    [ -s "$file.br" ] || { echo "precompress: $file.br is missing" >&2; exit 1; }
    rel="/${file#"$site"/}"
    size=$(wc -c < "$file" | tr -d ' ')
    printf '"%s" "%s";\n' "$rel" "$size" >> "$map"
    printf '"%s.br" "%s";\n' "$rel" "$size" >> "$map"
    found=$((found + 1))
    echo "precompress: $found $rel ($size bytes)" >&2
done < "$list"
rm -f "$list"
echo "precompress: $found hashed file(s)" >&2
[ "$found" -gt 0 ] || { echo "precompress: no hashed js, wasm or css files" >&2; exit 1; }
