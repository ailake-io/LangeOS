# LangeOS — Especificação da Distribuição

> Uma distribuição Linux construída do zero, **centrada em Rust**, com o modelo de compilação a partir do código-fonte do **Gentoo** e a segurança e leveza do **Alpine Linux** (musl + BusyBox). O sistema conta com **dois gerenciadores de pacotes**: o `lang` (próprio, source-based, equivalente ao `emerge` do Gentoo) e o `apk` (nativo do Alpine, para pacotes binários musl).

---

## 1. Visão Geral da Arquitetura

O LangeOS é uma distribuição Linux construída do zero sobre três pilares de origem:

- **Rust como linguagem do sistema:** o gerenciador de pacotes, as ferramentas de userspace e futuros componentes do próprio sistema são escritos em Rust, aproveitando segurança de memória em tempo de compilação, ausência de garbage collector e binários estáticos de alta performance.
- **Gentoo como modelo de construção:** todo pacote é compilado localmente a partir de receitas declarativas, com *feature flags* (equivalente às USE flags), profiles de sistema e otimizações por máquina.
- **Alpine como modelo de execução:** musl no lugar da glibc, BusyBox como base do userspace, binários endurecidos (*hardened*) por padrão e uma imagem mínima com superfície de ataque reduzida.

### Pilares Tecnológicos

| Componente | Tecnologia | Herança | Justificativa |
|---|---|---|---|
| Linguagem do sistema | **Rust** | — | Segurança de memória sem GC, binários estáticos, tooling moderno (cargo). |
| Biblioteca C | **musl** | Alpine | Menor consumo de memória, tamanho reduzido e base de código auditável. |
| Ambiente Base | **BusyBox** | Alpine | Utilitários fundamentais (`sh`, `ls`, `cp`, `grep`) em um único binário estático. |
| Init | **OpenRC ou s6** | Alpine | Inicialização limpa, rápida e modular, sem a complexidade do systemd. |
| Gerenciador de Pacotes (source) | **lang** (Rust) | Gentoo | Compilação do source com feature flags, verificação criptográfica, sandbox e transações. |
| Gerenciador de Pacotes (binário) | **apk** | Alpine | Instalação rápida de binários musl dos repositórios do Alpine, compatíveis por padrão. |
| Kernel | **Linux** (hardened, config mínima) | Alpine | Configuração enxuta com hardening ativo, sem módulos desnecessários. |

### Metas do Projeto

- **Rust-first:** o `lang`, as ferramentas de bootstrap e, progressivamente, utilitários do userspace (ex.: `uutils-coreutils` como alternativa ao BusyBox) são escritos em Rust.
- **Minimalismo:** imagem base instalável em poucas centenas de megabytes.
- **Escalabilidade de hardware:** o mesmo sistema roda bem de hardware fraco (PCs antigos, SBCs como Raspberry Pi, VMs de 256 MB) até workstations e servidores de alto desempenho — ver §5.5.
- **Reprodutibilidade:** builds determinísticos a partir de receitas declarativas versionadas em Git.
- **Segurança por padrão:** verificação criptográfica obrigatória, sandbox de build fail-closed, binários PIE com hardening e assinatura do repositório de receitas.
- **Customização total:** o usuário controla flags de compilação, otimizações e features de cada pacote — como no Gentoo.
- **Transparência:** todo o sistema é descrito por receitas TOML legíveis; nada é binário opaco.

### Não-Metas

- Compatibilidade binária com distribuições glibc (pacotes `.deb`/`.rpm` **não** funcionam).
- Suporte a systemd.
- Repositório **próprio** de binários pré-compilados na fase inicial (binários vêm dos repositórios do Alpine via `apk`; um cache de builds do `lang` pode existir futuramente, nunca como fonte primária).

---

## 2. Rust como Linguagem do Sistema

O LangeOS não é apenas uma distro com um package manager em Rust — Rust é um cidadão de primeira classe:

- **`lang`** (gerenciador de pacotes): inteiramente em Rust, compilado estaticamente para `x86_64-unknown-linux-musl`.
- **Toolchain no `core`:** `rust` + `cargo` fazem parte do repositório base, permitindo compilar software Rust dentro do próprio sistema (self-hosting completo).
- **Userspace progressivo:** roadmap para substituir partes do BusyBox por alternativas Rust onde fizer sentido (`uutils-coreutils`, `ripgrep`, `fd`, `bat`), mantendo o BusyBox como fallback mínimo.
- **Ferramentas de sistema:** scripts de bootstrap e utilitários de manutenção escritos em Rust (não em shell), reduzindo classes inteiras de bugs.
- **Segurança de memória:** eliminação de buffer overflows e use-after-free nos componentes escritos pela distro — os vetores de exploração mais comuns em software de sistema.

---

## 3. Gerenciamento de Pacotes (`lang` + `apk`)

O LangeOS adota **gerenciamento duplo de pacotes**:

- **`lang`** (gerenciador primário, próprio da distro): lê receitas em formato TOML, valida hashes criptográficos, resolve *feature flags*, compila o código-fonte de forma isolada e rastreia os arquivos instalados para permitir remoções limpas.
- **`apk`** (Alpine Package Keeper): presente nativamente no sistema para instalação rápida de pacotes binários dos repositórios oficiais do Alpine — que são compilados contra musl e, portanto, binariamente compatíveis com o LangeOS.

