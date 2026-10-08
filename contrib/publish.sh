#!/bin/sh
# Assemble a signed binary update repository from the packages installed in a build root.
#   contrib/publish.sh ROOT OUT SERIAL --key KEYFILE [--key KEYFILE ...] [--legacy-key KEYFILE] [--security pkg,pkg]
# ROOT: a lang root built from the release recipes; OUT: directory to upload (any static HTTPS host);
# SERIAL: must be higher than the previous release (clients refuse a lower one: anti-rollback);
# KEYFILE: the minisign/rsign SECRET key. Keep it offline; never commit it. List in the last argument
# the packages whose update fixes a vulnerability: clients show them as [SECURITY] and warn when skipped.
set -eu
[ "$#" -ge 5 ] || { sed -n '2,8p' "$0"; exit 2; }
ROOT=$1 OUT=$2 SERIAL=$3
MULTISIG_HEADER=LANGE-UPDATE-SIGNATURES-V1
case "$SERIAL" in ''|*[!0-9]*) echo "SERIAL must be a positive integer" >&2; exit 2 ;; esac
[ "$SERIAL" != 0 ] || { echo "SERIAL must be positive" >&2; exit 2; }
[ -d "$ROOT/var/db/lang" ] || { echo "ROOT has no installed LangeOS package database" >&2; exit 2; }
[ ! -e "$OUT" ] || { echo "output already exists; use a fresh output directory to avoid stale packages: $OUT" >&2; exit 2; }

shift 3
KEYS=
KEY_COUNT=0
LEGACY_KEY=
SEC=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --key)
            [ "$#" -ge 2 ] || { echo "--key requires a path" >&2; exit 2; }
            [ -r "$2" ] || { echo "cannot read signing key: $2" >&2; exit 2; }
            case "$2" in *'
'*) echo "signing key paths cannot contain newlines" >&2; exit 2 ;; esac
            KEYS="${KEYS}${KEYS:+
}$2"
            KEY_COUNT=$((KEY_COUNT + 1))
            shift 2
            ;;
        --security)
            [ "$#" -ge 2 ] || { echo "--security requires a comma-separated package list" >&2; exit 2; }
            [ -z "$SEC" ] || { echo "--security may only be specified once" >&2; exit 2; }
            SEC=$2
            shift 2
            ;;
        --legacy-key)
            [ "$#" -ge 2 ] || { echo "--legacy-key requires a path" >&2; exit 2; }
            [ -r "$2" ] || { echo "cannot read legacy signing key: $2" >&2; exit 2; }
            [ -z "$LEGACY_KEY" ] || { echo "--legacy-key may only be specified once" >&2; exit 2; }
            LEGACY_KEY=$2
            shift 2
            ;;
        *) echo "unknown option: $1" >&2; sed -n '2,8p' "$0"; exit 2 ;;
    esac
done
[ "$KEY_COUNT" -gt 0 ] || { echo "at least one --key is required" >&2; exit 2; }

LANG_BIN=${LANG_BIN:-lang}
RSIGN_BIN=${RSIGN_BIN:-rsign}
command -v "$LANG_BIN" >/dev/null 2>&1 || { echo "lang not found: $LANG_BIN" >&2; exit 2; }
command -v "$RSIGN_BIN" >/dev/null 2>&1 || { echo "rsign not found: $RSIGN_BIN" >&2; exit 2; }
OUT_PARENT=$(dirname "$OUT")
OUT_BASE=$(basename "$OUT")
mkdir -p "$OUT_PARENT"
STAGE=$(mktemp -d "$OUT_PARENT/.${OUT_BASE}.staging.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT HUP INT TERM
trap 'exit 1' HUP INT TERM
mkdir -p "$STAGE/pkgs"

# Read package names from the package database, not human-readable `lang list` output.
COUNT=0
for meta in "$ROOT"/var/db/lang/*/meta; do
    [ -f "$meta" ] || continue
    pkg_dir=${meta%/meta}
    pkg=${pkg_dir##*/}
    "$LANG_BIN" --root "$ROOT" pack "$pkg" --out "$STAGE/pkgs" >/dev/null
    COUNT=$((COUNT + 1))
done
[ "$COUNT" -gt 0 ] || { echo "ROOT contains no installed packages; refusing to publish an empty channel" >&2; exit 2; }

if [ -n "$SEC" ]; then
    "$LANG_BIN" repo-index "$STAGE" --serial "$SERIAL" --expires-days "${EXPIRES_DAYS:-30}" --security "$SEC" >/dev/null
else
    "$LANG_BIN" repo-index "$STAGE" --serial "$SERIAL" --expires-days "${EXPIRES_DAYS:-30}" >/dev/null
fi
# INDEX.minisig remains a single-signature compatibility file for older clients. New clients verify
# INDEX.signatures against the configured quorum groups; during key rotation these may use new keys.
if [ -z "$LEGACY_KEY" ]; then
    LEGACY_KEY=${KEYS%%
*}
fi
if [ "${ALLOW_PASSWORDLESS_SIGNING:-0}" = 1 ]; then
    "$RSIGN_BIN" sign --passwordless --secret-key-file "$LEGACY_KEY" --sig-file "$STAGE/INDEX.minisig" "$STAGE/INDEX" >/dev/null
else
    "$RSIGN_BIN" sign --secret-key-file "$LEGACY_KEY" --sig-file "$STAGE/INDEX.minisig" "$STAGE/INDEX" >/dev/null
fi
printf '%s\n' "$MULTISIG_HEADER" > "$STAGE/INDEX.signatures"
i=0
printf '%s\n' "$KEYS" | while IFS= read -r key; do
    signature="$STAGE/.signature.$i"
    if [ "${ALLOW_PASSWORDLESS_SIGNING:-0}" = 1 ]; then
        "$RSIGN_BIN" sign --passwordless --secret-key-file "$key" --sig-file "$signature" "$STAGE/INDEX" >/dev/null
    else
        "$RSIGN_BIN" sign --secret-key-file "$key" --sig-file "$signature" "$STAGE/INDEX" >/dev/null
    fi
    printf 'signature\n' >> "$STAGE/INDEX.signatures"
    cat "$signature" >> "$STAGE/INDEX.signatures"
    rm -f "$signature"
    i=$((i + 1))
done

# Publish a complete, freshly assembled directory in one same-filesystem rename. Remote deployments
# must upload immutable package files first, then signatures, and replace INDEX last.
[ ! -e "$OUT" ] || { echo "output appeared while building: $OUT" >&2; exit 2; }
mv -T -- "$STAGE" "$OUT"
echo "assembled $COUNT packages, $KEY_COUNT signer(s), serial $SERIAL, security: ${SEC:-none}"
