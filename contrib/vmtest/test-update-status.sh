#!/bin/sh
# Run the production scripts against disposable paths and controlled command failures.
set -eu
ROOT=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
SRC="$ROOT/lang-repo/core/base-system/src"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/root/boot/grub" "$T/root/etc/lange/secureboot" "$T/root/lib/modules" "$T/root/usr/bin"
sed "s|/etc/lang/lang.toml|$T/lang.toml|g; s|/run/reboot-required|$T/reboot-required|g" \
    "$SRC/usr/sbin/lange-update" > "$T/update"
sed "s|/boot|$T/root/boot|g; s|/lib/modules|$T/root/lib/modules|g; s|/etc/lange/secureboot|$T/root/etc/lange/secureboot|g; s|/proc/cmdline|$T/cmdline|g" \
    "$SRC/usr/sbin/lange-update-grub" > "$T/grub"
sed "s|/boot|$T/root/boot|g; s|/etc/lange/secureboot|$T/root/etc/lange/secureboot|g; s|/proc/cmdline|$T/cmdline|g" \
    "$SRC/usr/sbin/lange-boot-confirm" > "$T/confirm"
sed "s|/usr/bin|$T/root/usr/bin|g" "$SRC/etc/apk/commit_hooks.d/lange-mount-mode" > "$T/mount-mode"
printf 'root=PARTUUID=test rootfstype=ext4 console=ttyS0,115200\n' > "$T/cmdline"
printf '[update]\nurl = "file:///channel"\n' > "$T/lang.toml"
touch "$T/reboot-required" "$T/root/boot/vmlinuz-1" "$T/root/boot/vmlinuz-2"
export EVENTS="$T/events" REAL_MV
REAL_MV=$(command -v mv)
export PATH="$T/bin:$PATH"

cat > "$T/bin/id" <<'EOF'
#!/bin/sh
echo 0
EOF
cat > "$T/bin/uname" <<'EOF'
#!/bin/sh
echo "${RUNNING:-1}"
EOF
cat > "$T/bin/grub-editenv" <<'EOF'
#!/bin/sh
file=$1
case "$2" in
    create) touch "$file" ;;
    list) cat "$file" ;;
    set)
        shift 2
        for pair do
            sed -i "/^${pair%%=*}=/d" "$file"
            printf '%s\n' "$pair" >> "$file"
        done ;;
esac
EOF
cat > "$T/bin/lang" <<'EOF'
#!/bin/sh
echo "lang $*" >> "$EVENTS"
case "$1:$2" in
    sync:) exit "${SYNC_RC:-0}" ;;
    upgrade:--check) exit "${CHECK_RC:-0}" ;;
    upgrade:*) exit "${UPGRADE_RC:-0}" ;;
esac
EOF
cat > "$T/bin/apk" <<'EOF'
#!/bin/sh
echo "apk $*" >> "$EVENTS"
case "$1" in
    update) exit "${APK_INDEX_RC:-0}" ;;
    list) test "${APK_PENDING:-0}" = 0 || echo 'demo-2.0-r0'; exit "${APK_LIST_RC:-0}" ;;
    upgrade|add) exit "${APK_UPGRADE_RC:-0}" ;;
esac
EOF
cat > "$T/bin/lange-update-grub" <<'EOF'
#!/bin/sh
echo refresh-grub >> "$EVENTS"
exit "${GRUB_RC:-0}"
EOF
cat > "$T/bin/lange-secureboot" <<'EOF'
#!/bin/sh
echo "secureboot $*" >> "$EVENTS"
exit "${SIGN_RC:-0}"
EOF
cat > "$T/bin/mv" <<'EOF'
#!/bin/sh
if [ "${MV_FAIL:-0}" = 1 ]; then exit 13; fi
exec "$REAL_MV" "$@"
EOF
chmod +x "$T/bin/"*

expect_status() {
    want=$1; shift
    got=0
    "$@" > "$T/out" 2>&1 || got=$?
    if [ "$got" -ne "$want" ]; then
        cat "$T/out" >&2
        printf 'Expected status %s, got %s from %s\n' "$want" "$got" "$*" >&2
        exit 1
    fi
}