> **Equivalências:** o `lang` ocupa no LangeOS o mesmo papel que o `emerge`/Portage no Gentoo — compilação do source, feature flags e profiles — enquanto o `apk` cobre o papel de instalação binária imediata, exatamente como no Alpine. O usuário escolhe por pacote: `lang install` para builds otimizados e auditáveis, `apk add` para conveniência e velocidade.

### 3.1. Formato da Receita (`recipe.toml`)

Cada pacote possui uma receita descrita de forma declarativa:

```toml
[package]
name = "curl"
version = "8.4.0"
description = "Command line tool and library for transferring data with URLs"
license = "MIT"

[source]
url = "https://curl.se/download/curl-8.4.0.tar.xz"
sha256 = "e4635ba6b829672049d5606ba30e0b3d8304b7de464a441352e80f970897619d"

# Feature flags — equivalente às USE flags do Gentoo
[features]
default = ["ssl", "zlib"]
ssl  = { dependencies = ["openssl"], configure = "--with-openssl" }
zlib = { dependencies = ["zlib"],    configure = "--with-zlib" }
http2 = { dependencies = ["nghttp2"], configure = "--with-nghttp2" }

[dependencies]
build = ["musl", "make", "gcc"]
run = ["musl"]

[build]
steps = [
    "./configure --prefix=/usr --disable-shared --enable-static ${FEATURE_FLAGS}",
    "make -j$(nproc)",
    "make DESTDIR=$DESTDIR install"
]
```

#### Campos da receita

| Campo | Obrigatório | Descrição |
|---|---|---|
| `package.name` | Sim | Nome único do pacote no repositório. |
| `package.version` | Sim | Versão semver ou versão upstream. |
| `package.description` | Sim | Descrição curta (uma linha). |
| `package.license` | Sim | Identificador SPDX da licença. |
| `source.url` | Sim | URL do tarball/fonte principal. |
| `source.sha256` | Sim | Hash SHA-256 esperado do arquivo baixado. |
| `features` | Não | *Feature flags* estilo USE flags do Gentoo (ver §3.2). |
| `dependencies.build` | Não | Dependências necessárias apenas em tempo de compilação. |
| `dependencies.run` | Não | Dependências necessárias em tempo de execução. |
| `build.steps` | Sim | Lista de comandos executados sequencialmente dentro da sandbox. |

#### Extensões planejadas ao formato

- `[source.mirrors]`: URLs alternativas para tolerância a falhas.
- `[patches]`: lista de patches aplicados antes do build (com hash próprio) — análogo aos patches do Portage/Aports.
- `[install.hook]`: scripts pós-instalação e pré-remoção (ex.: criar usuários de sistema, registrar serviços no init).
- `[slot]`: múltiplas versões do mesmo pacote coexistindo (ex.: `python:3.12` e `python:3.13`), como os slots do Gentoo.

### 3.2. Feature Flags, Profiles e World Set (herança Gentoo)

O sistema de customização segue o modelo do Gentoo, adaptado para TOML:

- **Feature flags:** cada receita expõe features opcionais. O usuário as ativa globalmente ou por pacote em `/etc/lang/lang.toml`:

```toml
# /etc/lang/lang.toml — análogo ao make.conf do Gentoo
[build]
jobs = 8
cflags = "-O2 -pipe -march=native"

[features]
global = ["ssl", "zlib", "hardened"]
disabled = ["x11", "docs"]

[features.package."www/curl"]
enabled = ["http2"]
```

- **Profiles:** conjuntos pré-definidos de flags e pacotes para cenários comuns — `minimal` (padrão, estilo Alpine), `server`, `desktop`, `hardened`. Ativados com `lang profile set server`.
- **World set:** arquivo `/var/db/lang/world` com os pacotes instalados explicitamente pelo usuário. `lang upgrade` e `lang remove --deps` operam sobre ele, exatamente como o `@world` do Portage.
- **Rebuild por mudança de flag:** alterar uma feature em `lang.toml` marca os pacotes afetados para recompilação no próximo `lang upgrade` (equivalente ao `emerge --newuse`).

### 3.3. Estrutura do Código em Rust (`src/`)

O projeto do gerenciador de pacotes é modularizado da seguinte forma:

```plaintext
lang/
├── Cargo.toml
└── src/
    ├── main.rs       # CLI (interface de comandos com 'clap')
    ├── recipe.rs     # Parser de receitas TOML (com 'serde')
    ├── features.rs   # Resolução de feature flags e profiles
    ├── fetch.rs      # Download HTTP e validação SHA-256 (com 'ureq' e 'sha2')
    ├── sandbox.rs    # Isolamento de processos via namespaces/chroot
    ├── builder.rs    # Execução segura dos passos de compilação
    ├── resolver.rs   # Resolução do grafo de dependências
    └── db.rs         # Banco de dados local de pacotes instalados
```

#### Exemplo do Módulo de Validação e Download (`fetch.rs`)

```rust
use sha2::{Sha256, Digest};
use std::fs::File;
use std::io::{self, Read, Write};

pub fn download_and_verify(url: &str, expected_sha256: &str, output_path: &str) -> io::Result<()> {
    // Faz o download do código-fonte
    let response = ureq::get(url)
        .call()
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
    let mut bytes = Vec::new();
    response.into_reader().read_to_end(&mut bytes)?;

    // Valida a integridade via SHA-256 (segurança contra tampering)
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let result = format!("{:x}", hasher.finalize());

    if result != expected_sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Falha na verificação do Hash SHA-256!",
        ));
    }

    let mut file = File::create(output_path)?;
    file.write_all(&bytes)?;
    Ok(())
}
```

### 3.4. Comandos da CLI

