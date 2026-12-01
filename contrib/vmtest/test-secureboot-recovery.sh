#!/bin/sh
# Mocked recovery-path tests for the production publish() and tpm_forget() functions.
set -eu
ROOT=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
SOURCE="$ROOT/lang-repo/core/base-system/src/usr/sbin/lange-secureboot"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT HUP INT TERM
MOCK="$T/mock"
mkdir -p "$MOCK"

# Load the real function definitions, omitting only the executable root guard and dispatcher.
sed '/^\[ "$(id -u)" = 0 \]/d; /^case "$1" in/,$d' "$SOURCE" > "$T/functions.sh"

cat > "$MOCK/mountpoint" <<'EOF'
#!/bin/sh
exit 0
EOF
cat > "$MOCK/ls" <<'EOF'
#!/bin/sh
if [ "${1:-}" = /boot/vmlinuz-* ]; then
    printf '%s\n' /boot/vmlinuz-6.2.1 /boot/vmlinuz-6.2.0
else
    exec /bin/ls "$@"
fi
EOF
cat > "$MOCK/awk" <<'EOF'
#!/bin/sh
case " $* " in
    *" /proc/mounts "*) echo /dev/vda1 ;;
    *) exec /usr/bin/awk "$@" ;;
esac
EOF
cat > "$MOCK/cat" <<'EOF'
#!/bin/sh
case "${1:-}" in
    /sys/class/block/vda1/partition) echo 1 ;;
    *) exec /bin/cat "$@" ;;
esac
EOF
cat > "$MOCK/readlink" <<'EOF'
#!/bin/sh
if [ "${1:-}" = -f ] && [ "${2:-}" = /sys/class/block/vda1/.. ]; then
    echo /sys/class/block/vda
else
    exec /usr/bin/readlink "$@"
fi
EOF
cat > "$MOCK/sync" <<'EOF'
#!/bin/sh
echo sync >> "$TEST_ROOT/events"
EOF
cat > "$MOCK/efibootmgr" <<'EOF'
#!/bin/sh
if [ "${1:-}" = -c ]; then
    n=0
    [ ! -f "$TEST_ROOT/create-count" ] || n=$(/bin/cat "$TEST_ROOT/create-count")
    n=$((n + 1)); echo "$n" > "$TEST_ROOT/create-count"
    echo "create $n" >> "$TEST_ROOT/events"
    [ "${FAIL_CREATE_AT:-}" != "$n" ] || exit 1
elif [ "${1:-}" = -C ]; then
    while [ "$1" != -L ]; do shift; done
    echo "create-only" >> "$TEST_ROOT/events"
    printf 'BootOrder: 0001\nBoot0001* LangeOS 6.2.0\nBoot0003* %s\tHD(mock)\n' "$2"
elif [ "${1:-}" = -n ]; then
    echo "boot-next $2" >> "$TEST_ROOT/events"
    [ "${ARM_FAIL:-0}" = 0 ] || exit 1
elif [ "${1:-}" = -B ]; then
    echo "delete $3" >> "$TEST_ROOT/events"
    [ "${FAIL_DELETE:-}" != "$3" ] || exit 1
elif [ "${SCHEDULE_TEST:-0}" = 1 ]; then
    printf '%s\n' 'BootCurrent: 0001' 'BootOrder: 0001' 'Boot0001* LangeOS 6.2.0'
    [ "${FOREIGN_NEXT:-0}" = 0 ] || printf '%s\n' 'BootNext: 0009'
else
    printf '%s\n' 'Boot0001* LangeOS old-one' 'Boot0002 LangeOS old-two'
