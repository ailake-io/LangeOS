# Como as atualizações chegam a quem já instalou o LangeOS

Princípios: **o usuário escolhe o que instalar**; **segurança é sempre sinalizada com destaque**; nada é
instalado sem assinatura válida; toda atualização pode ser desfeita.

## Arquitetura

```
 receitas (git)  ──►  build limpo no CI (sandbox, ambiente reproduzível)
                          │  lang pack  → pkgs/NOME-VERSÃO-rN-ARCH.lang
                          ▼
              repositório estático  (INDEX + INDEX.minisig + pkgs/)
                          │   HTTPS (qualquer host estático) ou file://
                          ▼
   máquina do usuário:  lang sync  →  lang upgrade  →  lange-update-grub
```

- **Pacote `.lang`**: tar comprimido com zstd; `.LANG/manifest` lista cada arquivo com sha256; modos exatos
  (setuid incluso); dono root; bytes idênticos para o mesmo conteúdo. `unpack` recusa caminhos que escapam,
  hash diferente e arquivos fora do manifesto.
- **`INDEX`** (assinado com minisign): `serial` (nunca diminui: bloqueia **rollback**), `expires` (bloqueia
  índice **congelado/obsoleto**) e, por pacote, versão, release, arquitetura, sha256, tamanho e flags
  `security` / `reboot`. O cliente confere a assinatura de novo a cada `upgrade`, rejeita entradas repetidas e caminhos de pacote inesperados, e exige que mudanças no índice avancem o `serial`.
- **Chave**: a pública fica em `/etc/lang/update.pub` (vem na instalação). A secreta fica **offline**, fora do
  repositório. A chave do repositório hoje é de **desenvolvimento**; antes da 1.0 gerar a chave de release
  num dispositivo offline, publicar a pública e planejar a rotação (duas chaves aceitas durante a troca).

## Segurança primeiro

| Situação | O que o usuário vê |
|---|---|
| Há correção de segurança | banner vermelho no `lang sync`/`upgrade`, **no login** ("N SECURITY update(s) pending"), listada **antes** das outras e marcada `[SECURITY]`; `lang upgrade --check` sai com código **2** (monitoramento) |
| Prompt interativo | a opção padrão (Enter) passa a ser **"só segurança"** |
| Usuário pula a correção | aviso amarelo: "você continua exposto às vulnerabilidades corrigidas" |
| `hold` em pacote com correção | `--all` o pula, mas o aviso aparece; instalar por nome ignora o hold |

O índice é atualizado todo dia por cron (`lange-update --sync-only`) só para anunciar; **nada é instalado
sozinho**.

## Liberdade do usuário

```
lang upgrade --check                 só lista
lang upgrade                         lista numerada; escolha: [a]ll, [s]egurança, [n]enhum, ou 1,3,5-7
lang upgrade zlib openssl            só esses
lang upgrade --security              só correções de segurança
lang upgrade --all --except lang     tudo menos…
lang hold gcc  /  lang hold gcc --release    fixa/solta uma versão
lang rollback openssl                volta à cópia salva antes da última atualização
lange-update                         lang + Alpine (apk), com a mesma escolha, e atualiza o menu de boot
```

Arquivos editados em `/etc` **nunca** são sobrescritos: a versão nova fica ao lado como `*.lang-new`.

## Kernel e bootloader

O kernel instala como `/boot/vmlinuz-<versão>` (e `/lib/modules/<versão>`), ao lado dos anteriores.
`lange-update-grub` escreve o `grub.cfg` com o mais novo como padrão e os anteriores como "(previous)":
um kernel que não boota nunca deixa a máquina sem saída. Mantém 3 por padrão. Atualização de kernel avisa
"reboot required" (`/run/reboot-required`).

## Pacotes Alpine (apk)

Continuam pelo `apk`, do repositório do Alpine fixado na versão da imagem (v3.22), com as chaves do
`alpine-keys`. `lange-update` mostra o que há e deixa escolher. Trocar de versão do Alpine é uma decisão
explícita (nova release do LangeOS), não uma atualização silenciosa.

## Canais e publicação

- `stable` e `develop`: dois repositórios independentes (URLs diferentes, cada um com seu `serial`).
  O canal é só o `url` em `/etc/lang/lang.toml`.
- Publicar: `contrib/publish.sh ROOT SAÍDA SERIAL CHAVE_SECRETA [pacotes-com-correção-de-segurança]` e subir
  a pasta para o host estático (GitHub Pages, S3, nginx…). `ROOT` é um root `lang` construído a partir
  das receitas da release, num builder limpo.
- CI (a fazer no repositório): ao marcar uma tag, construir, rodar `lange-audit` e os testes em VM,
  publicar em `develop`; promover para `stable` só depois de um período de teste.

## Ameaças cobertas

| Ameaça | Defesa |
|---|---|
| Mirror comprometido / MITM | assinatura minisign do índice + sha256 de cada pacote no índice |
| Rollback para versão vulnerável | `serial` monotônico guardado no cliente |
| Índice congelado (esconder correções) | `expires` |
| Pacote malicioso com caminho `../` ou arquivo extra | `unpack` valida caminhos e manifesto |
| Atualização quebra o sistema | cópia de rollback + kernel anterior no menu + `rollback` |
| Chave de release vazada | rotação planejada; chave nunca no repositório |

Limitações conhecidas: sem threshold de assinaturas (uma chave só); `expires` não é checado em máquinas com
relógio anterior a 2026 (sem RTC/NTP); o repositório ainda não está hospedado; a chave é de desenvolvimento.