| Comando | Descrição |
|---|---|
| `lang install <pkg>` | Exige índice de receitas assinado, resolve dependências e features, baixa em fluxo, verifica, compila em sandbox e instala após checar conflitos. |
| `lang remove <pkg>` | Remove o pacote e arquivos rastreados (com verificação de dependências reversas). |
| `lang remove --deps` | Remove também dependências órfãs (análogo ao `emerge --depclean`). |
| `lang search <termo>` | Busca pacotes no índice de receitas. |
| `lang info <pkg>` | Exibe metadados da receita, features disponíveis e status de instalação. |
| `lang list` | Lista pacotes instalados com versões e features ativas. |
| `lang sync` | Atualiza o índice de receitas a partir do repositório remoto (git). |
| `lang upgrade` | Recompila/atualiza pacotes com novas versões ou flags alteradas. |
| `lang verify` | Revalida hashes dos arquivos instalados (detecção de alterações). |
| `lang profile [set <nome>]` | Exibe ou altera o profile ativo do sistema. |
| `lang hw-detect [--apply]` | Detecta hardware via `/sys` e sugere/instala drivers e firmware (ver §4.1). |
| `lang doctor [--fix]` | Diagnostica drivers faltando, serviços quebrados e configs inconsistentes (ver §4.4). |
| `lang image build --target <fmt>` | Gera imagem de deploy (docker, qcow2, iso, wsl) a partir do rootfs (ver §5.4). |

#### Equivalência com `apk` (Alpine) e `emerge` (Gentoo)

| LangeOS (`lang`) | Alpine (`apk`) | Gentoo (`emerge`) |
|---|---|---|
| `lang install <pkg>` | `apk add <pkg>` | `emerge <pkg>` |
| `lang remove <pkg>` | `apk del <pkg>` | `emerge --unmerge <pkg>` |
| `lang remove --deps` | `apk del --rdepends` | `emerge --depclean` |
| `lang search <termo>` | `apk search <termo>` | `emerge --search <termo>` |
| `lang info <pkg>` | `apk info <pkg>` | `emerge --info <pkg>` |
| `lang list` | `apk list --installed` | `qlist -I` |
| `lang sync` | `apk update` | `emerge --sync` |
| `lang upgrade` | `apk upgrade` | `emerge --update --deep @world` |
| `lang verify` | `apk verify` | `qcheck <pkg>` |
| `/etc/lang/lang.toml` | `/etc/apk/` | `/etc/portage/make.conf` |
| `[features]` na receita | — (sem equivalente) | USE flags / `package.use` |
| `lang profile` | — (sem equivalente) | `eselect profile` |

### 3.5. Banco de Dados Local

- Localização padrão: `/var/db/lang/`.
- Formato: um diretório por pacote instalado contendo:
  - `recipe.toml` — cópia da receita usada na instalação.
  - `files` — manifesto com caminho absoluto e hash SHA-256 de cada arquivo instalado.
  - `meta` — data de instalação, versão, features ativas, dependências resolvidas e motivo (`explicit` ou `dependency`).
- O arquivo `/var/db/lang/world` registra os pacotes instalados explicitamente (world set).
- O manifesto de arquivos é o que permite remoções limpas e o comando `lang verify`.

### 3.6. Cache e Diretórios de Trabalho

```plaintext
/var/cache/lang/sources/    # tarballs baixados (indexados por sha256)
/var/cache/lang/build/      # área de compilação (tmpfs recomendado)
/var/cache/lang/binpkgs/    # cache local de builds (opcional, para reuso na mesma máquina)
/var/db/lang/               # banco de dados de pacotes instalados + world set
/etc/lang/lang.toml         # configuração global (flags, jobs, cflags)
/etc/lang/repos/            # repositórios de receitas habilitados
```

### 3.7. Segurança e Hardening (herança Alpine)

- **Verificação obrigatória:** nenhum source é compilado sem SHA-256 válido; receitas assinadas com **minisign** (mesma abordagem minimalista adotada por projetos da família Alpine/void).
- **Repositório assinado:** o índice do repositório de receitas é assinado; `lang sync` rejeita índices com assinatura inválida.
- **Sandbox de build:** builds rodam com usuário sem privilégios, em *mount namespace* isolado, sem acesso à rede após a fase de download.
- **DESTDIR staging:** nada é escrito diretamente em `/`; o build instala em um diretório de staging que só é mesclado ao sistema após sucesso completo (transacionalidade atômica).
- **Rollback:** falha em qualquer etapa descarta o staging sem alterar o sistema.
- **Binários endurecidos por padrão** (mesmas flags do toolchain do Alpine):
  - **PIE** (*Position Independent Executables*) em todos os binários — ASLR efetivo.
  - **SSP** (*Stack Smashing Protector*, `-fstack-protector-strong`).
  - **RELRO completo + BIND_NOW** (`-Wl,-z,relro,-z,now`).
  - `_FORTIFY_SOURCE=2` onde a musl suporta.
- **Kernel hardened:** configuração do kernel inspirada no `linux-hardened` do Alpine (sem módulos desnecessários, `CONFIG_SECURITY_*` restritivos).
- **Superfície mínima:** como tudo é compilado do source com features opcionais, o sistema instala apenas o estritamente necessário — menos código em execução, menos CVEs aplicáveis.

### 3.8. Coexistência `lang` + `apk`

O `apk` é instalado como um pacote do repositório `core` (`apk-tools`, compilado estaticamente contra musl) e traz consigo o acesso aos repositórios oficiais do Alpine.

