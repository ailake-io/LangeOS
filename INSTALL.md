# Instalando o LangeOS

Duas ISOs, para dois usos. Ambas são **live + instalador** e ficam pequenas de propósito: o que mais você quiser
(bancos de dados, IA, contêineres, blockchain) é instalado depois, com `lange-stack`.

| ISO | Para quê | Boot/instalação |
|---|---|---|
| `langeos-server.iso` | servidor, Docker host, VM sem tela gráfica (só terminal) | BIOS e UEFI |
| `langeos-desktop.iso` | desktop Wayland leve; edição `desktop` ou `gaming` | BIOS e UEFI |

Requisitos mínimos da máquina (ou VM): 1 GB de RAM (server) / 2 GB (desktop), 4 GB de disco (server) / 8 GB
(desktop), **rede com DHCP** (as edições são baixadas durante a instalação).

> A ISO é para **x86_64**. Raspberry Pi tem imagem própria (`pi`, beta, só testada em QEMU; seção 9).

**O que foi testado:** tudo abaixo foi verificado em **QEMU/KVM** (BIOS e UEFI). **VirtualBox e hardware real não
foram testados**: a seção 1 foi escrita a partir das configurações padrão do VirtualBox e pode precisar de ajuste.

## 1. VirtualBox (passo a passo, não testado)

1. **Nova máquina** → Nome `LangeOS`, ISO: a ISO escolhida, Tipo `Linux`, Versão `Other Linux (64-bit)`.
   Marque **Skip Unattended Installation**.
2. **Hardware**: 2048 MB de RAM (1024 MB basta para o server), 2 CPUs.
3. **Disco**: crie um disco virtual novo, 20 GB (VDI, dinâmico).
4. Antes de iniciar, em **Configurações**:
   - *Sistema → Placa-mãe*: **Habilitar EFI** é opcional. Funciona com BIOS (padrão) e com EFI; use o mesmo modo
     na instalação e nos boots seguintes.
   - *Tela*: Controlador gráfico **VMSVGA**, memória de vídeo 64 MB ou mais (desktop). Não ligue a aceleração 3D.
   - *Armazenamento*: a ISO no leitor óptico; controlador SATA (padrão).
   - *Rede*: NAT (padrão) com adaptador **Intel PRO/1000 MT Desktop** serve; precisa de DHCP.
5. Inicie. O GRUB mostra "LangeOS (live)" e entra sozinho em 3 segundos.

## 2. Instalar (live → disco)

No live não existe senha padrão. O console pede para criar uma conta:

1. Aperte **Enter** no console ("LangeOS first-boot setup") e crie o administrador: usuário (minúsculas), senha de
   8+ caracteres, nome da máquina, fuso horário e, se quiser, uma chave SSH.
2. Entre com essa conta e rode o instalador:

   ```sh
   doas lange-install
   ```

3. Ele pergunta, nesta ordem:
   - **Filesystem** da partição do sistema: `ext4` (padrão), `xfs`, `btrfs` (zstd) ou `f2fs`.
   - **Edição**: `base` (mínimo), `server`, `desktop` ou `gaming`. `desktop` e `gaming` só na ISO desktop.
     Com `base` você instala o resto depois; o sistema bota igual.
   - **Disco**: a lista aparece (ex.: `/dev/sda`). Digite o nome do disco **e depois repita para confirmar**.
     **Todos os dados do disco são apagados.**
   - **Criptografia**: `y` cifra o sistema com **LUKS2**. Baixa o `cryptsetup` pela rede, pede uma senha (duas
     vezes) e depois **a cada boot** (o pedido aparece na tela); sem a senha não há recuperação. Cria uma partição
     `/boot` de 512 MiB sem cifra.
4. Ele particiona (GPT: BIOS boot 1 MiB, EFI 256 MiB, resto = raiz; com `--encrypt` entra um `/boot` de 512 MiB e a raiz fica dentro do LUKS), formata, copia o sistema, instala o GRUB
   (BIOS e UEFI) e, se escolheu uma edição, baixa os pacotes dela pela rede.
5. Ao ver `Installed.`, desligue a VM, **remova a ISO** do leitor e inicie de novo.

Também dá para pular as perguntas: `doas lange-install --fs btrfs --edition desktop --encrypt /dev/sda`.

## 3. Primeiro boot do sistema instalado

