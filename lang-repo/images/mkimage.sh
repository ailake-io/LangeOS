#!/bin/sh
# Monta disco bootável (MBR + GRUB i386-pc + ext4) a partir de um rootfs do lang, sem root.
# uso: mkimage.sh <rootfs> <saida.img> [tamanho_MB]
set -e
ROOT=$1 OUT=$2 SIZE=${3:-1500}
G=$ROOT/usr/lib/grub/i386-pc
K=$(ls "$ROOT"/boot/vmlinuz-* | head -n1); K=$(basename "$K")   # the one kernel in this rootfs
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
mkdir -p "$W/root"
tar -C "$ROOT" --exclude=./var/cache/lang -cf - . | tar -C "$W/root" -xpf -
mkdir -p "$W/root/var/cache" "$W/root/boot/grub/i386-pc"
cp "$G"/*.mod "$G"/*.lst "$W/root/boot/grub/i386-pc/"
cat > "$W/root/boot/grub/grub.cfg" <<CFG
serial --unit=0 --speed=115200
terminal_input serial console
terminal_output serial console
set timeout=3
menuentry "LangeOS" {
    linux /boot/$K root=/dev/vda1 rw console=ttyS0 init=/bin/busybox init
}
CFG
"$ROOT/usr/bin/grub-mkimage" -O i386-pc -d "$G" -o "$W/core.img" -p '(hd0,msdos1)/boot/grub' \
    biosdisk part_msdos ext2 normal linux boot configfile serial terminal
cp "$W/core.img" "$G/boot.img" "$W/root/boot/grub/i386-pc/"
rm -f "$OUT"; truncate -s ${SIZE}M "$OUT"
echo 'start=2048, type=83, bootable' | sfdisk -q "$OUT"
# ownership list written by `lang image build --user` ("uid gid path"), applied under fakeroot
fakeroot sh -c '
    if [ -f "$1/.lange-chown" ]; then
        while read -r u g p; do chown -R "$u:$g" "$1/$p"; done < "$1/.lange-chown"
        rm -f "$1/.lange-chown"
    fi
    exec mke2fs -q -t ext4 -L langeos -E offset=1048576 -d "$1" "$2" "$3"' sh "$W/root" "$OUT" $((SIZE-1))M
# grub-bios-setup tenta mapear o diretório para um dispositivo do host (exige
# root/loop); contorno: embute boot.img + core.img no gap do MBR (LBA 1) à mão.
python3 - "$OUT" "$G/boot.img" "$W/core.img" <<'PY'
import struct, sys
out, boot, core = sys.argv[1:]
b = bytearray(open(boot, 'rb').read()); c = bytearray(open(core, 'rb').read())
c += b'\0' * (-len(c) % 512); n = len(c) // 512
assert n < 2047, "core.img não cabe no gap do MBR"
struct.pack_into('<Q', b, 0x5c, 1)                    # kernel_sector = LBA 1
struct.pack_into('<QHH', c, 512 - 12, 2, n - 1, 0x820)  # blocklist: resto do core
with open(out, 'r+b') as f:
    f.write(b[:440])                                  # preserva assinatura/partições
    f.seek(512); f.write(c)
PY