expect_status 0 sh "$T/update" --security
grep -q 'reboot to use it' "$T/out"
: > "$EVENTS"
expect_status 7 env SYNC_RC=7 sh "$T/update" --security
grep -qx 'lang upgrade --security' "$EVENTS"
grep -qx refresh-grub "$EVENTS"
expect_status 4 env SYNC_RC=4 sh "$T/update" --sync-only
: > "$EVENTS"
expect_status 9 env UPGRADE_RC=9 sh "$T/update" --all
! grep -Eq '^(refresh-grub|apk )' "$EVENTS"
expect_status 11 env GRUB_RC=11 sh "$T/update" --security
grep -q 'resolve this before rebooting' "$T/out"
! grep -q 'reboot to use it' "$T/out"
expect_status 8 env APK_PENDING=1 APK_UPGRADE_RC=8 sh "$T/update" --all <<'EOF'
all
EOF
expect_status 1 env APK_PENDING=1 sh "$T/update" --check
expect_status 2 env CHECK_RC=2 APK_PENDING=1 sh "$T/update" --check
expect_status 3 env APK_LIST_RC=8 sh "$T/update" --check
expect_status 3 env SYNC_RC=8 sh "$T/update" --check

expect_status 0 sh "$T/grub"
envfile="$T/root/boot/grub/grubenv"
grep -Fxq 'lange_confirmed=lange-1' "$envfile"
grep -Fxq 'lange_next=lange-2' "$envfile"
grep -q 'if save_env lange_next; then' "$T/root/boot/grub/grub.cfg"
if command -v grub-script-check >/dev/null 2>&1; then
    expect_status 0 grub-script-check "$T/root/boot/grub/grub.cfg"
fi
grub-editenv "$envfile" set lange_next=
expect_status 0 sh "$T/grub"
grep -Fxq 'lange_next=' "$envfile"
expect_status 0 env RUNNING=2 sh "$T/confirm"
grep -Fxq 'lange_confirmed=lange-1' "$envfile"
printf 'root=PARTUUID=test lange.boot_trial=1\n' > "$T/cmdline"
expect_status 1 sh "$T/confirm"
expect_status 0 env RUNNING=2 sh "$T/confirm"
grep -Fxq 'lange_confirmed=lange-2' "$envfile"
grep -q '1 (previous)' "$T/root/boot/grub/grub.cfg"
cp "$T/root/boot/grub/grub.cfg" "$T/previous-grub"
expect_status 13 env MV_FAIL=1 sh "$T/grub"
cmp "$T/previous-grub" "$T/root/boot/grub/grub.cfg"
test -z "$(find "$T/root/boot/grub" -name 'grub.cfg.*' -print)"
expect_status 2 sh "$T/grub" --keep 0
test -f "$T/root/boot/vmlinuz-1"
touch "$T/root/etc/lange/secureboot/enabled" "$T/root/boot/vmlinuz-3"
expect_status 10 env SIGN_RC=10 sh "$T/grub" --keep 1
test -f "$T/root/boot/vmlinuz-1"
expect_status 0 sh "$T/grub" --keep 1
grep -Fxq 'secureboot schedule 3 1' "$EVENTS"
test -f "$T/root/boot/vmlinuz-1"
test ! -e "$T/root/boot/vmlinuz-2"

MOUNT="$T/root/usr/bin/mount"
touch "$MOUNT"
chmod 4755 "$MOUNT"
expect_status 0 sh "$T/mount-mode" post-commit
test -u "$MOUNT"
touch "$T/root/usr/bin/efi-updatevar"
chmod 0755 "$T/root/usr/bin/efi-updatevar"
expect_status 0 sh "$T/mount-mode" pre-commit
test -u "$MOUNT"
expect_status 0 sh "$T/mount-mode" post-commit
test ! -u "$MOUNT"
test -x "$MOUNT"
expect_status 0 sh "$T/mount-mode" post-commit
test ! -u "$MOUNT"

echo 'Update status, boot menu and mount hardening checks passed'
