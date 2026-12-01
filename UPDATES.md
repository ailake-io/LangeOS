# Como as atualizações chegam a quem já instalou o LangeOS

Princípios: **o usuário escolhe o que instalar**; **segurança é sempre sinalizada com destaque**; nada é
instalado sem assinatura válida; toda atualização pode ser desfeita.

## Arquitetura

```
 receitas (git)  ──►  build limpo no CI (sandbox, ambiente reproduzível)
                          │  lang pack  → pkgs/NOME-VERSÃO-rN-ARCH.lang
                          ▼
              repositório estático (modo legado: INDEX + assinaturas + pkgs/; modo TUF: metadata/ + targets/)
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

### Modo TUF

O cliente também oferece o protocolo [TUF 1.0](https://theupdateframework.github.io/specification/v1.0.36/),
via biblioteca `tough`. Ative-o com `protocol = "tuf"` em `[update]` e instale
`/etc/lang/update.root.json` por um canal confiável fora de banda. Esse root é o ponto inicial de confiança;
sem ele, o cliente falha fechado. O cliente valida root, timestamp, snapshot e targets, incluindo assinaturas
e limiares por papel, versões anti-rollback, expiração, hashes e tamanhos, e guarda estado local em
`/var/lib/lang/tuf/datastore`. Use `metadata/` e `targets/` na raiz do repositório. O modo aceita `https://`
e `file://` (o segundo é útil para testes locais).

O LangeOS representa cada pacote como um target plano com campos codificados no nome; os metadados
assinados do TUF fornecem hash e tamanho. O cliente atualmente usa somente o papel top-level `targets`;
delegações não estão implementadas. Para montar um repositório local, use
`contrib/publish-tuf.sh ROOT SAÍDA SERIAL --root ROOT.json --key CHAVE [--key CHAVE ...] [--security pacote,pacote]`.
O comando requer `lang`, `tuftool` e chaves privadas de targets/snapshot/timestamp. Mantenha a raiz e as
chaves de produção fora do checkout, CI comum e servidor de hospedagem.

Para repetir o teste de integração do CI, compile `lang` com
`cargo build --locked --manifest-path lang/Cargo.toml` e execute `contrib/vmtest/test-tuf.sh`
com `tuftool` 0.17.0 no PATH. O teste usa chaves descartáveis e um repositório local.
Com `TEST_FULL_FILESYSTEM=1`, o teste usa `sudo -n` para montar e desmontar um tmpfs
descartável de 1 MiB no destino de instalação. Ele enche esse volume, verifica a recusa
da atualização e confirma que ela funciona depois de liberar espaço. O CI habilita
esse cenário.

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
5. No modo legado, se o quorum confiável for perdido ou comprometido antes da transição, não há raiz de
   recuperação independente: reinstale/recupere por mídia confiável com um keyring novo. No modo TUF, a
   rotação de root segue o protocolo TUF e exige as assinaturas da raiz confiável atual e da nova raiz.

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

`lange-update --sync-only` retorna erro quando a consulta ao canal falha. A
execução normal ainda pode usar o índice em cache se o cliente o aceitar, mas
retorna um código diferente de zero se alguma etapa falhar. Se a atualização
do menu de boot falhar, resolva o erro antes de reiniciar. Em `--check`, os
códigos 0, 1 e 2 indicam, respectivamente, nenhuma atualização, atualizações
comuns e atualizações de segurança. O código 3 indica falha ao consultar o canal
ou listar as atualizações Alpine.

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

A partir de `lang 0.2.1` com `base-system 0.37`, uma atualização binária de um
pacote já instalado registra a versão anterior antes de alterar o sistema.
Se a operação for interrompida, o serviço OpenRC `lange-update-recover`
restaura a versão anterior e os registros do `lang` e do apk na próxima
inicialização. `doas lang recover` executa a mesma recuperação sem reiniciar.
O mecanismo usa a cópia local e funciona sem acesso ao canal.

## Kernel e bootloader

Em x86-64, `lang 0.2.2` preserva o kernel e os módulos da versão anterior
durante a atualização binária. Com `base-system 0.38`, `lange-update-grub`
agenda uma tentativa para o kernel novo. O serviço OpenRC `lange-boot-confirm`
só o torna padrão depois que a inicialização alcança o runlevel padrão e o
serviço de recuperação de pacotes terminou com sucesso.

