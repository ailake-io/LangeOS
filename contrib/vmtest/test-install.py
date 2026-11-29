"""Install the base edition on a disposable disk and audit its first UEFI boot."""
import os
from pathlib import Path
import re
import sys
import subprocess
import tempfile
import time

if len(sys.argv) not in (2, 3) or (len(sys.argv) == 3 and sys.argv[2] not in ("base", "server")):
    raise SystemExit(f"usage: {sys.argv[0]} SERVER_ISO [base|server]")
iso = Path(sys.argv[1]).resolve(strict=True)
edition = sys.argv[2] if len(sys.argv) == 3 else "base"
live_uefi = os.environ.get("QEMU_LIVE_UEFI") == "1"

with tempfile.TemporaryDirectory(prefix="lange-install-") as work:
    os.environ["TD"] = work
    import vmlib as vm

    def expect(pattern, timeout):
        out = vm.until(pattern, timeout)
        if "[TIMEOUT" in out:
            raise RuntimeError(f"Missing {pattern!r}: {out[-1000:]}")
        return out

    def provision(tag, media, uefi):
        vm.start(media, tag, uefi=uefi, tpm=False, mem=1024)
        vm.wizard("vmadmin")
        vm.login("vmadmin")
        if not re.search(r"^vmadmin$", vm.run("id -un", 30, False), re.M):
            raise RuntimeError(f"{tag}: login failed")
        print(f"{tag}: login verified", flush=True)

    try:
        vm.fresh_disk()
        provision("live-uefi" if live_uefi else "live-bios", str(iso), live_uefi)
        vm.send(f"doas lange-install --fs ext4 --edition {edition} /dev/vda\n")
        expect("password:", 30)
        vm.send("Test1234!\n")
        expect("confirm:", 30)
        vm.send("/dev/vda\n")
        expect("Encrypt", 30)
        start = time.monotonic()
        vm.send("n\n")
        out = expect(r"Installed\.|error:", 600)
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
    finally:
        vm.kill_all()
        for proc in vm.procs:
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
