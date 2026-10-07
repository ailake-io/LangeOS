# Bootstrap do LangeOS (guia estilo LFS)

Caminho **realmente executado** neste repositório para obter um sistema que boota
a partir de um host Linux qualquer. Difere do §6 da spec em um ponto: em vez de
`chroot` + `mount --bind`, o `lang` instala em um diretório (`--root`, estilo
DESTDIR) e as imagens são montadas sem root. O chroot continua possível, mas não
é necessário.

## 0. Pré-requisitos do host

`lang doctor` verifica tudo abaixo e diz o que instalar.

Ferramentas de build usadas pelas receitas (desvio documentado: não são
construídas pelo `lang` ainda): `gcc`, `make`, `bison`, `flex`, `python3`,
`meson`, `ninja`, `pkg-config`, `perl`. Para imagens: `qemu-img`, `sfdisk`,
`mke2fs`, `fakeroot`, `python3`. Para testar: `qemu-system-x86_64`.

Opcional: `kernel.apparmor_restrict_unprivileged_userns=0` (Ubuntu 24.04+) ou o perfil
`contrib/apparmor/lang-unshare` (não testado; **equivale em exposição** a desligar o sysctl, só para o
`unshare`: use em máquina de build/dev, não em host compartilhado) para o sandbox de build (`unshare`). Sem namespaces, o `lang` falha fechado. Para receitas locais que você confia, o escape hatch explícito é `LANG_ALLOW_UNSANDBOXED=1`.
Receitas locais sem índice assinado também exigem `LANG_ALLOW_UNSIGNED_REPO=1`; o CI usa essa opção apenas para testar o checkout local. Não use esses overrides com receitas de terceiros.
Com o sandbox, cada passo roda com o host e o rootfs alvo **somente-leitura** (só o
diretório de build e tmpfs privados de 512 MiB em `/tmp` e `/var/tmp` são graváveis; os tmpfs são `noexec`) e **sem rede**; receitas que
precisam baixar algo no build declaram `[build] network = true`.
O ambiente do build é limpo: HOME e TMPDIR ficam na árvore temporária do pacote, e segredos e sockets da sessão do usuário não são herdados.
`JOBS` é limitado pelos CPUs e pela memória disponível, incluindo limites de cgroup; isso reduz pressão concorrente, mas não substitui uma quota agregada de RAM/CPU por build. Quando cgroups delegados não estão disponíveis, os limites efetivos são o namespace de processos, os tmpfs limitados, core dumps desativados e descritores limitados.

## 1. Compilar o `lang`

```sh
cd lang && cargo build --release        # ou x86_64-unknown-linux-musl p/ binário estático
```

## 2. Instalar o sistema base

Todos os comandos apontam para um root de trabalho e o repositório de receitas:

```sh
L="lang --root /tmp/lange-core --repo lang-repo/core"
```

Ordem usada (cada `install` resolve dependências sozinho; a ordem abaixo só
evita surpresas e mostra as camadas):

| Camada | Pacotes |
|---|---|
| Toolchain musl | `musl`, `linux-headers`, `binutils`, `gcc`, `m4`, `make` |
| Bibliotecas | `zlib`, `openssl`, `libcap`, `bsd-compat-headers` (cdefs/queue/tree que o musl não traz) |
| Userspace | `busybox`, `openrc`, `ca-certificates`, `alpine-keys`, `apk-tools`, `lang` |
| Layout | `base-layout` (FHS, passwd/group, inittab, fstab, rede DHCP, banco vazio do apk, `lange-tune`) |
| Boot | `grub` (i386-pc), `linux-kernel` |

```sh
$L install base-layout && $L install apk-tools && $L install openrc
$L install lang && $L install grub && $L install linux-kernel
```

Notas que custaram tempo:

- **Kernel**: `objtool` exige `libelf` (headers). Sem `libelf-dev` no host, a
  receita extrai o `.deb` no diretório de build (`apt-get download`, sem root).
- **GRUB**: precisa de `sys/cdefs.h` → pacote `bsd-compat-headers`.
- **apk**: o banco precisa de `/etc/apk/world` e `/lib/apk/db/installed`
  (`base-layout`). Pacotes do `lang` que o `apk` poderia reinstalar (ex.: `musl`)
  declaram `apk_provides` na receita; o `lang` registra um stanza virtual
  `lang-<pkg>` no banco e no `world` do `apk`.
- `lang` recusa instalar pacote/arquivo que o `apk` já gerencia (§3.8).

## 3. Hardening e assinatura (opcionais)

```sh
printf '[features]\nglobal=["hardened"]\n' > /tmp/lange-core/etc/lang/lang.toml  # PIE/SSP/FORTIFY/RELRO
lang --repo lang-repo/core index > lang-repo/core/INDEX
rsign sign -s repo.key -x lang-repo/core/INDEX.minisig lang-repo/core/INDEX     # ou minisign -S
# chave pública em <root>/etc/lang/repo.pub: sync/install passam a exigir INDEX válido
```

