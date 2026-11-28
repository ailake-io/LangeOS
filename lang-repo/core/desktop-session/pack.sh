#!/bin/sh
# Rebuild desktop-session-<ver>.tar.gz from src/ (reproducible: sorted, fixed mtime/owner) and
# pin its sha256 in recipe.toml. Run after editing anything under src/.
set -e
cd "$(dirname "$0")"
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' recipe.toml | head -1)
T=desktop-session-$VER.tar.gz
tar --sort=name --mtime='2026-01-01 00:00Z' --owner=0 --group=0 --numeric-owner --mode='a=rX,u+w' -C src -cf - . | gzip -n -9 > "$T"
H=$(sha256sum "$T" | cut -d' ' -f1)
sed -i "s/^sha256 = \".*\"/sha256 = \"$H\"/" recipe.toml
echo "$T $H"
