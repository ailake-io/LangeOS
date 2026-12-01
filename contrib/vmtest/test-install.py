"""Install a LangeOS edition on a disposable disk, audit it and optionally test recovery."""
import json
import os
from pathlib import Path
import re
import shutil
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
installed_firmware = os.environ.get("QEMU_INSTALLED_FIRMWARE", "uefi")
if installed_firmware not in ("bios", "uefi"):
    raise SystemExit("QEMU_INSTALLED_FIRMWARE must be bios or uefi")
installed_uefi = installed_firmware == "uefi"
fixture = os.environ.get("QEMU_RECOVERY_FIXTURE")
if fixture:
    fixture = Path(fixture).resolve(strict=True)
metrics_path = os.environ.get("QEMU_METRICS")
secure_boot = os.environ.get("QEMU_SECURE_BOOT") == "1"
tpm = os.environ.get("QEMU_TPM") == "1"
if tpm and not secure_boot:
    raise SystemExit("QEMU_TPM requires QEMU_SECURE_BOOT=1")
if secure_boot and (not live_uefi or not installed_uefi or fixture):
    raise SystemExit("QEMU_SECURE_BOOT requires UEFI for both boots and runs separately from QEMU_RECOVERY_FIXTURE")
memory_mib = 3072 if graphical or secure_boot else 1024
network = secure_boot or edition != "base"
metrics = {
    "edition": edition,
    "installed_firmware": installed_firmware,
    "live_firmware": "uefi" if live_uefi else "bios",
    "acceleration": "tcg" if os.environ.get("QEMU_ACCEL") == "tcg" else "kvm",
    "memory_mib": memory_mib,
    "vcpus": 2,
    "iso_bytes": iso.stat().st_size,
}

