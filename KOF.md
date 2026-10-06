# Kof no LangeOS

[Kof](https://github.com/KofLang/Kof4j) é uma linguagem com um compilador e vários alvos (JVM, native x86_64,
native riscv64/aarch64, JS). Esta página diz o que funciona no LangeOS, como instalar e quais são os limites.
Versão testada: **Kof 0.5.0-beta** (release `linux-x86_64`).

## O que cabe no LangeOS

| Alvo do Kof | No LangeOS |
|---|---|
| `native --profile freestanding` | **Roda direto.** Binário estático, sem libc, sem JVM (hello world: 36 KB). É o alvo certo. |
| `native` (perfil padrão) | Liga contra o **glibc**: só roda dentro do contêiner `lange-glibc`. |
| `native.arm` | aarch64 (Raspberry Pi); mesmo perfil. Não testado aqui. |
| `jvm`, `js` | Precisam de um JDK 25 (glibc, 300 MB); rodam no contêiner `lange-glibc`. |

Por que um contêiner: o compilador do Kof é um programa Java (classes da versão 69, ou seja, **JDK 25**) e o release
traz um Temurin 25 para glibc. O Alpine 3.22 (base do LangeOS) vai só até o OpenJDK 21, então o JDK nativo musl
ainda não serve. O `lange-glibc` já existe para esse tipo de caso.

## Instalar

```sh
doas lange-stack install kof        # contêiner glibc + Kof (≈ 350 MB no seu home) + binutils (as, ld)
kof version                         # kof 0.5.0-beta
```

O download do release é conferido por SHA-256 fixado no stack (um arquivo diferente é recusado). A instalação é
por usuário, em `~/.local/share/kof`; `/usr/local/bin/kof` é um wrapper que roda o Kof no contêiner. Seus projetos
em `$HOME` e `/tmp` são compartilhados com o contêiner.

## Usar

```sh
cat > hello.kf <<'EOF'
main() {
    var soma = 0
    for (var i = 1; i <= 10; i++) {
        soma = soma + i
    }
    println("ola do Kof no LangeOS, soma = " + soma)
}
EOF
kof build . --target native --profile freestanding --output out
./out/Default/Main                  # roda aqui, direto no LangeOS
```

## Verificado (VM, imagem server)

- `doas lange-stack install kof` instala e `kof version` responde.
- Um programa `main()` com laço e concatenação compila em `--profile freestanding` e **roda no LangeOS (musl)**.
- Sem `--profile freestanding`, o binário sai dinâmico (pede `/lib64/ld-linux-x86-64.so.2`) e não roda fora do contêiner.

## Limites

- Segundo a documentação do Kof (código `NATIVE003`), o perfil `freestanding` recusa **na compilação** o que depende de libc (impressão de ponto flutuante, `kof.db`,
  `math.pow`, etc.). Para isso use o perfil padrão dentro do contêiner, ou o alvo JVM.
- O compilador roda no contêiner glibc (pesado: ~350 MB + o Ubuntu base). Quem só executa programas já compilados
  não precisa de nada disso: o binário freestanding roda sozinho.
- Não testados: alvos `jvm`/`js`, `native.arm` em hardware, empacotar programas Kof como `.lang`, Kof 0.5.0-beta é
  uma versão beta.

## Próximos passos possíveis

1. Receita de `lang` para empacotar um programa Kof (compilar em `freestanding`, instalar o binário).
2. Imagem de contêiner: `docker-min` + o binário Kof (ou `scratch`): dezenas de KB no total.
3. JDK 25 nativo musl (quando o Alpine publicar) para dispensar o contêiner glibc no compilador.
