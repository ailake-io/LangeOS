#!/bin/sh
# Re-roll lang-<ver>.tar.gz from ../../../lang (reproducible: sorted, fixed mtime/owner, no target/) and pin its
# sha256 in recipe.toml. Run after changing anything under lang/ (the image ships what this builds).
set -e
cd "$(dirname "$0")"
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' recipe.toml | head -1)
T=lang-$VER.tar.gz
tar --sort=name --mtime='2026-01-01 00:00Z' --owner=0 --group=0 --numeric-owner \
    --mode='a=rX,u+w' -C ../../.. \
    --transform 's|^lang/|lang/|' --exclude='lang/target' --exclude='lang/.cargo-home' \
    -cf - lang/Cargo.toml lang/Cargo.lock lang/src | gzip -n -9 > "$T"
H=$(sha256sum "$T" | cut -d' ' -f1)
sed -i "s/^sha256 = \".*\"/sha256 = \"$H\"/" recipe.toml
echo "$T $H"