**Por que ter os dois:**

| Necessidade | Ferramenta | Motivo |
|---|---|---|
| Build otimizado/auditável do source | `lang install` | Controle total de flags, features e hardening. |
| Instalação imediata de um binário | `apk add` | Velocidade e conveniência (sem tempo de compilação). |
| Pacote ainda sem receita no `lang-repo` | `apk add` | Acesso imediato a milhares de pacotes do Alpine. |
| Bootstrap e recuperação do sistema | `apk` | Ferramenta madura para cenários de emergência. |

**Regras de convivência:**

1. **Bancos de dados separados:** o `apk` mantém seu banco em `/lib/apk/db/`; o `lang` em `/var/db/lang/`. Nenhum dos dois altera o banco do outro.
2. **Sem sobreposição de arquivos:** um pacote instalado por um gerenciador **não deve** ser reinstalado pelo outro. O `lang` consulta `/lib/apk/db/` antes de instalar e recusa pacotes já gerenciados pelo `apk` (e vice-versa, via hook de pré-instalação).
3. **Precedência explícita:** para migrar um pacote do `apk` para o `lang`, primeiro `apk del <pkg>`, depois `lang install <pkg>`.
4. **Compatibilidade binária garantida:** como ambos os ecossistemas usam musl, binários do Alpine linkam normalmente contra a libc do LangeOS.
5. **Repositórios do apk:** `/etc/apk/repositories` aponta para os mirrors oficiais do Alpine por padrão; repositórios de terceiros exigem chave pública registrada em `/etc/apk/keys/`.

**Limitações conhecidas:**

- Pacotes do `apk` não participam do sistema de feature flags nem de rebuilds por mudança de flag (são binários fixos).
- Dependências entre os dois mundos são unidirecionais: um pacote do `lang` pode assumir que uma biblioteca instalada via `apk` existe, mas o contrário não é rastreado — o usuário é responsável por não misturar provedores da mesma biblioteca.

---

## 4. Drivers, Hardware e Integrações

Um objetivo central do LangeOS é que o hardware "funcione de primeira" sem sacrificar o minimalismo: nada de kernel gigante genérico nem de configuração manual arqueológica. A estratégia combina **detecção automática**, **metapacotes de driver** e **configuração assistida** — sempre sob duas restrições permanentes: **performance máxima** e **menor imagem possível**. Cada byte e cada milissegundo contam: nenhum driver, firmware ou biblioteca entra na imagem sem estar servindo ao hardware realmente presente.

### 4.1. Estratégia de Drivers

- **Kernel mínimo + módulos sob demanda:** o kernel base é enxuto; os módulos são carregados conforme o hardware detectado no boot (não há "kernel genérico com tudo embutido"). Módulos de hardware ausente nem são instalados.
- **Firmware fatiado:** o pacote `linux-firmware` usa *feature flags* por fabricante (`intel`, `amd`, `realtek`, `broadcom`...) — instala-se apenas o firmware do hardware presente, não os ~500 MB completos. O `lang hw-detect` refina isso até a geração exata da placa.
- **Mesa cirúrgico:** o Mesa é compilado apenas com os drivers da GPU detectada (ex.: `-Dgallium-drivers=radeonsi -Dvulkan-drivers=amd` em uma máquina AMD), em vez do build "todos os drivers" típico de distros genéricas — economia de dezenas de MB e menor tempo de carregamento.
- **Pacotes divididos e enxutos:** `-dev`, `-doc` e símbolos de debug são pacotes separados e opcionais; binários passam por `strip` por padrão; builds usam `-march=native` e LTO onde estável.
- **Hotplug leve:** `mdev` (do BusyBox) como gerenciador de `/dev` por padrão; `eudev` disponível como opção no profile `desktop` (necessário para alguns stacks gráficos).
- **Detecção automática:** o comando `lang hw-detect` varre `/sys` (IDs PCI/USB) e sugere — ou instala, com `--apply` — os metapacotes de driver correspondentes, incluindo módulos de kernel, firmware e serviços de init.

```bash
lang hw-detect           # lista hardware detectado e drivers recomendados
lang hw-detect --apply   # instala drivers, firmware e ativa serviços
```

### 4.2. Metapacotes de Driver (categoria `drivers/`)

O repositório terá uma categoria dedicada de metapacotes que agrupam módulo de kernel + firmware + userspace + serviço:

| Metapacote | Conteúdo |
|---|---|
| `drivers/gpu-intel` | Módulos `i915` + firmware + Mesa (OpenGL/Vulkan) |
| `drivers/gpu-amd` | Módulos `amdgpu` + firmware + Mesa + RADV |
| `drivers/gpu-nvidia` | `nouveau` + Mesa (ver limitação abaixo) |
| `drivers/wifi` | `wpa_supplicant` + firmwares wireless comuns |
| `drivers/bluetooth` | `bluez` + firmware + serviço de init |
| `drivers/audio` | ALSA + PipeWire + WirePlumber |
| `drivers/printer` | CUPS + filtros + serviço |
| `drivers/virt` | `virtio` (disco/rede/GPU), guest agents para QEMU/VMware/VirtualBox |

Cada metapacote já registra os serviços no init (OpenRC/s6) e instala **configurações padrão funcionais** — o sistema sai do `lang install` pronto para uso, sem edição manual de arquivos em `/etc`.

### 4.3. GPUs AMD e NVIDIA em Detalhe