## 4. Gerar imagens

```sh
$L image build --target docker   # tar do rootfs: docker import langeos-docker.tar langeos:dev
$L image build --target wsl      # wsl --import
$L image build --target qcow2    # disco MBR + GRUB + ext4 (lang-repo/images/mkimage.sh)
```

Manifestos e limites de tamanho: `lang-repo/images/<target>.toml`. O build falha
se estourar `max_mb`.

## 5. Bootar

```sh
qemu-system-x86_64 -m 256 -nographic -drive file=langeos-qcow2.qcow2,format=qcow2,if=virtio \
    -nic user,model=virtio-net-pci
# login: root (senha vazia — apenas desenvolvimento)
apk update && apk add jq curl     # funciona: rede via udhcpc, chaves do Alpine
```

Medido: boot em 256 MB de RAM, ~10 MB usados ocioso, imagem qcow2 ~44 MB.

## 5a. Manter o sistema enxuto

Compilar na máquina do usuário não deixa lixo: ao terminar cada instalação o `lang` apaga a árvore de
build (só ficam os arquivos instalados; `--keep-build` ou `[build] keep = true` mantêm).
`lang clean [--sources|--all]` limpa o que sobrou e os caches, `lang depclean` lista (e com `--yes`
remove) o que só foi instalado para compilar (gcc, headers…), e `lang mark NOME explicit` protege um pacote.

## 5b. Edições: server e desktop (gamer)

| Edição | Comando | O que é |
|---|---|---|
| **server** | `lang image build --target server` | Só terminal (VM/bare metal). SSH (dropbear), chrony, firewall nftables, syslog, cron. Kernel enxuto `linux-kernel`. ~54 MB, ~16 MB de RAM. |
| **docker** / **wsl** | `--target docker`, `--target wsl` | O mesmo userland sem kernel/boot (containers e WSL). |
| **desktop** | `--target desktop` | Wayland leve: `labwc`, `foot`, painel `yambar`, lançador `fuzzel`, papel de parede. Kernel `linux-kernel-ui`. |
| **gaming** | `--target gaming` | `desktop` + Mesa/Vulkan, PipeWire, SDL2, RetroArch, OpenTTD, Luanti, Flatpak (Steam via Flatpak). A edição gráfica principal. |
| **iso** / **qcow2** | `--target iso`, `--target qcow2` | Sistema base live (initramfs) / disco bootável. |

Kernels: `linux-kernel` (virtio/serial, sem DRM/áudio) para server/iso/qcow2 e `linux-kernel-ui`
(feature `desktop`+`gaming`: DRM/KMS, input, USB, áudio, 32 bits, NTSYNC, gamepads; GPUs reais como
módulos) para as edições gráficas. Ambos com hardening (KASLR, strict RWX, usercopy/heap hardening,
YAMA, sem /dev/mem, kexec off, BBR, kernel comprimido com zstd).

### Instalar em disco (ISO)

Bootar o ISO (BIOS ou UEFI), fazer o assistente, e: `doas lange-install /dev/vda` (apaga o disco).
Layout GPT: 1 MiB `bios_grub`, 256 MiB ESP FAT32, resto ext4; GRUB para BIOS e UEFI (`EFI/BOOT/BOOTX64.EFI`),
kernel acha a raiz por `root=PARTUUID` (sem initramfs). O sistema novo não herda contas do live e
pergunta o administrador no primeiro boot. Validado no QEMU em BIOS e em UEFI (OVMF).

### Contas e login

Sem senha padrão e **root bloqueado** (`!` no `/etc/shadow`). Duas formas de criar o administrador:

```sh
# 1) no build (CI/cloud): pula o assistente
lang image build --target server --user admin --password-hash "$(mkpasswd -m sha512)" \
    --ssh-key ~/.ssh/id_ed25519.pub --hostname srv01
# 2) no primeiro boot: o assistente `lange-setup` pergunta usuário, senha (mín. 8), hostname, fuso, chave SSH.
```

O usuário entra em `wheel` (`doas`, setuid, com senha e `persist`; execuções vão para o syslog) e nos
grupos `audio video input seat`. No **desktop** o login é no `tty1`; a sessão Wayland sobe do
`/etc/profile.d/lange-desktop.sh` depois do login (nunca como root). SSH: dropbear sem root e, com chave,
sem senha.

### Segurança, tamanho e performance (padrões)

- `sysctl` de hardening (`kptr_restrict`, `dmesg_restrict`, `yama.ptrace_scope`, BPF não privilegiado off,
  proteções de links/FIFOs, `rp_filter`, `syncookies`, ...) + performance (BBR/fq, `somaxconn`, `tcp_fastopen`).
