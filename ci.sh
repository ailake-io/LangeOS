#!/bin/sh
# CI do LangeOS: testes, build do zero em dois roots separados e comparação dos arquivos instalados
# (reprodutibilidade), e, se IMAGES=1, imagens com limite de tamanho.
#   PKGS="..."   pacotes a construir (padrão: núcleo pequeno; PKGS=full inclui binutils e gcc, ~1 h)
#   KEEP=1       mantém os roots em /tmp/lang-ci-* para inspecionar diferenças
set -e
cd "$(dirname "$0")"
# This script builds the checked-out local recipes as a developer/CI fixture.
# Release images use the trusted key installed in /etc/lang/repo.pub.
export LANG_ALLOW_UNSIGNED_REPO=1
case "${PKGS:-}" in
    full) PKGS="linux-headers musl m4 make zlib bsd-compat-headers ca-certificates libcap busybox doas binutils gcc" ;;
    '') PKGS="linux-headers musl m4 make zlib bsd-compat-headers ca-certificates libcap busybox doas hello world-greeter xz-greeter" ;;
esac
W=$(mktemp -d /tmp/lang-ci-XXXXXX); [ -n "$KEEP" ] || trap 'rm -rf "$W"' EXIT
(cd lang && cargo test --locked -q && cargo build --locked -q)
find lang-repo -type f -name '*.sh' -exec sh -n {} +
for f in lang-repo/core/base-system/src/usr/sbin/lange-* lang-repo/core/base-system/src/usr/libexec/lange-* lang-repo/core/base-system/src/etc/init.d/lange-*; do
    [ -f "$f" ] && sh -n "$f"
done
sh -n contrib/vmtest/test-secureboot-recovery.sh
contrib/vmtest/test-secureboot-recovery.sh
sh contrib/vmtest/test-update-status.sh
L=$PWD/lang/target/debug/lang
for r in a b; do
    for p in $PKGS; do
        if ! "$L" --root "$W/$r" --repo lang-repo/core install "$p" >"$W/build.log" 2>&1; then
            echo "Build $r failed while installing $p" >&2
            tail -80 "$W/build.log" >&2
            exit 1
        fi
    done
    # manifesto: caminho + hash de cada arquivo/symlink instalado (meta tem timestamp, fica de fora)
    cat "$W/$r"/var/db/lang/*/files | grep -v '^d ' | sort > "$W/$r.manifest"
done
if cmp -s "$W/a.manifest" "$W/b.manifest"; then
    echo "reprodutivel: $(wc -l < "$W/a.manifest") arquivos idênticos em 2 builds ($PKGS)"
    if [ -n "${MANIFEST_OUT:-}" ]; then
        mkdir -p "$(dirname "$MANIFEST_OUT")"
        cp "$W/a.manifest" "$MANIFEST_OUT"
    fi
else
    echo "NÃO reprodutível: $(diff "$W/a.manifest" "$W/b.manifest" | grep -c '^<') arquivo(s) diferem:"
    diff "$W/a.manifest" "$W/b.manifest" | grep '^<' | awk '{print "  " $NF}' | sort -u | head -40
    [ -n "$KEEP" ] && echo "roots mantidos em $W"
    exit 1
fi
if [ -n "${ISO_DIR:-}" ]; then
    contrib/vmtest/check-iso-size.sh "$ISO_DIR"
fi
if [ -n "${IMAGES:-}" ]; then
    for t in docker wsl qcow2; do "$L" --root "${IMAGES_ROOT:?defina IMAGES_ROOT}" --repo lang-repo/core image build --target $t --out "$W/$t.out"; done
fi