- Com GRUB, a tentativa só começa depois que o bootloader a consome no
  `grubenv`. Se não conseguir gravá-lo, o GRUB mantém o kernel confirmado como
  padrão e oferece os demais no menu. Se o carregamento falhar, o GRUB reinicia
  com o kernel confirmado. Por padrão são mantidos os três mais recentes, além
  do kernel confirmado e do kernel em execução, se necessário.
- Com Secure Boot, a UKI de teste é assinada e agendada em `BootNext`. A
  ordem de boot permanece a mesma até o sistema confirmar a tentativa.
  O firmware e as chaves LangeOS devem continuar ativos para a confirmação.

Se um kernel de teste falhar antes da confirmação, o próximo boot usa a
versão confirmada. O kernel de teste reinicia após 15 segundos em caso de
*pânico*. Um travamento que não gere pânico ainda pode exigir reinicialização
manual. A promoção verifica a inicialização do sistema. Os serviços de
aplicação e a sessão gráfica têm seus próprios testes de saúde.

Para atualizar instalações anteriores por um canal, publique e distribua
`lang 0.2.2` e `base-system 0.38` antes de ofertar um kernel novo. A
transição requer uma nova execução de `lang upgrade` com o gerenciador já
atualizado. Use um `kernelrelease` diferente em cada build de kernel
publicado, para manter os arquivos da tentativa e da versão de recuperação
em caminhos distintos.

## Pacotes Alpine (apk)

Continuam pelo `apk`, do repositório do Alpine fixado na versão da imagem (v3.22), com as chaves do
`alpine-keys`. `lange-update` mostra o que há e deixa escolher. Trocar de versão do Alpine é uma decisão
explícita (nova release do LangeOS), não uma atualização silenciosa.

## Canais e publicação

- `stable` e `develop`: dois repositórios independentes (URLs diferentes, cada um com seu `serial`).
  O canal é só o `url` em `/etc/lang/lang.toml`.
- Montar (legado): `contrib/publish.sh ROOT SAÍDA SERIAL --key CHAVE1 --key CHAVE2 [--legacy-key CHAVE_ANTIGA] [--security pacote,pacote]`. `ROOT`
  é um root `lang` construído a partir das receitas da release, num builder limpo. `SAÍDA` precisa ainda
  não existir: o script monta os pacotes e metadados numa pasta temporária nova e só então renomeia para o
  destino, evitando carregar pacotes obsoletos. Repita `--key` para cada assinatura de quorum. A primeira
  chave assina `INDEX.minisig`; `--legacy-key` pode manter uma assinatura antiga durante a migração. Chaves
  criptografadas pedem a senha; `ALLOW_PASSWORDLESS_SIGNING=1` é apenas para testes locais descartáveis.
- Montar (TUF): `contrib/publish-tuf.sh ROOT SAÍDA SERIAL --root ROOT.json --key CHAVE [--key CHAVE ...] [--security pacote,pacote]` cria um repositório TUF novo. Confira as expirações e versões dos metadados antes de publicar. Teste primeiro com chaves descartáveis e um root local.
- Hospedar: não aponte o script para o diretório ativo do canal. Valide a pasta montada num root de teste;
  envie primeiro os `.lang` imutáveis, depois `INDEX.minisig` e `INDEX.signatures`, e substitua `INDEX` por
  último. Configure o índice e as assinaturas para revalidação a cada acesso (TTL mínimo zero no CDN), pois
  cache inconsistente causa falha fechada. Pacotes com hash/tamanho assinados podem ter cache longo. Mantenha
  pacotes antigos enquanto índices ativos ou clientes que ainda possam usar rollback dependerem deles.
- Hospedar (TUF): envie os targets imutáveis e a cadeia de raízes versionadas, depois os metadados
  targets e snapshot e, por último, `timestamp.json`. Configure o timestamp para revalidação e retenha
  as versões de root necessárias a clientes que ficaram offline. Use repositórios e raízes confiáveis
  distintos para `develop` e `stable`, e ensaie a troca de canal com estado de confiança separado.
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

Limitações e pendências: o modo TUF foi testado localmente com `file://`, chaves descartáveis, rejeição de
target adulterado e instalação de pacote válido. A implementação usa `tough` (TUF 1.0.0) e ainda não
suporta papéis delegados. O TUF requer root e chaves de produção provisionados por cerimônia fora de banda;
isso, a atualização da imagem base para instalar o root, testes de rotação/recuperação com essas chaves e a
hospedagem dos canais continuam pendentes. O modo legado permanece disponível para compatibilidade.
No modo legado, `expires` exige relógio confiável e o cliente recusa índices quando o relógio está antes do
epoch mínimo de 2026; a chave instalada atualmente é de desenvolvimento.
