"""Check BIOS and UEFI live boot for the three reconstructed ISO editions."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from itertools import product
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


def live_boot(iso, firmware, log, timeout):
    with tempfile.TemporaryDirectory(prefix="lange-boot-") as work:
        args = [
            "qemu-system-x86_64", "-accel", "tcg", "-m", "1024", "-smp", "2",
            "-display", "none", "-monitor", "none", "-serial", "stdio",
            "-no-reboot", "-nic", "none",
        ]
        if firmware == "uefi":
            ovmf = Path("/usr/share/OVMF")
            variables = Path(work) / "vars.fd"
            shutil.copyfile(ovmf / "OVMF_VARS_4M.fd", variables)
            args.extend([
                "-machine", "q35", "-drive",
                f"if=pflash,format=raw,readonly=on,file={ovmf / 'OVMF_CODE_4M.fd'}",
                "-drive", f"if=pflash,format=raw,file={variables}",
            ])
        args.extend(["-cdrom", str(iso), "-boot", "d"])
        start = time.monotonic()
        with log.open("wb") as output, subprocess.Popen(
            args, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT,
        ) as vm:
            try:
                while vm.poll() is None and time.monotonic() - start < timeout:
                    if b"LangeOS first-boot setup" in log.read_bytes():
                        return f"PASS after {time.monotonic() - start:.1f}s", True
                    time.sleep(1)
                return f"FAIL: first-boot prompt not reached; log {log}", False
            finally:
                if vm.poll() is None:
                    vm.terminate()
                    try:
                        vm.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        vm.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso_dir", type=Path)
    parser.add_argument("--logs", type=Path, required=True)
    parser.add_argument("--timeout", type=int, default=240)
    opts = parser.parse_args()
    if opts.timeout <= 0:
        parser.error("--timeout must be positive")
    editions = ("server", "desktop", "gaming")
    images = {edition: (opts.iso_dir / f"langeos-{edition}.iso").resolve(strict=True)
              for edition in editions}
    opts.logs.mkdir(parents=True, exist_ok=True)

    def run(case):
        edition, firmware = case
        name = f"{edition}-{firmware}"
        result, ok = live_boot(images[edition], firmware, opts.logs / f"{name}.log", opts.timeout)
        print(f"{name}: {result}", flush=True)
        return ok

    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(run, product(editions, ("bios", "uefi"))))
    return 0 if all(results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
