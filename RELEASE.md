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
| Segurança | hardening de kernel/sysctl, firewall deny-by-default, SSH só por chave, builds fail-closed em sandbox, índice assinado, `lange-audit` | CI, auditoria RustSec e cenários Secure Boot/LUKS em QEMU passaram; falta validação de instalação completa e hardware |
| Atualizações | repositório assinado + pacotes binários + `lang upgrade` (o usuário escolhe; **segurança sempre destacada**) + `lange-update`; ver `UPDATES.md` | cliente, quóruns e rotação com sobreposição testados localmente com chaves descartáveis; falta chave de produção, ensaio de recuperação, hospedagem e validação dos canais |
| **Cargas de trabalho** | `lange-stack`: dados (PostgreSQL, Valkey…), ciência de dados, IA (CPU nativo, llama.cpp compilado, PyTorch/TF via contêiner glibc), blockchain (Bitcoin, Geth, IPFS), contêineres (Podman/Docker/k3s); ver `STACKS.md` | em teste |
| Personalização | desktop em texto simples (temas, programas, atalhos), visual próprio LangeOS (verde-azulado escuro) | pronto (VM): temas lange, midnight e paper, painel e launcher verificados |
| **Criptografia de disco** | `lange-install --encrypt`: raiz em LUKS2 (dm-crypt no kernel), `/boot` separado, initramfs próprio (`lange-mkinitramfs`) | pronto (VM, BIOS): instala, pede a senha no boot, `lange-audit` passa |
| **Secure Boot** | `lange-stack install secureboot` + `lange-secureboot enable`: suas próprias chaves, **UKI assinada** (kernel + initramfs + linha de comando) iniciada direto pelo firmware, *lockdown* do kernel, ESP somente leitura; `tpm-seal` abre o disco cifrado pelo TPM 2.0; alerta se Secure Boot/chaves mudarem; recusa raiz sem cifra sem `--allow-unencrypted-root` | QEMU/KVM com OVMF e TPM virtual validou raiz cifrada, boot com Secure Boot e alerta após remoção das chaves; testes de instalação/recuperação em CI e hardware seguem pendentes |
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
| ISO server (live + instalador) | **≤ 60 MiB** | 55,7 MiB (`cca165a`) |
| ISO desktop (kernel gráfico incluso) | ≤ 85 MiB | 64,4 MiB (`cca165a`) |
| Imagem de contêiner mínima (`docker-min`) | ≤ 6 MB | 2,9 MB (Alpine 3.22: 8,6 MB) |
| Imagem de contêiner com `apk`+`lang` (`docker`) | ≤ 15 MB | 12 MB (era 19 MB) |
| Server instalado, RAM ociosa | ≤ 32 MB | 119 MiB (`cca165a`, KVM) |
| Desktop com sessão, RAM em uso | ≤ 160 MB | 293 MiB (`cca165a`, KVM) |
| Server, boot até o login | ≤ 10 s (KVM) | 36,6 s (`cca165a`, KVM) |
| Server, disco instalado | ≤ 150 MB | 201 MiB (`cca165a`, KVM) |

## Linha de base de segurança (`lange-audit` deve passar)

- root bloqueado; nenhuma conta com senha vazia; nenhum UID 0 além do root.
- Portas escutando só as esperadas (server: SSH); firewall com política `drop` na entrada.
- `sysctl` de hardening aplicado (`kptr_restrict`, `dmesg_restrict`, `yama.ptrace_scope`, BPF não privilegiado off).
- Único binário setuid: `doas` (lista de permitidos explícita).
- Diretórios graváveis por todos: só `/tmp` e `/dev/shm`, com sticky bit.
- Modos corretos: `/etc/shadow` 0600, `/root` 0700.

## Fechamento da release 1.0