O assistente de primeiro boot roda de novo no sistema instalado (a conta do live não é copiada): crie o
administrador. Depois:

- **server**: login no terminal; SSH só por chave (`dropbear`), firewall bloqueando tudo que entra, exceto SSH.
- **desktop/gaming**: faça login no **tty1**; a sessão gráfica (labwc) abre sozinha. No **gaming**, a **Steam já vem
  instalada**: o instalador baixa a Steam do Flathub (Flatpak, cerca de 1,5 GB: é a etapa mais longa da instalação);
  se não havia rede, o primeiro boot repete a tentativa até conseguir (`lange-gaming-setup --status`). Ela aparece no
  menu (Games) e abre também com o comando `steam`. A Steam é um programa glibc de 32 bits, por isso roda dentro do
  seu *runtime* Flatpak; o login e os jogos dependem da sua conta e da sua GPU (no QEMU o vídeo é por software). Atalhos:
  `Super+Enter` terminal, `Super+Espaço` lançador, `Super+Q` fecha janela, `Print` captura de tela.
  Aparência, programas e atalhos são arquivos de texto: `lange-theme list`, `lange-theme set midnight|paper|lange`,
  `lange-theme edit`. Leia `/usr/share/doc/lange-desktop/README`.

## 4. Depois de instalado

O desktop traz menu de programas (clique em **LangeOS** no painel ou botão direito na área de trabalho →
Applications), gerenciador de arquivos (`Super+E` ou **Files** no painel) e ícones próprios que seguem o tema.
Tudo o que você instalar com `.desktop` aparece no menu sozinho (apk, `lang`, Flatpak).

```sh
doas lange-audit              # checagem de segurança do sistema
doas lange-stack list         # edições, bancos de dados, IA, contêineres, blockchain
doas lange-stack install containers
doas lange-update             # atualizações: você escolhe; as de segurança vêm destacadas
doas lang get <pacote>        # pacote binário do repositório assinado
```

Mais segurança e serviços, opcionais:

```sh
doas lange-stack install secureboot     # Secure Boot com as suas chaves (só UEFI)
doas lange-stack install samba          # servidor de arquivos (SMB), ou nfs (NFSv4); a porta só abre se você mandar
doas lange-stack install kof            # linguagem Kof (veja KOF.md)
```

**Secure Boot:** ponha o firmware em *Setup Mode* (apague as chaves do Secure Boot no menu do firmware), depois
`doas lange-secureboot enable` e reinicie; `doas lange-secureboot status` mostra o estado. Para cada um dos dois
kernels mais novos o comando monta **uma imagem unificada (UKI)**: kernel + initramfs + linha de comando num único
programa EFI, assinado com a sua chave e iniciado direto pelo firmware (o GRUB 2.14 não carrega nada sob Secure
Boot sem `shim`, então ele não participa). Trocar qualquer byte da imagem, ou argumentos na entrada do firmware, não
muda o que boota: o firmware recusa a imagem alterada e o *stub* ignora linhas de comando externas. A partição EFI
fica montada **somente leitura**; só o `lange-secureboot` a abre para escrever. Guarde `/etc/lange/secureboot/` em
local seguro. O que o sistema **não** consegue impedir: quem abre o menu do firmware pode apagar as chaves (é assim na UEFI; só a
**senha do firmware** controla isso, e ela não pode ser definida pelo sistema: ponha uma). O que ele faz: a cada boot,
em `lange-audit` e no login, **avisa em vermelho** se o Secure Boot foi desligado ou as chaves apagadas
(`lange-secureboot check`), e o desbloqueio pelo TPM deixa de abrir o disco nesse estado. A raiz sem cifra não é
protegida contra alteração offline: por isso o `lange-secureboot enable` **recusa** uma raiz sem LUKS, a menos que
você aceite com `--allow-unencrypted-root`. Argumentos extras do kernel vão em `/etc/lange/cmdline.extra`. Testado no OVMF do QEMU, junto com LUKS e TPM.

**Desbloqueio pelo TPM 2.0 (opcional, disco cifrado):** com o Secure Boot ligado, `doas lange-secureboot tpm-seal`
guarda no TPM uma chave extra do disco, atrelada ao estado do Secure Boot (PCR 7). Nos boots seguintes o disco abre
sozinho; se o estado mudar (Secure Boot desligado, chaves trocadas, outro sistema), o TPM não libera nada e o
initramfs pede a senha de sempre, que continua válida. `doas lange-secureboot tpm-forget` desfaz. Testado com TPM
virtual (`swtpm`); em hardware real depende do TPM e do firmware.