fi
EOF
cat > "$MOCK/findfs" <<'EOF'
#!/bin/sh
echo /dev/vda2
EOF
cat > "$MOCK/tpm2_createprimary" <<'EOF'
#!/bin/sh
[ "${FAIL_UNSEAL_STAGE:-}" != primary ]
EOF
cat > "$MOCK/tpm2_load" <<'EOF'
#!/bin/sh
[ "${FAIL_UNSEAL_STAGE:-}" != load ]
EOF
cat > "$MOCK/tpm2_unseal" <<'EOF'
#!/bin/sh
[ "${FAIL_UNSEAL_STAGE:-}" != unseal ] || exit 1
printf 'test-luks-key'
EOF
cat > "$MOCK/cryptsetup" <<'EOF'
#!/bin/sh
echo "$*" >> "$TEST_ROOT/events"
[ "${FAIL_LUKS_REMOVE:-0}" != 1 ]
EOF
chmod +x "$MOCK"/*

cat > "$T/harness.sh" <<'EOF'
#!/bin/sh
. "$FUNCTIONS"
D="$TEST_ROOT/etc/lange/secureboot"
ESPD="$TEST_ROOT/esp/EFI/LangeOS"
STUB="$TEST_ROOT/stub.efi"
TPMD="$TEST_ROOT/etc/lange/tpm"
CRYPT="$TEST_ROOT/etc/lange/crypt"
BOOT="$TEST_ROOT/boot"
ESP_MOUNT="$TEST_ROOT/efi"
mkdir -p "$D" "$ESPD" "$TPMD" "$BOOT" "$ESP_MOUNT"
touch "$BOOT/vmlinuz-6.2.1" "$BOOT/vmlinuz-6.2.0"
printf 'cryptroot\n' > "$CRYPT"
printf key > "$TPMD/seal.pub"
printf key > "$TPMD/seal.priv"
state() { return 0; }
check() { return 0; }
esp_rw() { :; }
esp_ro() { echo esp-ro >> "$TEST_ROOT/events"; }
build_uki() { printf signed > "$2"; echo "build $(basename "$2")" >> "$TEST_ROOT/events"; }
sbverify() { echo "verify $3" >> "$TEST_ROOT/events"; return 0; }
case "$1" in
    publish) publish ;;
    schedule) touch "$D/enabled"; SCHEDULE_TEST=1; export SCHEDULE_TEST; schedule 6.2.1 6.2.0 ;;
    forget) tpm_forget ;;
esac
EOF
chmod +x "$T/harness.sh"

new_case() {
    TEST_ROOT="$T/$1"
    mkdir -p "$TEST_ROOT/esp/EFI/LangeOS"
    printf old > "$TEST_ROOT/esp/EFI/LangeOS/langeos-old.efi"
    printf old > "$TEST_ROOT/esp/EFI/LangeOS/vmlinuz-old.efi"
    printf old > "$TEST_ROOT/esp/EFI/LangeOS/initramfs-old.img"
}
run_case() {
    TEST_ROOT="$TEST_ROOT" FUNCTIONS="$T/functions.sh" PATH="$MOCK:$PATH" LANGE_CMDLINE_OK=1 \
        "$T/harness.sh" "$@"
}
fail() { echo "FAIL: $*" >&2; exit 1; }

# Successful replacement: new images and entries precede old-entry deletion and pruning.
new_case publish-ok
run_case publish > "$T/publish-ok.out" 2>&1 || fail "normal publish failed"
[ "$(/bin/cat "$TEST_ROOT/create-count")" = 2 ] || fail "did not create both new firmware entries"
[ ! -e "$TEST_ROOT/esp/EFI/LangeOS/langeos-old.efi" ] || fail "successful publish kept stale UKI"
awk '/^verify / { verified++ } /^sync$/ { synced=1 } /^create / { if (!synced || verified < 2) exit 1; created++ } /^delete / { if (created < 2) exit 1 } END { exit !(verified == 2 && created == 2) }' "$TEST_ROOT/events" || fail "entries were not created after both UKIs were verified and synced"
set -- "$TEST_ROOT"/esp/EFI/LangeOS/langeos-6.2.1-*.efi
[ -e "$1" ] || fail "new signed UKI missing: $(/bin/ls -1 "$TEST_ROOT/esp/EFI/LangeOS")"

# Firmware deletion failure: keep every old image so remaining old boot entries still work.
new_case publish-delete-fails
if FAIL_DELETE=0002 run_case publish > "$T/publish-delete-fails.out" 2>&1; then :; else fail "publish should tolerate old-entry cleanup failure"; fi
[ -e "$TEST_ROOT/esp/EFI/LangeOS/langeos-old.efi" ] || fail "old UKI was deleted while an old entry remained"
[ -e "$TEST_ROOT/esp/EFI/LangeOS/vmlinuz-old.efi" ] || fail "legacy recovery image was deleted after cleanup failure"
grep -q 'could not remove old LangeOS boot entry 0002' "$T/publish-delete-fails.out" || fail "missing cleanup warning"

# New-entry failure: die before deleting any old firmware entry or image.
new_case publish-create-fails
if FAIL_CREATE_AT=2 run_case publish > "$T/publish-create-fails.out" 2>&1; then fail "second entry creation failure was ignored"; fi
grep -q 'could not create the boot entry' "$T/publish-create-fails.out" || fail "missing create failure"
! grep -q '^delete ' "$TEST_ROOT/events" || fail "old firmware entry was deleted after partial replacement"
[ -e "$TEST_ROOT/esp/EFI/LangeOS/langeos-old.efi" ] || fail "old UKI was deleted after partial replacement"

# Arm the verified image only after the journal is durable, preserving BootOrder.
new_case trial
run_case schedule > "$T/trial.out" 2>&1 || { cat "$T/trial.out"; fail "could not schedule trial"; }
grep -Eq '^6\.2\.1 6\.2\.0 0003 langeos-6\.2\.1-.+\.efi$' "$TEST_ROOT/etc/lange/secureboot/trial" || fail "trial record did not match the EFI entry"
awk '/^verify / { verified=1 } /^sync$/ { if (verified) synced=1 } /^create-only$/ { if (!synced) exit 1; created=1; synced=0 } /^boot-next 0003$/ { if (!created || !synced) exit 1; armed=1 } END { if (!armed) exit 1 }' "$TEST_ROOT/events" || fail "trial was armed before verification and sync"
run_case schedule > "$T/trial-retry.out" 2>&1 || fail "consumed trial should leave the default intact"
[ "$(grep -c '^boot-next ' "$TEST_ROOT/events")" = 1 ] || fail "the same kernel was scheduled twice"

new_case foreign-next
if FOREIGN_NEXT=1 run_case schedule > "$T/foreign-next.out" 2>&1; then fail "foreign BootNext was ignored"; fi
[ ! -e "$TEST_ROOT/etc/lange/secureboot/trial" ] || fail "foreign BootNext did not prevent a trial"
! grep -q '^create-only$' "$TEST_ROOT/events" || fail "changed firmware entries with foreign BootNext"

new_case arm-failure
if ARM_FAIL=1 run_case schedule > "$T/arm-failure.out" 2>&1; then fail "firmware arming failure was ignored"; fi
[ ! -e "$TEST_ROOT/etc/lange/secureboot/trial" ] || fail "an unarmed trial blocked retry"
grep -Fxq 'delete 0003' "$TEST_ROOT/events" || fail "failed trial entry was not removed"
run_case schedule > "$T/arm-retry.out" 2>&1 || fail "failed firmware arming could not be retried"

# TPM forget: unseal or LUKS-slot removal failures must preserve TPM blobs; LUKS removal must not run on unseal failure.
new_case tpm-unseal-fails
if FAIL_UNSEAL_STAGE=unseal run_case forget > "$T/tpm-unseal-fails.out" 2>&1; then fail "unseal failure was ignored"; fi
[ -e "$TEST_ROOT/etc/lange/tpm/seal.pub" ] && [ -e "$TEST_ROOT/etc/lange/tpm/seal.priv" ] || fail "TPM blobs were removed after unseal failure"
! grep -q 'luksRemoveKey' "$TEST_ROOT/events" || fail "LUKS slot removal ran after unseal failure"

new_case tpm-luks-fails
if FAIL_LUKS_REMOVE=1 run_case forget > "$T/tpm-luks-fails.out" 2>&1; then fail "LUKS key removal failure was ignored"; fi
[ -e "$TEST_ROOT/etc/lange/tpm/seal.pub" ] && [ -e "$TEST_ROOT/etc/lange/tpm/seal.priv" ] || fail "TPM blobs were removed after LUKS removal failure"
grep -q 'luksRemoveKey' "$TEST_ROOT/events" || fail "LUKS key removal was not attempted"

echo "Secure Boot recovery mocks: 8 scenarios passed"
