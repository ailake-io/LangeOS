#!/bin/sh
# Assemble a signed binary update repository from the packages installed in a build root.
#   contrib/publish.sh ROOT OUT SERIAL KEYFILE [security-pkg,security-pkg]
# ROOT: a lang root built from the release recipes; OUT: directory to upload (any static HTTPS host);
# SERIAL: must be higher than the previous release (clients refuse a lower one: anti-rollback);
# KEYFILE: the minisign/rsign SECRET key. Keep it offline; never commit it. List in the last argument
# the packages whose update fixes a vulnerability: clients show them as [SECURITY] and warn when skipped.
set -e
ROOT=$1 OUT=$2 SERIAL=$3 KEY=$4 SEC=${5:-}
[ -n "$SERIAL" ] && [ -f "$KEY" ] || { sed -n '2,8p' "$0"; exit 2; }
LANG_BIN=${LANG_BIN:-lang}
mkdir -p "$OUT/pkgs"
for p in $("$LANG_BIN" --root "$ROOT" list | sed 's/-[0-9][^ ]* .*//'); do
    "$LANG_BIN" --root "$ROOT" pack "$p" --out "$OUT/pkgs" >/dev/null
done
"$LANG_BIN" repo-index "$OUT" --serial "$SERIAL" --expires-days "${EXPIRES_DAYS:-30}" ${SEC:+--security "$SEC"} > /dev/null
rsign sign -W -s "$KEY" -x "$OUT/INDEX.minisig" "$OUT/INDEX" >/dev/null
echo "published $(ls "$OUT/pkgs" | wc -l) packages, serial $SERIAL, security: ${SEC:-none}"
