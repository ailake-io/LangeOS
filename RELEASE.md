# LangeOS 1.0: escopo fechado

Objetivo: um sistema que se **instala, se usa e se atualiza** com segurança, dentro de orçamentos fixos de
performance e tamanho. O que não está abaixo em "Entra" fica para depois da 1.0, de propósito.

## Entra na 1.0

| Área | Entrega | Estado |
|---|---|---|
| Edições | **server** (terminal), **desktop** (Wayland leve com perfil gamer), docker, wsl | pronto (VM) |
| Instalação | uma ISO por edição (server ≤ 60 MB, desktop ≤ 85 MB) + `lange-install` (GPT, BIOS+UEFI, escolha de filesystem); o conjunto da edição vem pela rede | em teste |
| **Filesystems** | ext4, **xfs, btrfs (zstd), f2fs** como raiz; FAT/exFAT/NTFS, FUSE, overlay, squashfs, NFS/SMB cliente; ferramentas e ACLs | kernel + instalador: em teste |
| **Básico de distro** | man pages (mandoc), nano, bash, tzdata, teclados (kbd), htop, curl/rsync/tmux, iproute2/ethtool/pciutils/usbutils/smartmontools, ferramentas de disco | pronto nos manifestos (`basics.toml`) |
| Login/contas | root bloqueado, sem senha padrão, assistente de primeiro boot, `doas` | pronto |
| Rede | DHCP com fio, Wi-Fi (`iwd`) no desktop | pronto (Wi-Fi só com radios virtuais) |
| Segurança | hardening de kernel/sysctl, firewall deny-by-default, SSH só por chave, builds em sandbox, índice assinado, `lange-audit` | `lange-audit` pronto |
| Atualizações | repositório assinado + pacotes binários + `lang upgrade` (o usuário escolhe; **segurança sempre destacada**) + `lange-update`; ver `UPDATES.md` | cliente pronto e testado; falta hospedar o repositório |
| **Cargas de trabalho** | `lange-stack`: dados (PostgreSQL, Valkey…), ciência de dados, IA (CPU nativo, llama.cpp compilado, PyTorch/TF via contêiner glibc), blockchain (Bitcoin, Geth, IPFS), contêineres (Podman/Docker/k3s); ver `STACKS.md` | em teste |
| Personalização | desktop em texto simples (temas, programas, atalhos), visual próprio LangeOS (verde-azulado escuro) | pronto (VM): temas lange, midnight e paper, painel e launcher verificados |
| **Criptografia de disco** | `lange-install --encrypt`: raiz em LUKS2 (dm-crypt no kernel), `/boot` separado, initramfs próprio (`lange-mkinitramfs`) | pronto (VM, BIOS): instala, pede a senha no boot, `lange-audit` passa |
| **Secure Boot** | `lange-stack install secureboot` + `lange-secureboot enable`: suas próprias chaves, **UKI assinada** (kernel + initramfs + linha de comando) iniciada direto pelo firmware, *lockdown* do kernel, ESP somente leitura; `tpm-seal` abre o disco cifrado pelo TPM 2.0; avisa em alto e bom som (boot, login, `lange-audit`) se o Secure Boot for desligado/chaves apagadas; recusa raiz sem cifra sem `--allow-unencrypted-root` | pronto (VM/OVMF + swtpm): bota assinado, recusa imagem adulterada, ignora argumentos injetados, funciona com LUKS; o TPM só libera a chave com o Secure Boot ligado |
| **Servidor de arquivos** | stacks `samba` (SMB3, assinatura obrigatória, sem convidado) e `nfs` (só NFSv4; precisa do `/etc/services` do sistema) | Samba: pronto (VM); NFS: montou por loopback na VM |
| **Linguagem Kof** | stack `kof` (compilador no contêiner glibc); programas `--profile freestanding` rodam direto no LangeOS; ver `KOF.md` | pronto (VM) |
| **Steam (gaming)** | instalada por padrão no perfil gaming (Flatpak do Flathub, runtime com Mesa 32 bits); `lange-gaming-setup` instala no fim da instalação ou no primeiro boot | verificado na VM: instala, aparece no menu e abre até a tela de login; **jogos e GPU real não testados** |
| Raspberry Pi | imagem aarch64 com **kernel próprio** (`linux-kernel-aarch64`, cross-compilado) | beta: só testada em QEMU, sem hardware real |

**Princípio:** a ISO traz só o necessário para instalar; tudo o mais (edições, bancos, IA, contêineres) é
instalado depois com `lange-stack`, sem reinstalar o sistema. `lang get` traz pacotes binários do repositório
assinado (ex.: kernel gráfico) para um sistema que começou mínimo.

## Orçamentos (verificados no CI e em `lange-audit`)

| Métrica | Orçamento | Hoje |
|---|---|---|
| ISO server (live + instalador) | **≤ 60 MB** | 51 MB |
| ISO desktop (kernel gráfico incluso) | ≤ 85 MB | a medir |
| Imagem de contêiner mínima (`docker-min`) | ≤ 6 MB | 2,9 MB (Alpine 3.22: 8,6 MB) |
| Imagem de contêiner com `apk`+`lang` (`docker`) | ≤ 15 MB | 12 MB (era 19 MB) |
| Server instalado, RAM ociosa | ≤ 32 MB | 16 MB |
| Desktop com sessão, RAM em uso | ≤ 160 MB | ~100 MB |
| Server, boot até o login | ≤ 10 s (KVM) | a medir |
| Server, disco instalado | ≤ 150 MB | ~90 MB |

## Linha de base de segurança (`lange-audit` deve passar)

- root bloqueado; nenhuma conta com senha vazia; nenhum UID 0 além do root.
- Portas escutando só as esperadas (server: SSH); firewall com política `drop` na entrada.
- `sysctl` de hardening aplicado (`kptr_restrict`, `dmesg_restrict`, `yama.ptrace_scope`, BPF não privilegiado off).
- Único binário setuid: `doas` (lista de permitidos explícita).
- Diretórios graváveis por todos: só `/tmp` e `/dev/shm`, com sticky bit.
- Modos corretos: `/etc/shadow` 0600, `/root` 0700.

## Fica para depois da 1.0

Hardware real (nenhum teste fora de VM/QEMU); Pi 5 (mesmo kernel, experimental);
`rustc` a partir do source; ferramentas de host herméticas (bison/meson); instalador gráfico;
Portage (decisão: não incluir).

## Ordem de execução

1. `lange-audit` + orçamentos no CI.
2. Instalador com edições pela rede (ISO continua pequena).
3. Sistema de atualização (repositório assinado, binpkgs, `lang upgrade`, `lange-update`).
4. Tema/personalização do desktop.
5. Medir, fechar a RC1, documentar, publicar na `develop`.
