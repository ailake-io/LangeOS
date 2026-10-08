# Como as atualizações chegam a quem já instalou o LangeOS

Princípios: **o usuário escolhe o que instalar**; **segurança é sempre sinalizada com destaque**; nada é
instalado sem assinatura válida; toda atualização pode ser desfeita.

## Arquitetura

```
 receitas (git)  ──►  build limpo no CI (sandbox, ambiente reproduzível)
                          │  lang pack  → pkgs/NOME-VERSÃO-rN-ARCH.lang
                          ▼
              repositório estático  (INDEX + INDEX.minisig + INDEX.signatures + pkgs/)
                          │   HTTPS (qualquer host estático) ou file://
                          ▼
   máquina do usuário:  lang sync  →  lang upgrade  →  lange-update-grub
```

- **Pacote `.lang`**: tar comprimido com zstd; `.LANG/manifest` lista cada arquivo com sha256; modos exatos
  (setuid incluso); dono root; bytes idênticos para o mesmo conteúdo. `unpack` recusa caminhos que escapam,
  hash diferente e arquivos fora do manifesto.
- **`INDEX`** (assinado com minisign): `serial` (nunca diminui: bloqueia **rollback**), `expires` (bloqueia
  índice **congelado/obsoleto**) e, por pacote, versão, release, arquitetura, sha256, tamanho e flags
  `security` / `reboot`. `INDEX.minisig` preserva uma assinatura para clientes antigos; clientes novos
  verificam `INDEX.signatures` contra os limiares configurados. O cliente revalida a assinatura a cada
  `upgrade`, rejeita caminhos inesperados e exige serial crescente quando o conteúdo muda.
- **Keyring**: `/etc/lang/update.keys` define grupos de confiança e o limiar de cada grupo. Um índice precisa
  satisfazer o quorum completo de pelo menos um grupo; assinaturas repetidas contam uma vez. Durante a
  rotação, o keyring aceita o grupo antigo ou o novo. `/etc/lang/update.pub` continua como fallback para
  sistemas que ainda não receberam `update.keys`.
- **Chaves privadas**: as chaves de release devem ficar **offline**, fora do repositório e do CI. A chave
  versionada atual serve apenas para desenvolvimento. Antes de distribuir a release, substitua o grupo
  `development` por chaves de release independentes, por exemplo um quorum de 2 entre 3 custodiante(s).

### Rotação e recuperação do keyring

1. Em cada dispositivo offline, gere uma chave minisign criptografada (sem `--passwordless`), com
   `umask 077` e arquivos fora do checkout:

   ```sh
   umask 077
   rsign generate --public-key-path release-N.pub --secret-key-path release-N.key --comment "LangeOS release N"
   ```

   Use custodiantes/dispositivos distintos para cada chave e faça backups de recuperação controlados por
   eles. Teste as cópias antes de usar; não coloque segredos no repositório, no runner ou no host.
2. Publique uma atualização do pacote que contém `/etc/lang/update.keys`, trocando o keyring antigo por
   dois grupos: `old` e `new`, cada qual com seu limiar. Assine esse índice com o quorum antigo, já confiável
   pelos clientes. O pacote é autenticado antes de instalar o keyring novo.
3. Durante a sobreposição, aceite o quorum antigo **ou** o novo no cliente. Continue incluindo o quorum
   antigo em `INDEX.signatures` enquanto houver clientes com o keyring antigo; também pode incluir o novo
   quorum para validar a operação. Mantenha `INDEX.minisig` assinado por uma chave antiga enquanto houver
   clientes legados que ainda não entendem `INDEX.signatures`.
4. Depois do prazo de migração, publique um keyring só com `new`, assinado pelo quorum novo. Clientes que
   ficaram offline com o keyring antigo precisarão primeiro receber uma atualização assinada por uma chave
   ainda confiável para eles; defina esse prazo e o canal de suporte antes da troca.
5. Se o quorum confiável for perdido ou comprometido antes da transição, o protocolo atual não tem uma
   raiz de recuperação independente: reinstale/recupere por mídia confiável com um keyring novo. Para
   recuperação e rotação de raiz autenticadas no próprio cliente, adote TUF em uma evolução futura.

Se um administrador alterou `/etc/lang/update.keys`, o instalador preserva o arquivo e grava o novo como
`/etc/lang/update.keys.lang-new`. Revise e instale esse arquivo conscientemente, mantendo uma cópia do
keyring anterior e verificando que o novo quórum assina o índice publicado antes de remover chaves antigas.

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
- Montar: `contrib/publish.sh ROOT SAÍDA SERIAL --key CHAVE1 --key CHAVE2 [--legacy-key CHAVE_ANTIGA] [--security pacote,pacote]`. `ROOT`
  é um root `lang` construído a partir das receitas da release, num builder limpo. `SAÍDA` precisa ainda
  não existir: o script monta os pacotes e metadados numa pasta temporária nova e só então renomeia para o
  destino, evitando carregar pacotes obsoletos. Repita `--key` para cada assinatura de quorum. A primeira
  chave assina `INDEX.minisig`; `--legacy-key` pode manter uma assinatura antiga durante a migração. Chaves
  criptografadas pedem a senha; `ALLOW_PASSWORDLESS_SIGNING=1` é apenas para testes locais descartáveis.
- Hospedar: não aponte o script para o diretório ativo do canal. Valide a pasta montada num root de teste;
  envie primeiro os `.lang` imutáveis, depois `INDEX.minisig` e `INDEX.signatures`, e substitua `INDEX` por
  último. Configure o índice e as assinaturas para revalidação a cada acesso (TTL mínimo zero no CDN), pois
  cache inconsistente causa falha fechada. Pacotes com hash/tamanho assinados podem ter cache longo. Mantenha
  pacotes antigos enquanto índices ativos ou clientes que ainda possam usar rollback dependerem deles.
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
| Comprometimento de uma chave | limiar de assinatura por grupo; durante a rotação, grupos antigo e novo podem coexistir |

Limitações conhecidas: o keyring e os quorums são específicos do LangeOS; o protocolo ainda não implementa
os papéis root/targets/snapshot/timestamp do TUF. O parser, os quorums, a aceitação dos grupos antigo e
novo e a rejeição de downgrade abaixo do limiar foram testados localmente com chaves descartáveis; falta
ensaiar a cerimônia de rotação/recuperação usando as chaves de produção antes de `stable`. `expires` exige
relógio confiável e o cliente recusa índices quando o relógio está antes do epoch mínimo de 2026; o
repositório ainda não está hospedado; a chave instalada é de desenvolvimento.
