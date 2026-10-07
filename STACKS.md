# Dados, IA e blockchain: stacks prontos

**A ISO é mínima de propósito** (só o sistema base e as ferramentas de disco do instalador, ~50 MB). Nada de
banco de dados, Python, desktop ou jogos vem pré-instalado: você instala **depois**, quando quiser, com um
comando. As próprias edições são stacks:

```
doas lange-stack install server        # o conjunto básico de servidor
doas lange-stack install desktop       # sessão gráfica (busca o kernel gráfico via `lang get`)
doas lange-stack install gaming
```

`lange-stack` instala o pacote certo, aplica padrões seguros **ajustados à máquina** (RAM/CPU/disco) e diz o
que fazer a seguir. Cada stack é um arquivo de texto em `/usr/share/lange/stacks/` (os seus em
`/etc/lange/stacks.d/`): leia, copie, mude.

```
lange-stack list                      o que existe e o que está instalado
lange-stack info postgres             pacotes, serviços, portas e notas
doas lange-stack install postgres valkey data-science
doas lange-stack install bitcoin-node --open 8333/tcp      publicar uma porta é sempre explícito
doas lange-stack remove postgres      remove os pacotes exclusivos do stack (seus dados ficam)
```

## O que há

| Área | Stacks | Como roda |
|---|---|---|
| Linguagens | `dev-c`, `python`, `node`, `go`, `rust`, `java` | nativo (musl) |
| Contêineres | `containers` (Podman rootless), `docker`, `k3s` | nativo; modelos compose em `/usr/share/lange/compose/` (Kafka, ClickHouse, Ollama) |
| Dados | `postgres`, `mariadb`, `valkey` (compatível com Redis), `memcached`, `nats`, `mosquitto` | nativo, só em `localhost`, ajustados à RAM |
| Ciência de dados | `data-science` (NumPy, pandas, SciPy, scikit-learn, Matplotlib, statsmodels, Arrow, Jupyter) | nativo |
| IA | `ai-ml` (ML clássico em CPU), `ai-llm` (llama.cpp compilado para a sua CPU), `ai-gpu` / `glibc` (PyTorch, TensorFlow, CUDA) | nativo / compilado / contêiner glibc |
| Servidor de arquivos | `samba` (SMB3 obrigatório, sem convidado, assinatura exigida), `nfs` (só NFSv4, nada exportado até você listar) | nativo; porta fechada até `lange-firewall allow` para a sua LAN |
| Segurança | `secureboot` (Secure Boot com as suas chaves: UKI assinado pelo firmware; o kernel entra em *lockdown*) | nativo, só UEFI |
| Linguagem Kof | `kof` (compilador oficial no contêiner glibc; programas `--profile freestanding` rodam direto no LangeOS, estáticos e sem libc) | contêiner glibc para compilar; binário nativo para rodar |
| Programas gráficos | `apps` (arquivos, editor, imagens, PDF, vídeo, mixer), `browser` (Firefox), `flatpak` (Flathub) | só nas edições com interface; aparecem no menu com ícone |
| Blockchain | `blockchain-dev` (Node, Go, Rust), `bitcoin-node` (poda sozinho se o disco for pequeno), `ethereum-dev` (geth), `ipfs` (kubo) | nativo |

## Limites honestos

Steam recebe somente `/usr/lib/udev/rules.d`, `/etc/udev/rules.d` e `/run/udev` em modo somente leitura para controles; o sandbox não recebe a árvore completa do sistema host.

- **PyTorch, TensorFlow, ONNX Runtime, Ollama e conda não têm build para musl.** Rodam no contêiner glibc
  rootless (`lange-glibc`, Ubuntu 24.04 verificado por SHA-256, via bubblewrap) ou em contêineres Podman.
  `llama.cpp` é compilado do código-fonte na sua máquina (commit fixado e conferido; as ferramentas de
  compilação são removidas depois).
- **GPU:** o caminho existe (`lange-glibc run --gpu`, `/dev/dri`, `/dev/kfd`, `/dev/nvidia*`) mas **não foi
  testado com GPU real**; NVIDIA exige o driver no host e as bibliotecas correspondentes no contêiner.
- Kafka, Spark, ClickHouse, Airflow, Ollama e nós de Ethereum com consenso: via contêiner (modelos compose),
  não pacote nativo. Os modelos de IA (arquivos `.gguf`) não vêm incluídos.
- Mainnet do Ethereum precisa de um cliente de consenso (Lighthouse/Prysm) em contêiner.

## Segurança

- Todo serviço escuta em `127.0.0.1`. **Nenhum stack abre porta sozinho** (há um teste que garante isso);
  publicar é `--open PORTA/proto` ou `doas lange-firewall allow PORTA`, e cada porta aberta é um arquivo
  legível em `/etc/nftables.d/`.
- O firewall é uma tabela própria (`inet lange`); Docker, Podman e k3s mantêm as suas. **Portas publicadas
  por contêineres (`-p`) passam pelo encaminhamento e ignoram o firewall de entrada**: publique em
  `127.0.0.1` a menos que o serviço deva ser público. O grupo `docker` equivale a root.
- Podman rootless usa user namespaces (`USER_NS` está ligado no kernel por isso, e pelo sandbox de build).
  É uma superfície de ataque a mais no kernel: aceitável em máquina de desenvolvimento/servidor de cargas,
  mas reavalie em hosts expostos que não rodam contêineres (`sysctl user.max_user_namespaces=0` os desliga;
  builds do `lang` falham fechados (ou exigem o escape hatch de desenvolvimento `LANG_ALLOW_UNSANDBOXED=1`) e o Podman deixa de funcionar).
- Contêineres exigem nome completo de imagem (`docker.io/library/alpine`); nomes curtos são recusados.
- BPF não privilegiado continua desligado; `BPF_SYSCALL` está no kernel só para o controle de dispositivos do
  cgroup v2 (runc/crun).