- `fstab` com `nosuid,nodev` (e `noexec` em `/dev/shm`); `/proc` com `hidepid=2`; umask 027; core dumps off.
- Firewall nftables negando entrada (só SSH com limite, ICMP, DHCP).
- Sem PAM e sem systemd: BusyBox + OpenRC + dropbear + doas; build dos pacotes em sandbox somente-leitura.
- I/O scheduler por tipo de disco, zram dimensionado pela RAM e `jobs` pelo número de CPUs (`lange-tune`).

### Desktop

```sh
$L install linux-kernel-ui desktop-session base-system doas
$L image build --target gaming --user gamer --password-hash "$H" --hostname lange-pc
qemu-system-x86_64 -m 2048 -device virtio-vga -device virtio-keyboard-pci -device virtio-mouse-pci \
    -drive file=langeos-gaming.qcow2,format=qcow2,if=virtio -nic user,model=virtio-net-pci
```

Wi-Fi: kernel `-ui` com cfg80211/mac80211 e drivers Intel/Realtek/Atheros como módulos, `iwd` (faz DHCP/DNS sozinho)
e firmware enxuto (~35 MB; MediaTek/ath11k/Broadcom ficam de fora: `apk add linux-firmware-mediatek`). Uso: `iwctl station wlan0 connect SSID`.
Validado em VM com radios virtuais (`mac80211_hwsim`); não testado com AP real.

Atalhos: `Super+Enter` terminal, `Super+Espaço` lançador, `Super+Q` fechar, `Print` captura (grim).
Em VM usa o renderer pixman; em hardware real, Mesa. Flatpak é opcional; Snap não é suportado.

Armadilhas encontradas (todas corrigidas):
- merged-usr + pacotes do Alpine: arquivos reais em `/bin`/`/sbin` com symlinks cruzados (ex.: `udevadm`)
  viravam loops; `lang image build` detecta e restaura o arquivo real do `.apk`.
- um wrapper de compilador com `-static` também linkava `.so` (libcap): gerou uma biblioteca quebrada
  que derrubava o `start-stop-daemon` com SIGSEGV. Wrappers devem excluir `-shared`.
- `fs::copy` do Rust aplica o modo antes de escrever e o kernel limpa o setuid: reaplicar o modo depois.
- tar/cpio gravavam o uid do usuário de build: forçar owner 0 (`HeaderMode::Deterministic`, `cpio -R 0:0`).

## 5c. Raspberry Pi (aarch64)

```sh
# 1) lang estático para aarch64 (precisa de gcc-aarch64-linux-gnu só para as deps em C)
cd lang && CC_aarch64_unknown_linux_musl=aarch64-linux-gnu-gcc AR_aarch64_unknown_linux_musl=aarch64-linux-gnu-ar \
  CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
  CFLAGS_aarch64_unknown_linux_musl="-U_FORTIFY_SOURCE -D_FORTIFY_SOURCE=0 -fno-stack-protector" \
  cargo build --release --target aarch64-unknown-linux-musl
# 2) imagem SD (MBR: FAT32 de boot com firmware+kernel, ext4 de raiz)
lang image build --target pi --lang-bin target/aarch64-unknown-linux-musl/release/lang \
    --user pi --password-hash "$(mkpasswd -m sha512)" --hostname lange-pi
dd if=langeos-pi.img of=/dev/sdX bs=4M conv=fsync          # Pi 3/4/5, Zero 2 W
```

A política do sistema (`base-layout`, `base-system`: contas, login, hardening, serviços) é a nossa e não
depende de arquitetura; os binários vêm do repositório aarch64 do Alpine (`musl`, `busybox`, `openrc`,
`dropbear`, `chrony`, ...) e o kernel é o `linux-rpi` do Alpine com o firmware `raspberrypi-bootloader`
(desvio: não é o nosso kernel endurecido). O `apk` roda com `--no-scripts` e o `lang image build` cria os
links do BusyBox via `qemu-aarch64`. Validado só no QEMU `-M raspi3b`: kernel, raiz ext4, OpenRC, `dropbear`,
`cron` e o prompt de login no `tty1`. **Nunca rodou em hardware real**; Pi 5 e Wi-Fi/Bluetooth não testados.

## 6. CI

`./ci.sh` roda os testes, verifica a sintaxe dos scripts, instala pacotes em dois roots limpos e compara os
manifestos de hash (reprodutibilidade). `IMAGES=1 IMAGES_ROOT=<root> ./ci.sh`
também gera as imagens e aplica os limites. Use `PKGS="..."` com o conjunto
completo do `core` num runner dedicado (horas, por causa de gcc/binutils).

## Pendências conhecidas

- `iso` é live (rootfs em initramfs); o instalador em disco existe (`doas lange-install`).
- Toolchain Rust dentro do sistema (self-hosting): a receita `rust` não existe.
- aarch64: só a imagem do Pi (binários do Alpine); falta cruzar as receitas do `core` (gcc/binutils parametrizados).
- Senha de root vazia; sem `shadow`.