As ISOs reconstruídas no commit `747f539` passaram na verificação de
SHA-256 e chegaram ao assistente de primeiro uso por UEFI em QEMU com TCG.
As três mídias falharam no boot por BIOS. Um teste de controle da ISO server,
com apenas o carregador El Torito substituído pelo da ISO anterior, chegou
ao assistente por BIOS. Isso localiza a regressão na imagem de boot BIOS.
Para repetir a matriz, use `python3 contrib/vmtest/test-iso-boot.py DIRETÓRIO_DAS_ISOS --logs DIRETÓRIO_DE_LOGS`.
O build BIOS do GRUB agora usa `-Os`. Em três ISOs de teste remontadas com o
carregador recompilado, a matriz passou para Server, Desktop e Gaming em
BIOS e UEFI. A reconstrução integral executa a mesma matriz antes de publicar
os artefatos.

A edição server foi instalada pela ISO reconstruída em UEFI em 119,7 s
após a confirmação. O disco instalado iniciou em UEFI, o `lange-audit`
retornou 0 e o nftables confirmou a política de entrada `drop`. O disco usava
206.076 KiB, ainda acima da meta. Para repetir, use
`QEMU_ACCEL=tcg QEMU_LIVE_UEFI=1 python3 contrib/vmtest/test-install.py ISO_SERVER server`.

Nas ISOs do commit `cca165a`, Desktop e Gaming foram instalados em discos
descartáveis por UEFI e passaram no `lange-audit`. O login gráfico iniciou
Labwc, o PipeWire respondeu a `wpctl` e o portal publicou a interface ScreenCast
nas duas edições. A Steam Flatpak terminou o setup no Gaming. O diagnóstico
confirmou a presença de um nó de renderização na Steam e reportou Vulkan por
software (llvmpipe) na VM. Nenhum jogo foi executado.

No Desktop e no Gaming instalados em QEMU com HDA virtual, o eudev carregou
`snd_hda_intel` durante o boot. A placa apareceu no ALSA e o WirePlumber publicou
a saída e a entrada padrão. O teste aguarda a publicação dos dispositivos antes
de consultá-los. As duas edições reproduziram um WAV e capturaram pelo PipeWire
cerca de cinco segundos de PCM estéreo a 48 kHz. Os WAVs gravados tinham
1.044.524 bytes no Desktop e 1.077.292 bytes no Gaming.
Ainda falta testar áudio em hardware físico e confirmar uma transmissão de tela
em um aplicativo de uso diário.

Em 2026-11-30, o `lang 0.2.0` das três ISOs `cca165a` tinha o mesmo SHA-256 e passou
na suíte TUF local com chaves descartáveis. No Server instalado, um canal `file://`
rejeitou raiz expirada, timestamp com assinatura inválida e pacote adulterado.
A versão 1.0 de um pacote de teste foi atualizada para 2.0. Após interromper a
atualização seguinte durante o registro no apk, o reboot manteve a 3.0. O comando
`lang rollback` restaurou a 2.0 no arquivo, no banco do `lang` e no registro do apk.
Um kernel de teste inválido falhou no GRUB. A escolha manual de `(previous)`
iniciou o kernel 6.18.55 e o `lange-audit` passou. O `lange-update-grub` gerou o
menu, mas retornou código 1 com Secure Boot desativado.

Em QEMU/KVM com OVMF, o disco LUKS2 da ISO Server pôde ser desbloqueado após
reiniciar e a UKI assinada iniciou com Secure Boot ativo. Com as chaves ainda
enroladas, o firmware rejeitou a substituição da UKI por um binário EFI sem
assinatura. Limpar as chaves exibiu o alerta de Secure Boot desativado no login.
A instalação da stack `secureboot` deixou `/usr/bin/mount` com setuid e o
`lange-audit` retornou código 1 por esse motivo.

O pacote `base-system 0.36` corrige os códigos de saída do atualizador e remove
o setuid do `mount` instalado como dependência do `efitools`. Em cópias das VMs,
os arquivos do pacote 0.36 foram validados em GRUB sem Secure Boot, na instalação
da stack `secureboot` e na reinstalação do `mount` pelo apk. Após assinar a UKI
e reiniciar a VM cifrada, o `lange-audit` retornou 0 com Secure Boot e LUKS2 ativos.