**Servidor de arquivos:** o Samba (SMB3, assinatura obrigatória, sem convidado) e o NFSv4 vêm com a porta **fechada**
pelo firewall; abra só para a sua rede, ex.: `doas lange-firewall allow 445/tcp samba --from 192.168.0.0/24`.

Mais detalhes: [STACKS.md](STACKS.md) (frameworks), [UPDATES.md](UPDATES.md) (atualizações).

## 5. Problemas comuns

| Sintoma | O que fazer |
|---|---|
| Tela preta logo após o GRUB (VirtualBox) | Gráficos: troque para **VMSVGA**; na ISO server nada de gráfico é necessário |
| `no network` durante a edição | Verifique NAT/DHCP; instale depois com `doas lange-stack install desktop` |
| Boot volta para a ISO | Remova a ISO do leitor ou mude a ordem de boot (disco primeiro) |
| Modo diferente do instalado (BIOS ↔ EFI) | Use o mesmo modo da instalação, ou reinstale |
| Teclado US em vez de ABNT2 | Após instalar: `doas apk add kbd-bkeymaps` e `doas loadkeys br-abnt2` |
| Sem som no VirtualBox | Áudio na VM: controlador **Intel HD Audio** (ou ICH AC97) |

## 6. QEMU (alternativa)

```sh
qemu-img create -f qcow2 disco.qcow2 20G
qemu-system-x86_64 -enable-kvm -m 2048 -smp 2 -cdrom langeos-server.iso -drive file=disco.qcow2,if=virtio -nic user
# UEFI: acrescente  -bios /usr/share/OVMF/OVMF_CODE.fd
```

No QEMU há console serial (`-nographic`) além da tela; no VirtualBox use a tela da VM.

## 7. Gerar a ISO a partir do código

Pré-requisitos do host e a construção do `lang` estão em [BOOTSTRAP.md](BOOTSTRAP.md). Com o `lang` pronto e os
pacotes do core instalados em `$ROOT`:

```sh
lang --root $ROOT --repo lang-repo/core image build --target iso         --out langeos-server.iso
lang --root $ROOT --repo lang-repo/core image build --target iso-desktop --out langeos-desktop.iso
sha256sum langeos-*.iso > SHA256SUMS
```

Orçamentos de tamanho: server ≤ 60 MB, desktop ≤ 85 MB (`RELEASE.md`). O build é reprodutível (`ci.sh`).

## 8. Contêiner (Docker/Podman)

Duas imagens, geradas por `lang image build --target docker-min|docker` (um tar para `docker import`):

| Imagem | Conteúdo | Tamanho |
|---|---|---|
| `docker-min` | musl + busybox + certificados | ~3 MB (o `alpine:3.22` tem 8,6 MB) |
| `docker` | o de cima + `apk` + `lang` (instala pacotes dentro) | ~12 MB |

```sh
lang --root $ROOT --repo lang-repo/core image build --target docker-min --out langeos-min.tar
podman import langeos-min.tar langeos/min
podman run --rm --user nobody --read-only --cap-drop ALL --security-opt no-new-privileges langeos/min /bin/sh
```

Rode como `nobody` e com o sistema de arquivos só de leitura. O `wget` do busybox não valida TLS: para HTTPS use
um programa com TLS próprio (os certificados estão em `/etc/ssl/certs`). Apps Rust estáticos: copie o binário
para a imagem mini (ou para `scratch` junto com os certificados).

## 9. Raspberry Pi (beta)

`lang image build --target pi --lang-bin <lang aarch64> --out pi.img` gera uma imagem de SD (~110 MB) com o **kernel
próprio** `linux-kernel-aarch64` (mainline 6.18, cross-compilado) e o firmware do Raspberry Pi. Grave com
`dd if=pi.img of=/dev/sdX bs=4M conv=fsync` (confira o dispositivo!). **Só foi testada em QEMU** (`-M virt`): o kernel
e o sistema aarch64 bootam até o login. Pi 3, 4 e Zero 2 W são o alvo; o Pi 5 usa o mesmo kernel e é experimental.
Não há teste em hardware real.