As duas principais fabricantes de placas de vídeo recebem tratamento de primeira classe: o `lang hw-detect` identifica o modelo exato da GPU (via PCI ID) e instala o stack gráfico completo com um único comando — kernel module, firmware, Mesa, Vulkan, aceleração de vídeo e configuração do compositor.

```bash
lang hw-detect --apply   # detecta a GPU e instala drivers/gpu-amd ou drivers/gpu-nvidia
```

#### AMD — suporte completo e nativo

A AMD mantém o driver open-source `amdgpu` no próprio kernel Linux, o que a torna **totalmente compatível com musl**. É a plataforma recomendada do LangeOS:

| Componente | Pacote | Função |
|---|---|---|
| Kernel module | `drivers/gpu-amd` | `amdgpu` + firmware da geração da placa |
| OpenGL | Mesa (`radeonsi`) | Compilado do source com otimizações da máquina |
| Vulkan | Mesa RADV | Suporte completo, incluindo ray tracing nas RDNA2+ |
| Vídeo | VA-API (`mesa-va`) | Aceleração de decode/encode H.264/HEVC/AV1 |
| Compute | ROCm | **Experimental em musl** — meta de empacotar compilando do source |

Nenhuma configuração manual é necessária: Wayland e X11 funcionam imediatamente após o `lang install drivers/gpu-amd`.

#### NVIDIA — melhor esforço, com limitações documentadas

A NVIDIA só distribui o driver proprietário em binários **glibc**, que não funcionam em musl. O LangeOS adota uma estratégia em camadas, sempre transparente sobre o que funciona:

1. **Padrão — `nouveau` + Mesa (open source):** funciona para desktop, Wayland/X11 e aceleração básica. Inclui o NVK (driver Vulkan do nouveau, presente no Mesa moderno). **Limitação:** sem *reclocking* automático na maioria das GPUs modernas (GTX 600 em diante), o que reduz o desempenho em jogos e cargas 3D pesadas.
2. **Roadmap — `drivers/nvidia-open-kernel`:** desde 2022 a NVIDIA publica os módulos de kernel como open source (`nvidia-open`). Como são código-fonte, **podem ser compilados no LangeOS** normalmente. Porém o userspace (OpenGL, Vulkan, CUDA) continua sendo blob glibc — essa camada é documentada como não suportada nativamente.
3. **Cargas CUDA:** para quem precisa de CUDA de verdade, a alternativa documentada é rodar um **container ou chroot glibc** (ex.: imagem Debian/Ubuntu via `podman`) com o driver passado adiante — mantendo o host LangeOS 100% musl.

Ao instalar `drivers/gpu-nvidia`, o hook pós-instalação exibe um `NOTES.md` com a tabela de compatibilidade por geração de GPU e o que esperar de desempenho em cada caminho.

> **Resumo:** AMD = experiência completa, equivalente a qualquer distro glibc. NVIDIA = desktop funcional via `nouveau`; compute/desempenho máximo exigem workarounds documentados. Essa limitação é da NVIDIA (blobs glibc), não do LangeOS — e é a mesma enfrentada pelo Alpine e por qualquer distro musl.

### 4.4. Integração com Ferramentas e Frameworks

Além do hardware, a distro facilita a montagem de ambientes de desenvolvimento completos com um comando:

- **Profiles de desenvolvimento:** `lang profile set devel-rust`, `devel-python`, `devel-c`, `devel-web` — cada um instala toolchain + debugger + language server (LSP) + ferramentas de build, prontos para o editor.
- **Metapacotes de framework:** categoria `frameworks/` no repositório (ex.: `frameworks/postgresql-dev`, `frameworks/nodejs-dev`) que instalam runtime + headers + serviços + config de desenvolvimento.
- **Containers:** `podman` (preferido, daemonless e alinhado ao modelo sem systemd) e `docker` disponíveis no `extra`; imagens Alpine funcionam nativamente por compartilharem a musl.
- **Gráficos e multimídia:** Mesa com OpenGL/Vulkan via metapacotes de GPU; profile `desktop` com Wayland + compositor (Sway) pré-configurado.
- **Virtualização:** profile `virt-host` com QEMU/KVM + `virtio` otimizado — o mesmo stack usado no CI da distro.

### 4.5. Configuração Assistida

- **Hooks de instalação:** os `[install.hook]` das receitas geram arquivos de configuração padrão sensatos (nunca sobrescrevem alterações do usuário — configs modificadas são preservadas como no `etc-update` do Gentoo).
- **`lang doctor`:** comando de diagnóstico que valida o estado do sistema — drivers faltando para o hardware presente, serviços quebrados, configs inconsistentes — e sugere correções aplicáveis com `--fix`.
- **Documentação por pacote:** cada metapacote de driver/framework carrega um `NOTES.md` exibido ao final da instalação com os próximos passos específicos.

---

## 5. Formatos de Imagem e Targets de Deploy

O LangeOS é projetado desde o início para múltiplos alvos de deploy — o mesmo rootfs compilado pelo `lang` origina todos os formatos, sem retrabalho. Performance e tamanho de imagem são métricas acompanhadas por release em cada target.

### 5.1. Targets suportados

| Target | Formato | Tamanho alvo | Características |
|---|---|---|---|
| **Docker/OCI** | Imagem de container | **< 50 MB** | Base mínima com `lang` + `apk` funcionais; ideal como base de imagens de aplicação |
| **VM (QEMU/KVM)** | qcow2 / raw | < 300 MB | `drivers/virt` pré-instalado, virtio em disco/rede/GPU, boot em segundos |
| **Cloud** | AMI (AWS), imagem GCP/Azure | < 400 MB | Derivada da imagem VM + agentes de cloud |
| **WSL2** | Tarball rootfs | < 200 MB | Importável com `wsl --import` |
| **Bare metal** | ISO instalador | < 500 MB | Mesmo processo de bootstrap do guia LFS |