Em 2026-12-01, a recuperação automática de atualizações binárias interrompidas
foi validada com `lang 0.2.1` e o serviço OpenRC do `base-system 0.37` em uma
cópia da edição Server. A atualização de 2.0 para 3.0 foi interrompida após
gravar os arquivos e antes de concluir o registro no apk. No reboot com o
canal indisponível, o serviço restaurou 2.0 no arquivo e nos dois bancos
sem intervenção. O `lange-audit` passou.

O boot de tentativa do `base-system 0.38` foi exercitado em cópias da edição
Server no QEMU/KVM, com GRUB em BIOS e UEFI e com Secure Boot e LUKS2. O
kernel 6.18.55-ui foi confirmado pelo OpenRC e voltou a iniciar como padrão.
Ao agendar um kernel inválido, o GRUB reiniciou com a versão confirmada.
Com Secure Boot, o firmware travou ao carregar a UKI de teste. Após reiniciar
a VM, a UKI confirmada abriu o volume LUKS2 e o `lange-secureboot check`
retornou 0. Reexecutar o atualizador manteve a tentativa inválida desarmada.
O teste de atualização binária do `lang 0.2.2` verificou que a troca de pacote
preserva o kernel e os módulos anteriores.

Na rede privada de duas VMs QEMU, o Server respondeu na porta 22 com Dropbear.
A porta 8080 não respondeu à segunda VM, embora o servidor HTTP de teste
respondesse localmente. O Desktop recebeu um quadro pelo ScreenCast após a
seleção manual do monitor. O áudio com HDA e 4 GiB passou no QEMU e travou no
VirtualBox 7.2.6 no mesmo host. Em duas cópias do Desktop com UEFI e 4 GiB,
a reprodução e a captura HDA travaram com `position_fix=0` e passaram com
`position_fix=1`. O ajuste opcional para essa VM está no `INSTALL.md`.
No Gaming, o
OpenTTD 15.3 para Windows abriu
o menu via Proton Experimental, executado no sandbox do Steam Flatpak com
renderização por software. O lançamento foi feito pela linha de comando.

Cada edição foi medida em três boots sequenciais no QEMU/KVM com OVMF,
dois vCPUs, disco `qcow2` e duas interfaces virtuais com NAT. O tempo vai do
início da VM ao prompt no console serial. A RAM é `MemTotal - MemAvailable`,
medida após 15 s de repouso, com a sessão gráfica aberta no Desktop e Gaming.
O disco é o espaço usado na raiz conforme `df -Pk`. A Steam Flatpak estava
instalada no Gaming, sem jogos instalados no disco medido.

| Edição | Boot até o login | RAM | Disco |
|---|---:|---:|---:|
| Server | 36,6 s | 119 MiB | 201 MiB |
| Desktop | 37,8 s | 293 MiB | 698 MiB |
| Gaming | 36,7 s | 301 MiB | 5,14 GiB |

Os itens abaixo impedem uma release estável. Formatação, Clippy, testes do núcleo, consulta RustSec e builds
independentes foram executados em CI em 2026-10-08. Itens que exigem chave de produção, canais hospedados ou
hardware físico permanecem separados das validações em repositório e VM.

Os tamanhos acima foram lidos dos artefatos locais existentes. Os testes de
boot instalado em QEMU com TCG ainda não medem a meta de performance de boot.

Validação em 2026-10-08: `cargo audit` passou sem advisories nas 129 dependências; as Actions de CI e
reprodutibilidade passaram, incluindo comparação dos manifests entre dois workers. Os cenários QEMU/KVM de
Secure Boot validaram raiz LUKS, boot aprovado pelo `lange-audit` e alerta após remoção das chaves. O cliente
de atualizações e `contrib/publish.sh` passaram testes locais `file://` com chave descartável; a atualização
local também encontrou e corrigiu a aceitação de índice expirado em cache. Nenhum canal real foi publicado.

