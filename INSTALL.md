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

**O que foi testado:** QEMU/KVM (BIOS e UEFI) e **VirtualBox 7.2.6** (instalar, bootar e `lange-audit`; sessão
gráfica no desktop e no gaming; Steam instalada no gaming). **Hardware real não foi testado.**

## 1. VirtualBox (passo a passo, testado no 7.2.6)

ISOs prontas em `release/virtualbox/` (confira com `sha256sum -c SHA256SUMS`): `langeos-server.iso`,
`langeos-desktop.iso`, `langeos-gaming.iso`. Use **uma VM por ISO**.

### 1.1 Criar a VM

1. Abra o VirtualBox → **Nova** (*New*).
2. **Nome**: `LangeOS-server` (ou `-desktop`, `-gaming`). **Imagem ISO**: a ISO escolhida.
   **Tipo**: `Linux`. **Versão**: `Other Linux (64-bit)`.
3. Marque **Skip Unattended Installation** (senão o VirtualBox tenta instalar sozinho e falha).
4. **Hardware**:

   | ISO | Memória | CPUs |
   |---|---|---|
   | server | 1024 MB | 1-2 |
   | desktop | 2048 MB | 2 |
   | gaming | 3072 MB | 2 |

   **EFI**: deixe desmarcado (BIOS) ou marque; os dois funcionam. Use o mesmo modo na instalação e depois.
5. **Disco rígido**: criar novo, VDI, dinâmico. **4 GB** (server) ou **8 GB ou mais** (desktop/gaming; a Steam
   e os jogos pedem mais, 20 GB é confortável).
6. Concluir (*Finish*).

### 1.2 Ajustar as configurações (antes de iniciar)

Selecione a VM → **Configurações** (*Settings*):

- **Sistema → Placa-mãe**: em *Habilitar EFI* use o modo escolhido no passo 4 acima.
- **Tela** (desktop e gaming):
  - *Controlador gráfico*: **VMSVGA**
  - *Memória de vídeo*: **128 MB**
  - *Habilitar aceleração 3D*: **desmarcado**
- **Armazenamento**: a ISO no leitor óptico, o disco no controlador **SATA** (padrão).
- **Rede**: *Adaptador 1* → **NAT**, avançado → tipo **Intel PRO/1000 MT Desktop (82540EM)**.
  A instalação baixa pacotes, então precisa de rede com DHCP (o NAT já dá).
- **Áudio** (desktop/gaming): controlador **Intel HD Audio**.
- **USB**: controlador **USB 3.0 (xHCI)** e dispositivo apontador **Tablet USB** (mouse sem captura).

### 1.3 Iniciar e instalar

1. **Iniciar**. O GRUB mostra "LangeOS (live)" e entra sozinho em 3 segundos.
2. Siga a seção 2 abaixo (criar o administrador, `doas lange-install`). Atalho:
   `doas lange-install --fs ext4 --edition desktop /dev/sda` (`server` ou `gaming` nas outras ISOs).
3. Ao ver `Installed.`: **Máquina → Fechar → Desligar**, depois em *Configurações → Armazenamento* **remova a ISO**
   do leitor, e inicie a VM de novo.
4. **Desktop/gaming**: no login do tty1 digite usuário e senha; a sessão gráfica sobe sozinha (uns 20-40 s).
   No gaming a Steam está no menu *LangeOS*.

### 1.4 Se algo não funcionar

| Sintoma | O que fazer |
|---|---|
| Tela preta após o login (desktop) | Confirme **VMSVGA** com 128 MB e 3D desmarcado |
| Não entra na ISO | Confirme que o disco não é o primeiro dispositivo de boot (*Sistema → Ordem de boot*: óptico primeiro) |
| Instalação sem rede / não baixa edição | *Rede* em NAT, adaptador ligado e cabo conectado |
| Sem som | *Áudio* → Intel HD Audio |
| Entrada e saída aparecem, mas o áudio trava | Com Intel HD Audio e 4096 MB no Desktop, experimente o ajuste de driver abaixo. Outra opção testada é usar 2048 MB no Desktop ou 3072 MB no Gaming. |

Em uma VM Desktop com UEFI, 4096 MB e VirtualBox 7.2.6, a reprodução e a
captura travaram com `position_fix=0` (automático) e passaram com
`position_fix=1`. Aplique o ajuste dentro da VM e reinicie:

```sh
doas sh -c 'mkdir -p /etc/modprobe.d && printf "%s\n" "options snd_hda_intel position_fix=1" > /etc/modprobe.d/lange-vbox-hda.conf'
doas reboot
```

Para voltar à configuração automática, remova
`/etc/modprobe.d/lange-vbox-hda.conf` e reinicie a VM.

As ISOs do commit `cca165a` foram instaladas e passaram no `lange-audit` em BIOS e EFI nas três edições.
O Desktop em BIOS e EFI com 2048 MB e o Gaming em EFI com 3072 MB também passaram em reprodução e captura
de áudio virtual. Nos testes de compartilhamento de tela, o portal entregou um quadro de 1280 × 800 com
seleção automática do monitor na VM. No Gaming com 3072 MB, a Steam Flatpak concluiu a atualização inicial
e exibiu a tela de login. Jogos e aceleração 3D continuam pendentes.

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

  As edições desktop e gaming incluem PipeWire e WirePlumber para áudio.
  Aplicativos compatíveis podem usar os portais da sessão Labwc para selecionar
  arquivos e compartilhar a tela. A configuração usa GTK para os diálogos e
  wlroots para captura e compartilhamento.
  No menu do desktop, **Getting started** reúne conexão Wi-Fi, dispositivos de
  áudio, monitores e instalação opcional do Firefox.

  Rode `lange-gaming-check` no terminal da sessão gráfica para identificar o
  dispositivo Vulkan, detectar renderização por software e conferir se a Steam
  Flatpak consegue acessar um dispositivo de renderização. A Steam exige pelo
  menos 3 GiB livres para iniciar a instalação. O QCOW2 gaming oferece 32 GiB de
  capacidade virtual. Reserve espaço adicional para os jogos.

  **Ajustes de desempenho do gaming** (`lange-gaming-tune`, serviço ligado a cada boot; `lange-gaming-tune status`
  mostra o que está valendo; opções em `/etc/lange/gaming.conf`):
  - governor da CPU `performance` (em notebook, `schedutil`); `vm.max_map_count=1048576` (muitos jogos e o Proton
    travam sem isso). A mitigação de split lock mantém o padrão do kernel, com
    desativação opcional em `/etc/lange/gaming.conf`;
  - **zram** (swap comprimido na RAM, 50% da RAM) e escalonador de I/O por tipo de disco (`none` no NVMe);
  - áudio PipeWire de baixa latência (256 amostras a 48 kHz, ~5 ms);
  - **emuladores**: RetroArch com núcleos NES/SNES/GB/GBA/N64/NDS/PS1, Dolphin (GameCube/Wii), PPSSPP e DOSBox
    Staging; controles Xbox/PlayStation (DualSense incluído)/Switch com vibração. PS2, PS3 e Switch não existem no
    Alpine: use o Flatpak (`flatpak install flathub net.pcsx2.PCSX2`). Sem Bluetooth e sem NVIDIA proprietária
    (só AMD e Intel). Só a parte de configuração foi verificada em VM; **FPS, GPU real e emuladores não foram medidos**.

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