### 5.2. Docker e Containers

- **Imagem base oficial:** publicada em registry público (`langeos/base`), reconstruída a cada release pelo CI.
- **Binários estáticos = imagens mínimas:** como a toolchain musl gera binários estáticos por padrão, aplicações compiladas no LangeOS podem ser copiadas para imagens `scratch` — containers de produção com apenas alguns MB, sem libc, sem shell, sem superfície de ataque.
- **Compatibilidade com o ecossistema Alpine:** imagens Alpine existentes rodam sem modificação (mesma musl), e Dockerfiles baseados em `apk` funcionam na imagem LangeOS.
- **Multi-stage nativo:** o fluxo recomendado é `langeos/devel` (com toolchain Rust/GCC) para compilar → `scratch` ou `langeos/base` para rodar.

### 5.3. Máquinas Virtuais

- **Virtio-first:** as imagens VM já incluem `drivers/virt` — não há emulação de hardware legado, maximizando I/O de disco e rede.
- **Boot rápido:** OpenRC/s6 + kernel mínimo + serviços sob demanda = boot completo em poucos segundos, importante para autoscaling e CI efêmero.
- **Cloud-init:** suporte planejado via implementação leve (alternativa minimalista ao cloud-init tradicional, que é Python e pesado).
- **Testes da própria distro:** o CI do LangeOS roda sobre QEMU/KVM — os mesmos artefatos de VM que o usuário baixa são os usados no desenvolvimento (sem divergência "dev vs release").

### 5.4. Pipeline de Imagens

O `lang` gera todos os formatos a partir de um único rootfs compilado:

```bash
lang image build --target docker   # gera langeos-base.tar (importável com docker load)
lang image build --target qcow2    # gera imagem VM pronta para QEMU/KVM
lang image build --target iso      # gera ISO instalador
lang image build --target wsl      # gera tarball para wsl --import
```

Cada target é definido por um manifesto TOML (pacotes incluídos, serviços ativos, tamanho limite) versionado no `lang-repo` — e o CI **falha o build se algum target estourar seu tamanho alvo**, impedindo regressões de tamanho de imagem.

### 5.5. Escalabilidade de Hardware (do fraco ao potente)

A combinação musl + BusyBox + source-based permite que a **mesma distro** escale por várias ordens de magnitude de hardware. O ajuste fino acontece via profiles e otimização por máquina, não via "edições" separadas:

| Tier | Hardware típico | Profile | Ajustes automáticos |
|---|---|---|---|
| **Mínimo** | 256 MB–1 GB RAM, PCs antigos, SBCs (Raspberry Pi), VMs de baixo custo | `minimal` | BusyBox puro, zero serviços opcionais, **zram** configurado na instalação conforme a RAM detectada, kernel sem drivers ociosos |
| **Desktop** | 4–16 GB RAM, PCs e notebooks comuns | `desktop` | Drivers de GPU via `hw-detect`, Wayland, PipeWire — tudo sob demanda |
| **Performance** | 32+ GB RAM, workstations, servidores | `server` / `hardened` | Builds com `-march=native` + LTO, compilação em tmpfs, I/O virtio/NVMe otimizado |

Mecanismos que sustentam essa escala:

- **Compilação por máquina (herança Gentoo):** como tudo é compilado localmente, cada instalação já é otimizada para o hardware onde roda — de um Celeron antigo a um Ryzen/EPYC topo de linha. Sem binários genéricos de "menor denominador comum".
- **Instalador adaptativo:** detecta RAM, CPU e disco e ajusta zram/swap, scheduler de I/O e quantidade de serviços no primeiro boot.
- **Consumo base ínfimo:** ocioso, o sistema mínimo cabe em dezenas de MB de RAM — o que sobra é do usuário, não da distro. No hardware potente, o mesmo sistema se expande com todos os recursos disponíveis (compilações paralelas, cache de builds em RAM).
- **Arquiteturas:** `x86_64` como alvo inicial; `aarch64` (ARM64 — Raspberry Pi, servidores ARM) no roadmap, aproveitando que musl e Rust já têm suporte maduro ao alvo `aarch64-unknown-linux-musl`; `riscv64` como possibilidade futura.

---

## 6. Fluxo de Execução do Sistema (Do LFS ao LangeOS)

O processo de bootstrap segue o espírito do Linux From Scratch (LFS), mas com desvios importantes: a toolchain é montada sobre **musl** desde o início, e o sistema final é construído pelo próprio `lang`.

### Fase 1: Preparação do Ambiente Hospedeiro e Toolchain Musl

Diferente do LFS tradicional (que usa a glibc), esta distro configura o compilador cruzado GCC apontando diretamente para a biblioteca musl desde o sistema temporário.

1. Criação da partição e hierarquia de diretórios em `/mnt/langeos`.
2. Compilação cruzada do musl-libc e do binutils/GCC com suporte a musl.
3. Instalação do BusyBox como base do espaço de usuário temporário.

```bash
# Exemplo de preparação inicial
export LANGEOS=/mnt/langeos
mkdir -pv $LANGEOS/{usr,bin,lib,etc,var,tmp}
ln -sv usr/bin $LANGEOS/bin
ln -sv usr/lib $LANGEOS/lib
```

### Fase 2: Compilação do `lang` (Estático)