### Executável neste repositório/CI

O lockfile foi atualizado em 2026-11-27 e o RustSec passou com 240 dependências. O workflow também
agenda a auditoria semanal e verifica que o snapshot empacotado de `lang` corresponde ao código atual.
As métricas das imagens acima ainda precisam ser refeitas com esse snapshot.

O CI fixa o Rust em 1.97.1 e referencia as ações por SHA. Cada worker de reprodutibilidade
anexa um inventário com commit, hash do lockfile, versões do Rust/Cargo, kernel e pacotes do host.
Para validar os limites de tamanho em artefatos já construídos, execute
`contrib/vmtest/check-iso-size.sh DIRETÓRIO` ou informe `ISO_DIR` ao `ci.sh`.
Para testar a instalação em disco descartável por BIOS e auditar o boot do
sistema instalado por UEFI, execute `QEMU_ACCEL=tcg python3 contrib/vmtest/test-install.py ISO_SERVER`.
O teste requer QEMU, `qemu-img` e OVMF em `/usr/share/OVMF`. Em hosts com KVM,
omita `QEMU_ACCEL=tcg`. As medições em TCG não equivalem ao orçamento de boot em KVM.
Passe `server` após o caminho da ISO para instalar a edição pela rede e verificar
que a política de entrada do nftables está ativa e configurada como `drop`.

O workflow de reconstrução instala a base da Server em discos descartáveis
com BIOS e UEFI e audita os sistemas instalados. Em UEFI, o teste também lê
um canal TUF de uma mídia separada, esgota o filesystem que recebe o pacote
e interrompe a VM durante outro upgrade. No reboot com o canal indisponível,
confere o binário, o banco do `lang`, o registro do apk e a remoção do
journal de recuperação. Depois volta a disponibilizar o canal e repete
a atualização. Para repetir sem o workflow, use `test-tuf.sh --prepare-vm
CAMINHO_ABSOLUTO.iso` e informe a mídia em `QEMU_RECOVERY_FIXTURE` ao
`test-install.py`. O job `secure-boot` instala com LUKS2, cadastra chaves
descartáveis, valida o boot assinado e repete o desbloqueio depois de limpar
as variáveis UEFI da VM. A perda das chaves deve gerar o alerta do sistema.
Rode localmente com `QEMU_LIVE_UEFI=1 QEMU_SECURE_BOOT=1`. O cenário
`tpm` acrescenta `QEMU_TPM=1`, mantém o estado do swtpm entre boots e exige
que o volume seja aberto automaticamente antes de retirar as chaves UEFI.
Após a retirada, verifica o desbloqueio por senha e o alerta de Secure Boot.
Esse cenário baixa
`cryptsetup` e a stack `secureboot` do Alpine.

As medições da instalação básica ficam em `metrics.json` nos artefatos
`installed-system-bios` e `installed-system-uefi`. São registrados o tamanho
da ISO, o tempo até o assistente no live e no sistema instalado, a duração da
instalação, a RAM após 15 s de repouso e o espaço usado na raiz. Compare
medições sob a mesma aceleração e configuração de VM. Os limites das ISOs
são 60 MiB para Server e 85 MiB para Desktop e Gaming. Para a instalação
`base` em VM de 1 GiB, o CI limita regressões a 192 MiB de RAM e 128 MiB de
disco. Os tempos são registrados. As edições completas ainda precisam de
medições repetidas para definir os limites de desempenho.

Na execução local com a ISO Server do commit `f1064a2`, QEMU/TCG, 2 vCPUs e
1 GiB de RAM, a base ficou em 108–109 MiB de RAM e 90 MiB de disco. A instalação
levou 24–27 s após a confirmação. O sistema instalado chegou ao assistente em
53 s por UEFI e 56 s por BIOS. Foi uma execução por cenário, sob a carga do
host naquele momento.

