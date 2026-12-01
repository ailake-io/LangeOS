#!/bin/sh
# Exercise the real publisher and CLI against a disposable local TUF repository.
set -eu
umask 077
cd "$(dirname "$0")/../.."
LANG_BIN=${LANG_BIN:-"$PWD/lang/target/debug/lang"}
TUFTOOL_BIN=${TUFTOOL_BIN:-tuftool}
export LANG_BIN TUFTOOL_BIN
vm_output=
if [ "$#" -ne 0 ]; then
    [ "$#" -eq 2 ] && [ "$1" = --prepare-vm ] || {
        echo "usage: $0 [--prepare-vm OUTPUT_ISO]" >&2
        exit 2
    }
    vm_output=$2
fi
work=$(mktemp -d)
mounted=
cleanup() {
    if [ -n "$mounted" ]; then
        sudo -n umount "$mounted" || return 1
    fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
publisher=$PWD/contrib/publish-tuf.sh
root=$work/root.json
"$TUFTOOL_BIN" root init "$root"
for role in root targets snapshot timestamp; do
    "$TUFTOOL_BIN" root gen-rsa-key --role "$role" "$root" "$work/$role.key"
    "$TUFTOOL_BIN" root set-threshold "$root" "$role" 1
done
cp "$root" "$work/expired-root.json"
"$TUFTOOL_BIN" root expire "$work/expired-root.json" '2020-01-01T00:00:00Z'
"$TUFTOOL_BIN" root sign --key "$work/root.key" "$work/expired-root.json"
"$TUFTOOL_BIN" root expire "$root" 'in 7 days'
"$TUFTOOL_BIN" root sign --key "$work/root.key" "$root"

demo_path=/usr/bin/demo
fixture() {
    dir=$1 version=$2
    demo_dir=${demo_path%/*}
    mkdir -p "$dir/var/db/lang/demo" "$dir$demo_dir"
    printf '%s\n' "$version" > "$dir$demo_path"
    digest=$(sha256sum "$dir$demo_path" | cut -d' ' -f1)
    printf 'd %s\nd %s\nf %s %s\n' "${demo_dir%/*}" "$demo_dir" "$digest" "$demo_path" > "$dir/var/db/lang/demo/files"
    cat > "$dir/var/db/lang/demo/meta" <<META
name = "demo"
version = "$version"
release = 1
installed_at = 0
features = []
dependencies = []
reason = "explicit"
META
    cat > "$dir/var/db/lang/demo/recipe.toml" <<RECIPE
[package]
name = "demo"
version = "$version"
description = "TUF test fixture"
license = "MIT"
apk_provides = ["cmd:demo"]
[build]
steps = ["true"]
RECIPE
}
publish() {
    "$publisher" "$1" "$2" "$3" --root "$root" --key "$work/targets.key" \
        --key "$work/snapshot.key" --key "$work/timestamp.key" --security demo
}
if [ -n "$vm_output" ]; then
    mkdir "$work/public"
    cp "$root" "$work/public/root.json"
    cp contrib/vmtest/guest-recovery.sh "$work/public/recovery.sh"
    demo_path=/opt/lange-vm-test/demo
    for serial in 1 2 3; do
        fixture "$work/build" "$serial.0"
        publish "$work/build" "$work/public/repo-$serial" "$serial"
    done
    # Only public fixtures are copied to the guest. Signing keys stay in work/.
    xorriso -as mkisofs -quiet -input-charset UTF-8 -R -o "$vm_output" "$work/public"
    exit 0
fi
client=$work/client
fixture "$client" 1.0
fixture "$work/build" 2.0
mkdir -p "$client/etc/lang"
cp "$root" "$client/etc/lang/update.root.json"
printf '[update]\nprotocol = "tuf"\nurl = "file://%s/repo"\n' "$work" > "$client/etc/lang/lang.toml"
publish "$work/build" "$work/repo" 1
cp "$work/expired-root.json" "$client/etc/lang/update.root.json"
if "$LANG_BIN" --root "$client" sync > "$work/error" 2>&1; then
    echo 'TUF accepted an expired root' >&2
    exit 1
fi
cat "$work/error"
rg -qi 'root metadata is expired' "$work/error"
cp "$root" "$client/etc/lang/update.root.json"
"$LANG_BIN" --root "$client" sync
target=$(find "$work/repo/targets" -maxdepth 1 -type f -print -quit)
cp "$target" "$work/good"
printf X | dd of="$target" bs=1 conv=notrunc 2>/dev/null
if "$LANG_BIN" --root "$client" upgrade --security > "$work/error" 2>&1; then
    echo 'TUF accepted a modified package' >&2
    exit 1
fi
cat "$work/error"
rg -qi 'hash mismatch' "$work/error"
test "$(cat "$client/usr/bin/demo")" = 1.0
cp "$work/good" "$target"
mv "$work/repo/metadata" "$work/offline-metadata"
cp "$client/var/db/lang/demo/meta" "$work/pre-interruption-meta"
# Serve one byte and leave the stream open. This holds the real client in its
# download phase without a timing race or a network service.
interrupt_at_fifo() {
    python3 - "$LANG_BIN" "$client" "$@" <<'PY'
import errno
import os
import signal
import subprocess
import sys
import time

lang, client, target, *good = sys.argv[1:]
with subprocess.Popen([lang, "--root", client, "upgrade", "--security"]) as process:
    writer = None
    try:
        deadline = time.monotonic() + 15
        while writer is None:
            try:
                writer = os.open(target, os.O_WRONLY | os.O_NONBLOCK)
            except OSError as error:
                if error.errno != errno.ENXIO:
                    raise
                if process.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError("client did not open the test pipe") from error
                time.sleep(0.05)
        if good:
            with open(good[0], "rb") as package:
                os.write(writer, package.read(1))
        process.kill()
        if process.wait(timeout=10) != -signal.SIGKILL:
            raise RuntimeError("client did not terminate at the test pipe")
    finally:
        if writer is not None:
            os.close(writer)
        if process.poll() is None:
            process.kill()
PY
}
rm "$target"
mkfifo "$target"
interrupt_at_fifo "$target" "$work/good"
rm "$target"
cp "$work/good" "$target"
test "$(cat "$client/usr/bin/demo")" = 1.0
cmp "$work/pre-interruption-meta" "$client/var/db/lang/demo/meta"
if [ "${TEST_FULL_FILESYSTEM:-0}" = 1 ]; then
    # Keep downloads, staging and the database on the normal filesystem.
    # Exhaust only the filesystem that receives the installed binary.
    bin=$client/usr/bin
    cp "$bin/demo" "$work/installed-demo"
    cp "$client/var/db/lang/demo/meta" "$work/installed-meta"
    sudo -n mount -t tmpfs -o "size=1m,uid=$(id -u),gid=$(id -g),mode=0755,nodev,nosuid" tmpfs "$bin"
    mounted=$bin
    cp "$work/installed-demo" "$bin/demo"
    if LC_ALL=C dd if=/dev/zero of="$bin/filler" bs=4096 count=512 > "$work/error" 2>&1; then
        echo 'failed to exhaust the test filesystem' >&2
        exit 1
    fi
    rg -q 'No space left on device' "$work/error"
    if LC_ALL=C "$LANG_BIN" --root "$client" upgrade --security > "$work/error" 2>&1; then
        echo 'update succeeded on a full installation filesystem' >&2
        exit 1
    fi
    cat "$work/error"
    rg -q 'No space left on device' "$work/error"
    cmp "$work/installed-demo" "$bin/demo"
    cmp "$work/installed-meta" "$client/var/db/lang/demo/meta"
    test -z "$(find "$bin" -maxdepth 1 -name '.*lang-tmp' -print -quit)"
    rm "$bin/filler"
fi
"$LANG_BIN" --root "$client" upgrade --security
test "$(cat "$client/usr/bin/demo")" = 2.0
mv "$work/offline-metadata" "$work/repo/metadata"

old_root=$root
root=$work/rotated.json
"$TUFTOOL_BIN" root init --version 2 "$root"
"$TUFTOOL_BIN" root gen-rsa-key --role root "$root" "$work/new-root.key"
"$TUFTOOL_BIN" root set-threshold "$root" root 1
for role in targets snapshot timestamp; do
    "$TUFTOOL_BIN" root add-key --role "$role" --key "$work/$role.key" "$root"
    "$TUFTOOL_BIN" root set-threshold "$root" "$role" 1
done
"$TUFTOOL_BIN" root expire "$root" 'in 7 days'
"$TUFTOOL_BIN" root sign --key "$work/new-root.key" "$root"
cp "$root" "$work/new-only.json"
"$TUFTOOL_BIN" root sign --cross-sign "$old_root" --key "$work/root.key" "$root"
fixture "$work/build" 3.0
printf 'new file\n' > "$work/build/usr/bin/demo-new"
digest=$(sha256sum "$work/build/usr/bin/demo-new" | cut -d' ' -f1)
printf 'f %s /usr/bin/demo-new\n' "$digest" >> "$work/build/var/db/lang/demo/files"
publish "$work/build" "$work/next" 2
mv "$work/repo" "$work/old"
mv "$work/next" "$work/repo"
cp "$old_root" "$work/repo/metadata/1.root.json"
cp "$work/new-only.json" "$work/repo/metadata/2.root.json"
if "$LANG_BIN" --root "$client" sync > "$work/error" 2>&1; then
    echo 'TUF accepted a new root without authorization from the old root' >&2
    exit 1
fi
cat "$work/error"
rg -qi 'signature|verify.*root' "$work/error"
cp "$root" "$work/repo/metadata/2.root.json"
"$LANG_BIN" --root "$client" sync
# The apk world file is read after the package files and lang database
# are updated, before the publisher cleans the pending rollback copy.
apk_world=$client/etc/apk/world
cp "$apk_world" "$work/apk-world"
rm "$apk_world"
mkfifo "$apk_world"
interrupt_at_fifo "$apk_world"
rm "$apk_world"
cp "$work/apk-world" "$apk_world"
test "$(cat "$client/usr/bin/demo")" = 3.0
rg -q '^version = "3.0"$' "$client/var/db/lang/demo/meta"
"$LANG_BIN" --root "$client" recover
test "$(cat "$client/usr/bin/demo")" = 2.0
rg -q '^version = "2.0"$' "$client/var/db/lang/demo/meta"
rg -A1 '^P:lang-demo$' "$client/lib/apk/db/installed" | rg -q '^V:2.0-r0$'
test ! -e "$client/usr/bin/demo-new"
test ! -e "$client/var/lib/lang/rollback/demo/recovery.toml"
"$LANG_BIN" --root "$client" upgrade --security
test "$(cat "$client/usr/bin/demo")" = 3.0
test -f "$client/usr/bin/demo-new"
cp "$work/old/metadata/timestamp.json" "$work/repo/metadata/timestamp.json"
if "$LANG_BIN" --root "$client" sync > "$work/error" 2>&1; then
    echo 'TUF accepted an older timestamp' >&2
    exit 1
fi
cat "$work/error"
rg -qi 'rollback|older|lower|previously fetched version' "$work/error"