Para que o gerenciador de pacotes funcione de forma independente dentro do chroot, ele deve ser compilado em Rust utilizando o alvo estático para musl:

```bash
rustup target add x86_64-unknown-linux-musl
cargo build --target x86_64-unknown-linux-musl --release
cp target/x86_64-unknown-linux-musl/release/lang /mnt/langeos/usr/bin/
```

> Como o binário é estático, ele não depende de nenhuma biblioteca do sistema hospedeiro — requisito essencial para rodar dentro do chroot mínimo.

### Fase 3: Transição para o Ambiente Isolado (Chroot)

Montagem dos filesystems virtuais e entrada no ambiente do novo sistema operacional:

```bash
mount --bind /dev  $LANGEOS/dev
mount -t proc proc $LANGEOS/proc
mount -t sysfs sys $LANGEOS/sys

chroot /mnt/langeos /bin/env -i \
    HOME=/root \
    TERM="$TERM" \
    PATH=/usr/bin:/bin \
    /bin/sh --login
```

### Fase 4: Construção do Sistema via `lang`

Com o `lang` instalado dentro do chroot, o restante do sistema operacional é construído usando as próprias receitas:

```bash
lang sync
lang profile set minimal
lang install base-layout
lang install rust          # toolchain Rust nativa (self-hosting)
lang install apk-tools     # gerenciador binário do Alpine (ver §3.8)
lang install openrc
lang install linux-kernel  # kernel hardened
lang install grub
```

### Fase 5: Tornando o Sistema Inicializável

1. Configurar `/etc/fstab` e o init (OpenRC/s6).
2. Instalar o kernel em `/boot` e gerar a configuração do GRUB.
3. Definir senha de root e criar usuários.
4. Desmontar os filesystems virtuais, reiniciar e bootar o LangeOS.

---

## 7. Repositório de Pacotes

O repositório base (`core`) é um repositório Git contendo apenas receitas — sem binários.

```plaintext
lang-repo/
├── core/
│   ├── musl/recipe.toml
│   ├── busybox/recipe.toml
│   ├── gcc/recipe.toml
│   ├── rust/recipe.toml
│   └── ...
├── drivers/
│   ├── gpu-intel/recipe.toml
│   ├── gpu-amd/recipe.toml
│   ├── wifi/recipe.toml
│   └── ...
├── frameworks/
│   ├── postgresql-dev/recipe.toml
│   ├── nodejs-dev/recipe.toml
│   └── ...
├── extra/
│   ├── curl/recipe.toml
│   ├── ripgrep/recipe.toml
│   └── ...
├── profiles/
│   ├── minimal.toml
│   ├── server.toml
│   ├── desktop.toml
│   ├── hardened.toml
│   ├── devel-rust.toml
│   └── virt-host.toml
└── INDEX          # índice gerado para busca rápida (lang search), assinado com minisign
```

### Conjunto mínimo proposto para o `core`

- `musl`, `busybox`, `base-layout`
- `binutils`, `gcc`, `make`
- `rust`, `cargo` — toolchain nativa (a distro é self-hosting em Rust)
- `openssl`, `zlib`, `ca-certificates`
- `apk-tools` — gerenciador binário do Alpine (ver §3.8)
- `openrc` (ou `s6`)
- `linux-kernel` (hardened), `grub`
- `lang` (self-hosting: o lang é instalável por uma receita)

---

## 8. Comparativo: LangeOS vs Gentoo vs Alpine

| Característica | LangeOS | Gentoo | Alpine |
|---|---|---|---|
| Biblioteca C | musl | glibc (musl opcional) | musl |
| Modelo de pacotes | source (`lang`) + binário musl (`apk`) | source (principalmente) | binário |
| Package manager | `lang` (Rust) + `apk` (C) | Portage/`emerge` (Python) | `apk` (C) |
| Feature flags | `[features]` em TOML | USE flags | — |
| Userspace base | BusyBox (+ Rust tools) | GNU coreutils | BusyBox |
| Init | OpenRC / s6 | OpenRC (systemd opcional) | OpenRC |
| Hardening padrão | PIE + SSP + RELRO + kernel hardened | opt-in | PIE + SSP (padrão) |
| Linguagem do tooling | Rust | Python/shell | C/shell |
| Alvo de tamanho | ~centenas de MB | variável (grande) | ~50–130 MB |
| Imagem Docker | < 50 MB (meta) | sem imagem oficial mínima | ~8 MB (referência a perseguir) |

---

## 9. Próximos Passos Operacionais