with tempfile.TemporaryDirectory(prefix="lange-install-") as work:
    os.environ["TD"] = work
    import vmlib as vm

    def expect(pattern, timeout):
        out = vm.until(pattern, timeout)
        if "[TIMEOUT" in out:
            raise RuntimeError(f"Missing {pattern!r}: {out[-1000:]}")
        return out

    def login():
        expect("login:", 300)
        vm.send("vmadmin\n")
        expect("Password:", 30)
        vm.send("Test1234!\n")
        expect(r"\$ $", 30)
        if not re.search(r"^vmadmin$", vm.run("id -un", 30, False), re.M):
            raise RuntimeError("guest login failed")

    def unlock_encrypted_root():
        expect("Run /init", 300)
        # The passphrase is requested on the VM's VGA console.
        time.sleep(8)
        vm.typ(vm.PASS)

    def provision(tag, media, uefi):
        started = vm.start(media, tag, uefi=uefi, tpm=tpm, mem=memory_mib, audio=graphical,
                           fixture=fixture if media is None else None, network=network)
        if secure_boot and media is None:
            unlock_encrypted_root()
        expect("setup. Press Enter", 300)
        metrics[f"{tag}_prompt_seconds"] = round(time.monotonic() - started, 2)
        vm.send("\n")
        for prompt, response in (
            ("Username:", "vmadmin"),
            (r"Password \(min 8 chars\):", "Test1234!"),
            ("Repeat password:", "Test1234!"),
            ("Hostname", ""),
        ):
            expect(prompt, 30)
            vm.send(response + "\n")
        out = expect("Timezone|SSH public key", 30)
        if "Timezone" in out:
            vm.send("\n")
            expect("SSH public key", 30)
        vm.send("\n")
        login()
        print(f"{tag}: login verified", flush=True)

    def guest_check(command, marker, timeout=90):
        out = vm.run(command, timeout)
        print(out, flush=True)
        if "@@DONE@@" not in out or not re.search(marker, out, re.M):
            raise RuntimeError(f"Guest did not report {marker}")

    def verify_recovery():
        guest_check(
            "doas sh -c 'set -e; mkdir -p /var/tmp/lange-vm-test; mount -t iso9660 -o ro /dev/vdb /mnt; "
            "cp -R /mnt/. /var/tmp/lange-vm-test/; umount /mnt; "
            "sh /var/tmp/lange-vm-test/recovery.sh stage'",
            r"^VM_UPDATE_INTERRUPTED$",
            timeout=150,
        )
        # Kill the VM, not just the client. The boot service should recover while the local channel is absent.
        vm.procs[-1].kill()
        vm.procs[-1].wait(timeout=10)
        vm.start(None, "recovered", uefi=installed_uefi, tpm=tpm, mem=memory_mib,
                 network=network, fixture=fixture, audio=graphical)
        login()
        guest_check("doas sh /var/tmp/lange-vm-test/recovery.sh verify", r"^VM_UPDATE_RECOVERED$")

    def verify_secure_boot():
        guest_check(
            "doas sh -c 'set -e; lange-stack install --yes secureboot; lange-secureboot enable; "
            "sync; echo SECURE_BOOT_ENROLLED'",
            r"^SECURE_BOOT_ENROLLED$",
            timeout=480,
        )
        vm.start(None, "secure-boot", uefi=True, tpm=tpm, mem=memory_mib)
        unlock_encrypted_root()
        login()
        guest_check(
            "doas sh -c 'set -e; lange-secureboot check; "
            "cryptsetup status cryptroot | grep LUKS2; lange-audit; echo SECURE_BOOT_LUKS_VERIFIED'",
            r"^SECURE_BOOT_LUKS_VERIFIED$",
        )
        if tpm:
            vm.send("doas lange-secureboot tpm-seal; echo TPM_SEAL_RC=$?\n")
            expect("Enter any existing passphrase:", 60)
            vm.send(vm.PASS)
            expect(r"TPM_SEAL_RC=0[\r\n]", 180)
            vm.start(None, "tpm-auto-unlock", uefi=True, tpm=True, mem=memory_mib)
            # Reach login without typing a disk passphrase. Initramfs messages go to VGA.
            login()
            guest_check("doas lange-secureboot check; echo TPM_BOOT_RC=$?", r"^TPM_BOOT_RC=0$")
        # Clear only the disposable VM's firmware variables, retaining its encrypted disk.
        vm.send("doas poweroff\n")
        deadline = time.monotonic() + 90
        process = vm.procs[-1]
        while process.poll() is None and time.monotonic() < deadline:
            if "password:" in vm.rd(1):
                vm.send("Test1234!\n")
        process.wait(timeout=5)
        shutil.copyfile("/usr/share/OVMF/OVMF_VARS_4M.fd", Path(work) / "vars.fd")
        vm.start(None, "secure-boot-keys-cleared", uefi=True, tpm=tpm, mem=memory_mib)
        unlock_encrypted_root()
        login()
        guest_check(
            "doas sh -c 'set -e; if lange-secureboot check --quiet; then exit 1; fi; "
            "grep -q \"SECURE BOOT IS OFF\" /run/lange-secureboot-alert; "
            "cryptsetup status cryptroot | grep LUKS2; echo SECURE_BOOT_LOSS_DETECTED'",
            r"^SECURE_BOOT_LOSS_DETECTED$",
        )

    try:
        vm.fresh_disk(size="16G" if graphical else "6G")
        provision("live-uefi" if live_uefi else "live-bios", str(iso), live_uefi)
        encrypt = " --encrypt" if secure_boot else ""
        vm.send(f"doas lange-install --fs ext4 --edition {edition}{encrypt} /dev/vda\n")
        expect("password:", 30)
        vm.send("Test1234!\n")
        expect("confirm:", 30)
        vm.send("/dev/vda\n")
        start = time.monotonic()
        if secure_boot:
            for prompt in ("Enter passphrase", "Verify passphrase", "Enter passphrase for"):
                response = expect(f"{prompt}|error:", 180)
                if "error:" in response:
                    raise RuntimeError(response[-1000:])
                vm.send(vm.PASS)
        else:
            expect("Encrypt", 30)
            start = time.monotonic()
            vm.send("n\n")
        out = expect(r"Installed\.|error:", 1200 if graphical else 600)
        if "Installed." not in out:
            raise RuntimeError(out[-1000:])
        metrics["install_seconds"] = round(time.monotonic() - start, 2)
        print(f"Installation after final confirmation: {metrics['install_seconds']:.1f}s", flush=True)
        if "[TIMEOUT]" in vm.run("doas sync", 60):
            raise RuntimeError("Guest sync did not finish")

        provision(f"installed-{installed_firmware}", None, installed_uefi)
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
        if metrics_path:
            # The graphical checks activate the desktop before sampling memory.
            time.sleep(15)
            sample = vm.run(
                "awk '/^MemTotal:/ {t=$2} /^MemAvailable:/ {a=$2} END {print \"RAM_KIB=\" t-a}' /proc/meminfo; "
                "df -Pk / | awk 'NR==2 {print \"DISK_KIB=\" $3}'",
                30, False,
            )
            for name in ("RAM", "DISK"):
                match = re.search(rf"^{name}_KIB=(\d+)$", sample, re.M)
                if not match or int(match[1]) <= 0:
                    raise RuntimeError(f"Missing {name} measurement: {sample}")
                metrics[f"{name.lower()}_kib"] = int(match[1])
            Path(metrics_path).write_text(json.dumps(metrics, indent=2) + "\n")
        if fixture:
            verify_recovery()
        if secure_boot:
            verify_secure_boot()
    finally:
        vm.kill_all()
        for proc in vm.procs:
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
