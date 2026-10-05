#!/bin/sh
# CI do LangeOS: testes unitários, build do zero em dois roots, comparação dos
# hashes (reprodutibilidade) e, se IMAGES=1, imagens com limite de tamanho.
# PKGS="..." muda os pacotes (padrão: rápidos; use o conjunto completo do core
# num runner dedicado — leva horas por causa do gcc/binutils).
set -e
cd "$(dirname "$0")"
PKGS=${PKGS:-"hello world-greeter xz-greeter"}
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
(cd lang && cargo test -q && cargo build -q)
L=$PWD/lang/target/debug/lang
for r in a b; do
    for p in $PKGS; do "$L" --root "$W/$r" --repo lang-repo/core install "$p" >/dev/null; done
    # só f/l (hash e alvo): meta tem timestamp; o conjunto de arquivos e seus hashes é o artefato
    cat "$W/$r"/var/db/lang/*/files | sort > "$W/$r.manifest"
done
cmp "$W/a.manifest" "$W/b.manifest" && echo "reprodutivel: $(wc -l < "$W/a.manifest") entradas idênticas em 2 builds"
if [ -n "$IMAGES" ]; then
    for t in docker wsl qcow2; do "$L" --root "${IMAGES_ROOT:?defina IMAGES_ROOT}" --repo lang-repo/core image build --target $t --out "$W/$t.out"; done
fi
