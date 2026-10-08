#!/bin/sh
# Assemble a local TUF repository using tuftool. This does not upload or activate a channel.
#   contrib/publish-tuf.sh ROOT OUT SERIAL --root ROOT.json --key ROLE_KEY [--key ROLE_KEY ...]
set -eu
[ "$#" -ge 7 ] || { sed -n '2,4p' "$0"; exit 2; }
ROOT=$1 OUT=$2 SERIAL=$3
shift 3
case "$SERIAL" in ''|*[!0-9]*) echo "SERIAL must be a positive integer" >&2; exit 2 ;; esac
[ "$SERIAL" != 0 ] || { echo "SERIAL must be positive" >&2; exit 2; }
[ -d "$ROOT/var/db/lang" ] || { echo "ROOT has no installed LangeOS package database" >&2; exit 2; }
[ ! -e "$OUT" ] || { echo "output already exists; use a fresh output directory: $OUT" >&2; exit 2; }

ROOT_JSON=
KEYS=
KEY_COUNT=0
SEC=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --root)
            [ "$#" -ge 2 ] || { echo "--root requires a trusted TUF root.json" >&2; exit 2; }
            [ -r "$2" ] || { echo "cannot read TUF root: $2" >&2; exit 2; }
            [ -z "$ROOT_JSON" ] || { echo "--root may only be specified once" >&2; exit 2; }
            ROOT_JSON=$2
            shift 2
            ;;
        --key)
            [ "$#" -ge 2 ] || { echo "--key requires a role signing key" >&2; exit 2; }
            [ -r "$2" ] || { echo "cannot read TUF signing key: $2" >&2; exit 2; }
            KEYS="${KEYS}${KEYS:+
}$2"
            KEY_COUNT=$((KEY_COUNT + 1))
            shift 2
            ;;
        --security)
            [ "$#" -ge 2 ] || { echo "--security requires package names" >&2; exit 2; }
            [ -z "$SEC" ] || { echo "--security may only be specified once" >&2; exit 2; }
            SEC=$2
            shift 2
            ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done
[ -n "$ROOT_JSON" ] || { echo "--root is required" >&2; exit 2; }
[ "$KEY_COUNT" -gt 0 ] || { echo "at least one --key is required" >&2; exit 2; }

LANG_BIN=${LANG_BIN:-lang}
TUFTOOL_BIN=${TUFTOOL_BIN:-tuftool}
command -v "$LANG_BIN" >/dev/null 2>&1 || { echo "lang not found: $LANG_BIN" >&2; exit 2; }
command -v "$TUFTOOL_BIN" >/dev/null 2>&1 || { echo "tuftool not found: $TUFTOOL_BIN" >&2; exit 2; }
OUT_PARENT=$(dirname "$OUT")
OUT_BASE=$(basename "$OUT")
mkdir -p "$OUT_PARENT"
STAGE=$(mktemp -d "$OUT_PARENT/.${OUT_BASE}.staging.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT
trap 'exit 1' HUP INT TERM
mkdir -p "$STAGE/input" "$STAGE/raw"

COUNT=0
for meta in "$ROOT"/var/db/lang/*/meta; do
    [ -f "$meta" ] || continue
    pkg_dir=${meta%/meta}
    pkg=${pkg_dir##*/}
    version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' "$meta")
    release=$(sed -n 's/^release = \([0-9][0-9]*\)$/\1/p' "$meta")
    [ -n "$version" ] && [ -n "$release" ] || { echo "bad package metadata: $meta" >&2; exit 2; }
    "$LANG_BIN" --root "$ROOT" pack "$pkg" --out "$STAGE/raw" >/dev/null
    package_file=$(find "$STAGE/raw" -maxdepth 1 -type f -name '*.lang' -print -quit)
    [ -n "$package_file" ] || { echo "pack produced no package for $pkg" >&2; exit 2; }
    filename=${package_file##*/}
    prefix="$pkg-$version-r$release-"
    case "$filename" in
        "$prefix"*.lang) arch=${filename#"$prefix"}; arch=${arch%.lang} ;;
        *) echo "unexpected package filename: $filename" >&2; exit 2 ;;
    esac
    case "$arch" in ''|*[!A-Za-z0-9_.+-]*) echo "unsafe architecture in $filename" >&2; exit 2 ;; esac
    name_hex=$(printf '%s' "$pkg" | od -An -tx1 | tr -d ' \n')
    version_hex=$(printf '%s' "$version" | od -An -tx1 | tr -d ' \n')
    arch_hex=$(printf '%s' "$arch" | od -An -tx1 | tr -d ' \n')
    filename_hex=$(printf '%s' "$filename" | od -An -tx1 | tr -d ' \n')
    category=normal
    case ",$SEC," in *,"$pkg",*) category=security ;; esac
    target="langos--$category--$name_hex--$version_hex--r$release--$arch_hex--$filename_hex"
    cp -- "$package_file" "$STAGE/input/$target"
    rm -f -- "$STAGE/raw"/*.lang
    COUNT=$((COUNT + 1))
done
[ "$COUNT" -gt 0 ] || { echo "ROOT contains no installed packages; refusing empty repository" >&2; exit 2; }

set --
while IFS= read -r key; do
    [ -n "$key" ] || continue
    set -- "$@" --key "$key"
done <<EOF
$KEYS
EOF

"$TUFTOOL_BIN" create \
    --root "$ROOT_JSON" \
    "$@" \
    --add-targets "$STAGE/input" \
    --targets-version "$SERIAL" --targets-expires "in ${TARGETS_EXPIRES_DAYS:-30} days" \
    --snapshot-version "$SERIAL" --snapshot-expires "in ${SNAPSHOT_EXPIRES_DAYS:-30} days" \
    --timestamp-version "$SERIAL" --timestamp-expires "in ${TIMESTAMP_EXPIRES_DAYS:-1} days" \
    --outdir "$STAGE/repository"

# tuftool's repository editor links targets to its input tree. Make this staged repository
# self-contained before the temporary input directory is removed.
for target in "$STAGE"/repository/targets/*; do
    [ -L "$target" ] || continue
    resolved=$(readlink -f "$target")
    case "$resolved" in
        "$STAGE/input"/*) ;;
        *) echo "unexpected target link outside staging input: $target" >&2; exit 2 ;;
    esac
    cp -- "$resolved" "$target.copy"
    mv -f -- "$target.copy" "$target"
done
[ -n "$(find "$STAGE/repository/targets" -maxdepth 1 -type f -print -quit)" ] || {
    echo "TUF repository contains no materialized targets" >&2; exit 2;
}

[ ! -e "$OUT" ] || { echo "output appeared while building: $OUT" >&2; exit 2; }
mv -T -- "$STAGE/repository" "$OUT"
echo "assembled TUF repository with $COUNT package(s), $KEY_COUNT role key(s), metadata version $SERIAL"