Passe `desktop` ou `gaming` para testar a sessão gráfica com HDA virtual. Para
incluir reprodução e captura, defina `QEMU_TEST_AUDIO_IO=1`. Esse modo instala
`pipewire-tools` no disco descartável e requer acesso aos repositórios Alpine.

Validação local das ISOs existentes: as imagens server e desktop chegaram ao
assistente inicial em UEFI/OVMF com TCG (87,1 s e 89,1 s em execução paralela).
A instalação da edição base pela ISO server levou 19,5 s após a confirmação.
O disco instalado iniciou por UEFI, com login confirmado e `lange-audit` em
código 0. O auditor avisou que o firewall não foi verificado pois `nft` não
estava instalado na edição base. O disco usava 103.368 KiB. No momento da
leitura, `MemTotal - MemAvailable` era 113.344 KiB para a edição base.
Esses números descrevem os artefatos existentes, anteriores ao build atual.

Na edição server instalada pela mesma ISO, o instalador levou 83,3 s após a
confirmação. O login por UEFI e o `lange-audit` passaram, e o nftables confirmou
`policy drop` na entrada. O disco usava 217.056 KiB, acima da meta documentada de
150 MB. A diferença entre `MemTotal` e `MemAvailable` no momento da leitura era
122.032 KiB, a confirmar em uma medição padronizada de RAM ociosa.

O `lang` atual compilado para x86_64 musl estático ficou em 6.590.848 bytes e
passou o teste TUF ponta a ponta. Ao substituir só esse binário nas ISOs existentes,
os artefatos experimentais mediram 62.652.416 bytes (server) e 71.827.456 bytes
(desktop). Ambos ficaram dentro do orçamento. A server ficou a 262.144 bytes do
limite. Essa medição não substitui uma reconstrução de todos os pacotes.

Uma segunda instalação server mediu 217.064 KiB usados em `df -k`. No
inventário por diretório, `/usr/lib/python3.12` ocupava 30.996 KiB,
`/usr/libexec/rc` 12.756 KiB e `/boot` 22.264 KiB. No Alpine 3.22,
`nfs-utils` depende de Python, por isso remover o runtime exige preservar o
suporte a cliente NFS por outro caminho.

A receita do OpenRC agora remove símbolos de depuração na instalação. No
experimento com 55 executáveis do OpenRC na ISO server que já incluía o
`lang` atual, a ISO caiu de 62.652.416 para 60.817.408 bytes e chegou ao
assistente por BIOS em QEMU. A reconstrução integral ainda precisa confirmar
o tamanho e repetir a validação do sistema instalado.

O teste de atualização agora simula falha na criação de uma nova cópia de rollback e
confirma que a cópia anterior permanece íntegra e pode ser restaurada. O empacotamento
também testa a propagação de `ENOSPC` usando `/dev/full`, a preservação da saída anterior
e a remoção do arquivo parcial. A fase de instalação dos arquivos também simula
`ENOSPC` antes da substituição de um binário e verifica que a versão anterior e o
banco de pacotes permanecem intactos. O teste TUF também encerra o cliente durante
o download e comprova que uma nova execução conclui a atualização. Ainda falta
executar o cenário de filesystem cheio no CI e testar interrupção e reinício na
fase que substitui os arquivos instalados.
Um teste do atualizador reproduz o estado após a substituição de um binário
e antes da gravação da nova versão no banco. Ele confirma que a nova tentativa
preserva a cópia feita antes da primeira tentativa e que o rollback restaura o binário anterior.
O banco publica o arquivo de versão por último, por renomeação atômica. Um teste
provoca falha na gravação do manifesto e confirma que a versão anterior continua
registrada. A cópia de rollback já está disponível quando a nova versão é publicada.
O teste TUF também encerra o processo após a substituição dos arquivos e a gravação
da versão nova, durante o registro no apk. Depois verifica que o rollback restaura
o binário e o registro anteriores e que uma nova atualização funciona. O teste em VM interrompe o processo QEMU depois da gravação dos arquivos e
antes da conclusão do registro no apk. Cortes em outros pontos da substituição
dos arquivos ainda precisam de cenários próprios.