- [x] Configurar o particionamento em uma máquina virtual de testes (QEMU/KVM).
- [x] Escrever o esqueleto do `lang` em Rust (CLI com `clap`) e o comando `lang install` mínimo.
- [x] Definir o conjunto mínimo de pacotes do repositório base (`core`).
- [x] Implementar o parser de receitas (`recipe.rs`) com validação de esquema.
- [x] Implementar o resolvedor de feature flags e profiles (`features.rs`).
- [x] Implementar `fetch.rs` com cache de sources indexado por hash.
- [x] Prototipar a sandbox de build com `unshare`/namespaces (`sandbox.rs`).
- [x] Escrever as primeiras 10 receitas do repositório `core` e validar o build de ponta a ponta.
- [x] Escrever a receita do `apk-tools` (build estático contra musl) e validar `apk add` dentro do chroot. (validado em VM: `apk add jq curl` + HTTPS; rede via udhcpc, `alpine-keys`)
- [x] Implementar no `lang` a consulta ao banco do `apk` (`/lib/apk/db/`) para bloquear sobreposição de pacotes. (`apkdb.rs`; hook inverso: stanza virtual `lang-<pkg>` via `apk_provides` na receita)
- [x] Compilar o toolchain Rust para musl dentro do sistema (self-hosting). (receita `rust` = dist oficial musl, bootstrap binário; `lang` compilado com `cargo` dentro do rootfs; rustc a partir do source fica para depois)
- [x] Definir as flags de hardening padrão do toolchain (PIE/SSP/RELRO) no profile `hardened`. (feature global `hardened` → CFLAGS/LDFLAGS; receitas devem usar $CFLAGS/$LDFLAGS)
- [x] Implementar assinatura minisign do índice do repositório. (`index.rs`, `lang index`, verificação em sync/install)
- [x] Criar pipeline de CI que compila o sistema base do zero (teste de reprodutibilidade). (`ci.sh`: testes + 2 builds + comparação de hashes + imagens com limite; falta rodar o `core` completo num runner)
- [x] Implementar `lang image build` com os targets docker, qcow2, iso e wsl + limites de tamanho no CI. (docker/wsl/qcow2/iso live + limite por manifesto em `lang-repo/images/`; iso = live em initramfs, sem instalador em disco)
- [x] Implementar o instalador adaptativo (detecção de RAM/CPU/disco, zram automático). (serviço OpenRC `lange-tune`: zram = RAM/2 se RAM ≤ 2 GB e `jobs` = nº de CPUs; validado em VM 256 MB: zram 114 MB, jobs=2; falta detecção de disco/scheduler de I/O)
- [x] Validar o boot em VM com 256 MB de RAM (tier mínimo) e documentar consumo real. (boot via GRUB OK; ~10 MB RAM usados após o boot; `mkimage.sh`)
- [x] Avaliar toolchain cruzada `aarch64-unknown-linux-musl` para Raspberry Pi. (avaliado: o alvo Rust instala, mas o `lang` tem deps C — zstd/lzma/ring — e precisa de `aarch64-linux-musl-gcc`; plano: receita `gcc` com `--target=aarch64-linux-musl`)
- [ ] **No final de tudo:** plano de distribuição de atualizações para quem já instalou (canais stable/develop, repositório de receitas assinado, `lang sync && lang upgrade`, atualização de kernel/bootloader com rollback, imagens versionadas, `apk` do lado Alpine).
- [ ] File server na edição server (a definir depois: Samba, NFS ou algo leve; foco em tamanho/segurança).
- [ ] Filesystems além do ext4 no instalador (btrfs/xfs/f2fs) e criptografia de disco (LUKS), a definir depois.
- [x] Documentar o processo de bootstrap completo (guia estilo LFS). (`BOOTSTRAP.md`)

---

## 10. Decisões em Aberto

| Questão | Opções | Status |
|---|---|---|
| Sistema de init | OpenRC vs s6 | A decidir (OpenRC é mais familiar; s6 é mais minimalista) |
| Bootloader | GRUB vs syslinux vs Limine | GRUB assumido por padrão |
| Formato do banco de dados | Diretórios + arquivos vs SQLite | Diretórios assumidos (mais auditável) |
| Assinatura de receitas | GPG vs minisign | minisign assumido (simplicidade, herança Alpine) |
| Compressão dos tarballs | xz vs zstd | xz por padrão; zstd avaliado pela velocidade |
| Userspace Rust | BusyBox puro vs `uutils-coreutils` híbrido | BusyBox no bootstrap; híbrido no roadmap |
| Cache de binários | Nunca vs cache local opt-in | Cache local opt-in (`binpkgs`) para reuso na mesma máquina |
| Repositórios do `apk` | Somente Alpine oficial vs repositórios de terceiros | Alpine oficial por padrão; terceiros exigem chave registrada |
| Arquiteturas além de `x86_64` | `aarch64`, `riscv64` | `aarch64` no roadmap (SBCs, servidores ARM); `riscv64` futuro |
| Flatpak | Suportar vs não | Opcional via `apk add flatpak` (runtime glibc embutido no app; exige bubblewrap, ostree, dbus, FUSE, user namespaces). Fora do perfil leve (runtimes > 500 MB). |
| Snap | Suportar vs não | **Não suportado** (`snapd` exige systemd, AppArmor e glibc; vai contra as não-metas). |
| Interface gráfica | X11 vs Wayland | Wayland + compositor leve (`labwc`), `foot`, `seatd` (sem logind/systemd); renderer pixman em VM, Mesa em hardware real. Implementado: `lang image build --target desktop` (labwc + foot, ~34 MB de RAM) e `--target gaming` (Mesa/Vulkan, PipeWire, SDL2, RetroArch, OpenTTD, Luanti, Flatpak; OpenTTD validado na sessão). |
| Raspberry Pi | aarch64 | Pi 3/4/5 e Zero 2 W. Implementado `lang image build --target pi` (Alpine aarch64 + nossa política + `lang` cross-compilado); validado só no QEMU raspi3b. Pendências: teste em hardware real, kernel próprio, receitas do core cruzadas. Pi Zero/1 (ARMv6) fora do alvo. |
| Portage (Gentoo) | Incluir vs não | **Não incluído por padrão**: exige Python, bash e ferramentas GNU (centenas de MB), árvore de ebuilds > 1 GB e criaria um terceiro dono de arquivos em `/usr`. O `lang` já cumpre o papel. Opcional: Gentoo Prefix em `/opt/gentoo` ou container/chroot com stage3 musl. |
