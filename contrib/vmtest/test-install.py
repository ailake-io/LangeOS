"""Install a LangeOS edition on a disposable disk and verify its first UEFI boot."""
import os
from pathlib import Path
import re
import sys
import subprocess
import tempfile
import time

if len(sys.argv) not in (2, 3) or (
    len(sys.argv) == 3 and sys.argv[2] not in ("base", "server", "desktop", "gaming")
):
    raise SystemExit(f"usage: {sys.argv[0]} ISO [base|server|desktop|gaming]")
iso = Path(sys.argv[1]).resolve(strict=True)
edition = sys.argv[2] if len(sys.argv) == 3 else "base"
live_uefi = os.environ.get("QEMU_LIVE_UEFI") == "1"
graphical = edition in ("desktop", "gaming")

with tempfile.TemporaryDirectory(prefix="lange-install-") as work:
    os.environ["TD"] = work
    import vmlib as vm

    def expect(pattern, timeout):
        out = vm.until(pattern, timeout)
        if "[TIMEOUT" in out:
            raise RuntimeError(f"Missing {pattern!r}: {out[-1000:]}")
        return out

    def provision(tag, media, uefi):
        vm.start(media, tag, uefi=uefi, tpm=False, mem=3072 if graphical else 1024, audio=graphical)
        vm.wizard("vmadmin")
        vm.login("vmadmin")
        if not re.search(r"^vmadmin$", vm.run("id -un", 30, False), re.M):
            raise RuntimeError(f"{tag}: login failed")
        print(f"{tag}: login verified", flush=True)

    try:
        vm.fresh_disk(size="16G" if graphical else "6G")
        provision("live-uefi" if live_uefi else "live-bios", str(iso), live_uefi)
        vm.send(f"doas lange-install --fs ext4 --edition {edition} /dev/vda\n")
        expect("password:", 30)
        vm.send("Test1234!\n")
        expect("confirm:", 30)
        vm.send("/dev/vda\n")
        expect("Encrypt", 30)
        start = time.monotonic()
        vm.send("n\n")
        out = expect(r"Installed\.|error:", 1200 if graphical else 600)
        if "Installed." not in out:
            raise RuntimeError(out[-1000:])
        print(f"Installation after final confirmation: {time.monotonic() - start:.1f}s", flush=True)
        if "[TIMEOUT]" in vm.run("doas sync", 60):
            raise RuntimeError("Guest sync did not finish")

        provision("installed-uefi", None, True)
        print(vm.run("uname -r; df -k /; grep -E 'MemTotal|MemAvailable' /proc/meminfo", 30, False))
        print(vm.run("du -kx -d 2 /boot /usr /var /lib 2>/dev/null | sort -nr | head -25", 60, False))
        audit = vm.run("doas lange-audit; rc=$?; echo AUDIT_RC=$rc", 90)
        print(audit)
        if not re.search(r"^AUDIT_RC=0$", audit, re.M):
            raise RuntimeError("Installed system did not pass lange-audit")
        if edition == "server":
            rules = vm.run("doas nft list ruleset; rc=$?; echo NFT_RC=$rc", 60)
            print(rules)
            if not re.search(r"^NFT_RC=0$", rules, re.M) or not re.search(
                r"hook input[^\n]*policy drop", rules
            ):
                raise RuntimeError("Installed server has no active default-drop input policy")
        if graphical:
            print(vm.run(
                "doas sh -c 'rc-service udev status; rc-service udev-trigger status; "
                "ls -l /run/udev/control; cat /proc/asound/cards; "
                "ls -l /dev/snd; lsmod | grep snd; "
                "dmesg | grep -Ei \"snd|hda|audio|alsa\" | tail -25'",
                45,
            ))
            vm.hmp("sendkey ctrl-alt-f1")
            time.sleep(1)
            vm.typ("vmadmin\n")
            time.sleep(2)
            vm.typ("Test1234!\n")
            check = vm.run(
                'for i in $(seq 1 90); do pid=$(pgrep -u "$(id -u)" -x labwc | head -1); '
                '[ -n "$pid" ] && [ -S "/tmp/xdg-$(id -u)/wayland-0" ] && break; sleep 1; done; '
                'test -n "$pid" && test -S "/tmp/xdg-$(id -u)/wayland-0"; echo WAYLAND_RC=$?; '
                'export XDG_RUNTIME_DIR="/tmp/xdg-$(id -u)"; '
                'export DBUS_SESSION_BUS_ADDRESS="$(tr "\\0" "\\n" <"/proc/$pid/environ" | '
                'sed -n \'s/^DBUS_SESSION_BUS_ADDRESS=//p\')"; '
                'for i in $(seq 1 20); do wpctl status && break; sleep 1; done; '
                'wpctl status >/dev/null; echo PIPEWIRE_RC=$?; '
                'for i in $(seq 1 30); do wpctl inspect @DEFAULT_AUDIO_SINK@ >/dev/null 2>&1 && '
                'wpctl inspect @DEFAULT_AUDIO_SOURCE@ >/dev/null 2>&1 && break; sleep 1; done; '
                'cat /proc/asound/cards; ls -l /dev/snd; '
                'wpctl inspect @DEFAULT_AUDIO_SINK@ >/dev/null; echo AUDIO_SINK_RC=$?; '
                'wpctl inspect @DEFAULT_AUDIO_SOURCE@ >/dev/null; echo AUDIO_SOURCE_RC=$?; '
                'dbus-send --session --print-reply --reply-timeout=20000 '
                '--dest=org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop '
                'org.freedesktop.DBus.Introspectable.Introspect | grep -o org.freedesktop.portal.ScreenCast; '
                'echo PORTAL_RC=$?',
                185, False,
            )
            print(check)
            for feature in ("WAYLAND", "PIPEWIRE", "AUDIO_SINK", "AUDIO_SOURCE", "PORTAL"):
                if not re.search(rf"^{feature}_RC=0$", check, re.M):
                    raise RuntimeError(f"{feature} verification failed")
            if os.environ.get("QEMU_TEST_AUDIO_IO") == "1":
                tools = vm.run("doas apk add --no-cache pipewire-tools; echo TOOLS_RC=$?", 120)
                print(tools)
                if not re.search(r"^TOOLS_RC=0$", tools, re.M):
                    raise RuntimeError("Could not install audio test tools")
                audio = vm.run(
                    r"""d=$(mktemp -d); ( """
                    r"""printf 'RIFF\244\076\000\000WAVEfmt \020\000\000\000\001\000\001\000\100\037\000\000\200\076\000\000\002\000\020\000data\200\076\000\000'; """
                    r"""dd if=/dev/zero bs=16000 count=1 2>/dev/null """
                    r""") > "$d/play.wav"; timeout 20 pw-play "$d/play.wav"; echo PLAY_RC=$?; """
                    # pw-record can return 1 when stopped by a signal. Validate the WAV payload.
                    r"""timeout -s TERM -k 3 6 pw-record --verbose "$d/record.wav"; """
                    r"""echo PW_RECORD_STATUS=$?; bytes=$(stat -c %s "$d/record.wav" 2>/dev/null || echo 0); """
                    r"""echo RECORD_BYTES=$bytes; """
                    r"""if [ "$bytes" -gt 44 ] && """
                    r"""[ "$(dd if="$d/record.wav" bs=1 count=4 2>/dev/null)" = RIFF ]; then echo RECORD_RC=0; """
                    r"""else echo RECORD_RC=1; fi; rm -rf "$d" """,
                    60, False,
                )
                print(audio)
                for feature in ("PLAY", "RECORD"):
                    if not re.search(rf"^{feature}_RC=0$", audio, re.M):
                        raise RuntimeError(f"{feature} verification failed")
        if edition == "gaming":
            steam = vm.run("lange-gaming-setup --status; lange-gaming-check", 90, False)
            print(steam)
            if not re.search(r"^done$", steam, re.M):
                raise RuntimeError("Steam setup did not complete")
    finally:
        vm.kill_all()
        for proc in vm.procs:
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