- [x] Verificar formatação Rust e Clippy em cada push e pull request.
- [x] Configurar consulta de advisories RustSec do `Cargo.lock` em CI.
- [x] Testar em QEMU TCG o boot da ISO server por BIOS e UEFI até o assistente de primeiro uso.
- [x] Instalar a edição `base` em disco qcow2 descartável por BIOS; iniciar o sistema instalado por BIOS e UEFI/OVMF e executar `lange-audit` nos dois boots.
- [x] Testar que uma falha tardia no filesystem durante a instalação de arquivos restaura os arquivos já substituídos.
- [x] Preparar workflow de push nesta branch, manual/de release para comparar manifests de builds feitos em workers independentes.
- [x] Comparar manifests de builds independentes em CI; ambos os workers e o comparador passaram.
- [x] Testar cliente/publicador local com chaves descartáveis: quórum antigo e novo, rejeição de assinatura abaixo do limiar, compatibilidade da assinatura legada, anti-rollback e índice expirado.
- [x] Configurar teste de instalação básica e `lange-audit` em BIOS e UEFI no CI.
- [ ] Confirmar o novo job de instalação e recuperação no GitHub Actions.
- [x] Guardar o commit, a versão exata de Rust/Cargo, o hash do lockfile e o inventário de pacotes do host junto dos manifests reprodutíveis.
- [x] Impor os limites de tamanho das três ISOs e de RAM/disco da instalação básica.
- [ ] Repetir as medições das edições completas e impor limites de boot, RAM, disco e duração de instalação.
- [x] Automatizar os cenários de disco cheio, interrupção e recuperação no reboot e de Secure Boot/LUKS em QEMU.
- [x] Preparar a matriz de instalação e recuperação para Desktop, Gaming e TPM virtual.
- [ ] Confirmar os novos cenários Desktop, Gaming e TPM no GitHub Actions.

### Depende de ambiente externo

- [ ] Criar e proteger as chaves de release offline (recomendado 2-de-3); publicar o keyring e ensaiar rotação/recuperação com custodiante(s) reais.
- [ ] Hospedar os canais `develop` e `stable`; testar publicação, promoção e expiração do índice com relógio incorreto.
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


## Validação local adicional da recuperação

O cenário TPM virtual foi executado com a ISO Server `f1064a2`, QEMU/KVM,
swtpm e chaves descartáveis. O volume LUKS2 iniciou automaticamente sem
digitação da senha com Secure Boot ativo. Depois de limpar as variáveis UEFI,
o sistema voltou a abrir o disco pela senha e detectou a perda das chaves.

O Desktop também passou no cenário de disco cheio e na recuperação automática
após interromper o QEMU durante o registro no apk. O teste conferiu a versão
do arquivo e os bancos do lang e do apk, e reaplicou a atualização. Wayland,
entrada e saída de áudio e o portal ScreenCast responderam. Os dispositivos
de áudio e a mídia auxiliar permanecem conectados em todos os boots do teste.

O Gaming repetiu a recuperação com sucesso, incluindo a rejeição da atualização
com o filesystem de destino cheio. A Steam Flatpak concluiu a instalação, e
reprodução/captura de áudio e portal ScreenCast passaram nas duas edições.

| Edição | Assistente no disco instalado | Instalação após confirmação | RAM após os testes | Disco |
|---|---:|---:|---:|---:|
| Desktop | 38,3 s | 31,6 s | 324 MiB | 698 MiB |
| Gaming | 35,4 s | 121,1 s | 401 MiB | 5,14 GiB |

Essas medições usaram QEMU/KVM, 2 vCPUs e 3 GiB de RAM. A amostra de memória
foi feita depois dos testes de áudio e sessão, com 15 s de repouso.
Os tempos de instalação incluem downloads, e no Gaming incluem Steam e runtimes.
São uma amostra por edição na rodada final, sem novos limites rígidos para
as edições completas. O TPM não simula um chip físico e o áudio é virtual.
