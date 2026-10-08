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
| Segurança | hardening de kernel/sysctl, firewall deny-by-default, SSH só por chave, builds fail-closed em sandbox, índice assinado, `lange-audit` | revisão de segurança em andamento; validar em CI/VM |
| Atualizações | repositório assinado + pacotes binários + `lang upgrade` (o usuário escolhe; **segurança sempre destacada**) + `lange-update`; ver `UPDATES.md` | cliente pronto e testado; falta hospedar o repositório |
| **Cargas de trabalho** | `lange-stack`: dados (PostgreSQL, Valkey…), ciência de dados, IA (CPU nativo, llama.cpp compilado, PyTorch/TF via contêiner glibc), blockchain (Bitcoin, Geth, IPFS), contêineres (Podman/Docker/k3s); ver `STACKS.md` | em teste |
| Personalização | desktop em texto simples (temas, programas, atalhos), visual próprio LangeOS (verde-azulado escuro) | pronto (VM): temas lange, midnight e paper, painel e launcher verificados |
| **Criptografia de disco** | `lange-install --encrypt`: raiz em LUKS2 (dm-crypt no kernel), `/boot` separado, initramfs próprio (`lange-mkinitramfs`) | pronto (VM, BIOS): instala, pede a senha no boot, `lange-audit` passa |
| **Secure Boot** | `lange-stack install secureboot` + `lange-secureboot enable`: suas próprias chaves, **UKI assinada** (kernel + initramfs + linha de comando) iniciada direto pelo firmware, *lockdown* do kernel, ESP somente leitura; `tpm-seal` abre o disco cifrado pelo TPM 2.0; alerta se Secure Boot/chaves mudarem; recusa raiz sem cifra sem `--allow-unencrypted-root` | UKI/TPM implementados; validar operações de recuperação transacional em CI/VM |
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
| ISO server (live + instalador) | **≤ 60 MiB** | 58,1 MiB (ISO local de 2026-10-06) |
| ISO desktop (kernel gráfico incluso) | ≤ 85 MiB | 66,8 MiB (ISO local de 2026-10-06) |
| Imagem de contêiner mínima (`docker-min`) | ≤ 6 MB | 2,9 MB (Alpine 3.22: 8,6 MB) |
| Imagem de contêiner com `apk`+`lang` (`docker`) | ≤ 15 MB | 12 MB (era 19 MB) |
| Server instalado, RAM ociosa | ≤ 32 MB | 16 MB |
| Desktop com sessão, RAM em uso | ≤ 160 MB | ~100 MB |
| Server, boot até o login | ≤ 10 s (KVM) | a medir em KVM; smoke boot em TCG chegou ao assistente em < 70 s |
| Server, disco instalado | ≤ 150 MB | ~90 MB |

## Linha de base de segurança (`lange-audit` deve passar)

- root bloqueado; nenhuma conta com senha vazia; nenhum UID 0 além do root.
- Portas escutando só as esperadas (server: SSH); firewall com política `drop` na entrada.
- `sysctl` de hardening aplicado (`kptr_restrict`, `dmesg_restrict`, `yama.ptrace_scope`, BPF não privilegiado off).
- Único binário setuid: `doas` (lista de permitidos explícita).
- Diretórios graváveis por todos: só `/tmp` e `/dev/shm`, com sticky bit.
- Modos corretos: `/etc/shadow` 0600, `/root` 0700.

## Fechamento da release 1.0

Os itens abaixo impedem uma release estável. Formatação e Clippy são verificados pelo CI; o workflow também
está configurado para consultar advisories RustSec. A consulta não pôde ser executada nesta máquina por falta
de acesso à rede. Itens que exigem credenciais, infraestrutura ou hardware estão separados para não serem
confundidos com validações locais.

Os tamanhos acima foram lidos dos artefatos locais existentes; eles não foram reconstruídos durante esta rodada.
O boot em TCG confirma inicialização em BIOS/UEFI, mas não mede a meta de performance em KVM.
O teste instalado usou a edição `base` porque não há rede; nela o `lange-audit` avisa que nftables não está
instalado e, por isso, não verifica a política do firewall. A edição `server` inclui nftables, mas não foi
possível testá-la sem baixar os pacotes.

Retentativa nesta máquina em 2026-10-07: `cargo audit` continuou sem acesso ao repositório RustSec; o GitHub
CLI não autenticou e a API não respondeu, então os workflows remotos não puderam ser disparados. `/dev/kvm`
continua ausente. A instalação e o boot BIOS/UEFI passaram em TCG; QEMU não conectou ao `swtpm` porque o
sandbox recusou o socket Unix. O host expõe GPUs Intel e AMD, mas isso não valida drivers do LangeOS em hardware.

### Executável neste repositório/CI

- [x] Verificar formatação Rust e Clippy em cada push e pull request.
- [x] Configurar consulta de advisories RustSec do `Cargo.lock` em CI.
- [x] Testar em QEMU TCG o boot da ISO server por BIOS e UEFI até o assistente de primeiro uso.
- [x] Instalar a edição `base` em disco qcow2 descartável por BIOS; iniciar o sistema instalado por BIOS e UEFI/OVMF e executar `lange-audit` nos dois boots.
- [x] Testar que uma falha tardia no filesystem durante a instalação de arquivos restaura os arquivos já substituídos.
- [x] Preparar workflow de push nesta branch, manual/de release para comparar manifests de builds feitos em workers independentes.
- [ ] Executar `lange-audit` e instalação/atualização/rollback em VMs BIOS e UEFI no CI.
- [ ] Comparar artefatos reprodutíveis entre workers independentes e guardar toolchain/entradas do build.
- [ ] Medir e impor limites de tamanho da ISO desktop, tempo de boot, RAM ociosa e duração de instalação.
- [ ] Testar falhas de atualização por interrupção, disco cheio e reinício, além da recuperação de Secure Boot/LUKS.

### Depende de ambiente externo

- [ ] Criar e proteger a chave de release offline; publicar chave pública e ensaiar rotação/recuperação.
- [ ] Hospedar os canais `develop` e `stable`; testar publicação, promoção e expiração do índice com relógio incorreto.
- [ ] Disponibilizar runners/VMs com namespaces, cgroups e firmware UEFI/TPM para testes integrados.
- [ ] Validar instalação, Wi-Fi, áudio, GPU, suspensão e recuperação em hardware físico representativo.
- [ ] Medir desempenho gráfico/jogos e validar os ajustes térmicos e de energia em máquinas reais.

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
