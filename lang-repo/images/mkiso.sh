#!/bin/sh
# ISO live bootável (BIOS, El Torito + GRUB) a partir de um rootfs do lang, sem root.
# O rootfs inteiro vai num initramfs (cpio.gz) carregado em RAM; kernel e GRUB ficam na mídia.
# uso: mkiso.sh <rootfs> <saida.iso>
set -e
ROOT=$1 OUT=$2
G=$ROOT/usr/lib/grub/i386-pc
K=$(ls "$ROOT"/boot/vmlinuz-* | head -n1); K=$(basename "$K")   # the one kernel in this rootfs
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
ISO=$W/iso; mkdir -p "$ISO/boot/grub/i386-pc"
# initramfs sem kernel nem grub (já estão na mídia); /init = busybox init (lê /etc/inittab)
(cd "$ROOT" && find . -path ./boot -prune -o -path ./usr/lib/grub -prune -o -path ./var/cache/lang -prune -o -print \
    | cpio -o -H newc -R 0:0 --quiet) | gzip -6 > "$ISO/boot/initramfs.cpio.gz"
cp "$ROOT/boot/$K" "$ISO/boot/"
cp "$G"/*.mod "$G"/*.lst "$G"/*.img "$ISO/boot/grub/i386-pc/"
# modules of the other platform + kernel metadata: used by lange-install, not by the live boot
if [ -d "$ROOT/usr/lib/grub/x86_64-efi" ]; then
    mkdir -p "$ISO/boot/grub/x86_64-efi"
    cp "$ROOT"/usr/lib/grub/x86_64-efi/*.mod "$ROOT"/usr/lib/grub/x86_64-efi/*.lst "$ROOT"/usr/lib/grub/x86_64-efi/*.img "$ISO/boot/grub/x86_64-efi/" 2>/dev/null
    cp "$ROOT"/usr/lib/grub/x86_64-efi/*.exec "$ISO/boot/grub/x86_64-efi/" 2>/dev/null || true
fi
cp "$ROOT"/boot/System.map-* "$ROOT"/boot/config-* "$ISO/boot/" 2>/dev/null || true
cat > "$ISO/boot/grub/grub.cfg" <<CFG
serial --unit=0 --speed=115200
terminal_input console serial
terminal_output console serial
set timeout=3
menuentry "LangeOS (live)" {
    linux /boot/$K console=tty0 console=ttyS0,115200 rdinit=/bin/busybox init
    initrd /boot/initramfs.cpio.gz
}
CFG
"$ROOT/usr/bin/grub-mkimage" -O i386-pc -d "$G" -o "$W/core.img" -p '(cd)/boot/grub' \
    biosdisk iso9660 normal linux boot configfile serial terminal gzio search
cat "$G/cdboot.img" "$W/core.img" > "$ISO/boot/grub/eltorito.img"
# UEFI: a small FAT image holding GRUB as the removable-media loader, found through the ISO file system
EFI_ARGS=""
if [ -d "$ROOT/usr/lib/grub/x86_64-efi" ] && command -v mformat >/dev/null; then
    printf 'search --no-floppy --file --set=root /boot/grub/grub.cfg\nset prefix=($root)/boot/grub\n' > "$W/efi-early.cfg"
    "$ROOT/usr/bin/grub-mkimage" -O x86_64-efi -d "$ROOT/usr/lib/grub/x86_64-efi" -c "$W/efi-early.cfg" -o "$W/BOOTX64.EFI" \
        -p /boot/grub iso9660 part_gpt part_msdos fat search normal linux boot configfile serial terminal gzio efi_gop efi_uga
    truncate -s 6M "$ISO/boot/grub/efi.img"
    mformat -i "$ISO/boot/grub/efi.img" ::   # no -F: a 6 MB image cannot be FAT32
    mmd -i "$ISO/boot/grub/efi.img" ::/EFI ::/EFI/BOOT
    mcopy -i "$ISO/boot/grub/efi.img" "$W/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
    EFI_ARGS="-eltorito-alt-boot -e boot/grub/efi.img -no-emul-boot -isohybrid-gpt-basdat"
fi
xorriso -as mkisofs -quiet -o "$OUT" -b boot/grub/eltorito.img -no-emul-boot -boot-load-size 4 \
    -boot-info-table $EFI_ARGS -V LANGEOS "$ISO"
