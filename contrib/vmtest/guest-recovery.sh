#!/bin/sh
# Executed only inside a disposable installed VM, with disposable TUF metadata.
set -eu
export LC_ALL=C
work=/var/tmp/lange-vm-test
bin=/opt/lange-vm-test
journal=/var/lib/lang/rollback/demo/recovery.toml
cd "$work"

use_version() {
    ln -sfn "repo-$1" channel
    lang sync
}

assert_version() {
    test "$(cat "$bin/demo")" = "$1"
    grep -Fxq "version = \"$1\"" /var/db/lang/demo/meta
    grep -A1 '^P:lang-demo$' /lib/apk/db/installed | grep -Fxq "V:$1-r0"
}

case "$1" in
    stage)
        cp root.json /etc/lang/update.root.json
        printf '[update]\nprotocol = "tuf"\nurl = "file://%s/channel"\n' "$work" > /etc/lang/lang.toml
        use_version 1
        lang get demo
        assert_version 1.0
        use_version 2

        # Fill only the installation filesystem, leaving staging and journals writable.
        cp "$bin/demo" "$work/demo.original"
        mount -t tmpfs -o size=1m,nodev,nosuid tmpfs "$bin"
        trap 'umount "$bin"' EXIT
        cp "$work/demo.original" "$bin/demo"
        if dd if=/dev/zero of="$bin/filler" bs=4096 count=512 > error.log 2>&1; then
            echo 'could not fill the guest filesystem' >&2
            exit 1
        fi
        grep -qi 'No space left on device' error.log
        if lang upgrade --security > error.log 2>&1; then
            echo 'upgrade succeeded on a full guest filesystem' >&2
            exit 1
        fi
        grep -qi 'No space left on device' error.log
        assert_version 1.0
        umount "$bin"
        trap - EXIT
        lang upgrade --security
        assert_version 2.0
        use_version 3

        # Block apk registration after the new files and lang database are written.
        # Restore apk's pathname before the host powers off the guest.
        cp /etc/apk/world /etc/apk/world.vm-test
        trap 'mv -f /etc/apk/world.vm-test /etc/apk/world' EXIT
        rm /etc/apk/world
        mkfifo /etc/apk/world
        lang upgrade --security > interrupted.log 2>&1 &
        updater=$!
        for attempt in $(seq 1 450); do
            if [ -f "$journal" ] && [ "$(cat "$bin/demo")" = 3.0 ] &&
                    grep -Fxq 'version = "3.0"' /var/db/lang/demo/meta &&
                    grep -Eq '^(wait_for_partner|fifo_open)$' "/proc/$updater/wchan"; then
                kill -0 "$updater"
                mv -f /etc/apk/world.vm-test /etc/apk/world
                trap - EXIT
                rm channel
                sync
                echo 'VM_UPDATE_INTERRUPTED'
                exit 0
            fi
            kill -0 "$updater" || break
            sleep 0.1
        done
        cat interrupted.log >&2
        exit 1
        ;;
    verify)
        test ! -e channel
        assert_version 2.0
        test ! -e "$journal"
        use_version 3
        lang upgrade --security
        assert_version 3.0
        test ! -e "$journal"
        echo 'VM_UPDATE_RECOVERED'
        ;;
    *) exit 2 ;;
esac
