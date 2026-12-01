#!/bin/sh
# Check the release ISO budgets in MiB against the actual artifact bytes.
set -eu
[ "$#" -eq 1 ] || { echo "usage: $0 ISO_DIRECTORY" >&2; exit 2; }
status=0
for entry in server:60 desktop:85 gaming:85; do
    edition=${entry%:*}
    limit=${entry#*:}
    iso=$1/langeos-$edition.iso
    bytes=$(stat -c %s -- "$iso")
    printf '%s: %s bytes (limit %s MiB)\n' "$iso" "$bytes" "$limit"
    if [ "$bytes" -eq 0 ] || [ "$bytes" -gt "$((limit * 1024 * 1024))" ]; then
        status=1
    fi
done
exit "$status"
