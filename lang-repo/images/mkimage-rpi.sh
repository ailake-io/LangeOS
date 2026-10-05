#!/bin/sh
# Raspberry Pi SD image (MBR: FAT32 boot with firmware+kernel, ext4 root), without root.
# usage: mkimage-rpi.sh <stage> <out.img> [size_mb]
set -e
STAGE=$1 OUT=$2 SIZE=${3:-2048}
BOOTMB=256
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
ID=$(od -An -N4 -tx4 /dev/urandom | tr -d ' ')          # MBR disk signature -> root=PARTUUID=<id>-02
rm -f "$OUT"; truncate -s ${SIZE}M "$OUT"
printf 'label: dos\nlabel-id: 0x%s\nstart=2048, size=%sM, type=c\ntype=83\n' "$ID" "$BOOTMB" | sfdisk -q "$OUT"

# firmware config: 64-bit kernel, serial console on, no splash
cat > "$STAGE/boot/config.txt" <<CFG
arm_64bit=1
kernel=vmlinuz-rpi
enable_uart=1
disable_splash=1
gpu_mem=16
CFG
printf 'root=PARTUUID=%s-02 rootfstype=ext4 rootwait rw console=serial0,115200 console=tty1 init=/bin/busybox init\n' "$ID" > "$STAGE/boot/cmdline.txt"

# boot partition (FAT32) built as a file, then written at 1 MiB
truncate -s ${BOOTMB}M "$W/boot.img"
mkfs.vfat -F32 -n LANGEBOOT "$W/boot.img" >/dev/null
for f in "$STAGE"/boot/*; do mcopy -s -i "$W/boot.img" "$f" ::/; done
dd if="$W/boot.img" of="$OUT" bs=1M seek=1 conv=notrunc status=none

# root partition (ext4) without /boot content
mkdir -p "$W/root"
tar -C "$STAGE" --exclude=./boot -cf - . | tar -C "$W/root" -xpf -
mkdir -p "$W/root/boot"
OFFSET=$(( (2048 + BOOTMB * 2048) * 512 ))
ROOTKB=$(( (SIZE * 2048 - 2048 - BOOTMB * 2048) / 2 ))
fakeroot sh -c '
    if [ -f "$1/.lange-chown" ]; then
        while read -r u g p; do chown -R "$u:$g" "$1/$p"; done < "$1/.lange-chown"
        rm -f "$1/.lange-chown"
    fi
    exec mke2fs -q -t ext4 -L langeos -E offset=$2 -d "$1" "$3" "$4"k' sh "$W/root" "$OFFSET" "$OUT" "$ROOTKB"
