# rsonar

Análise estática de qualidade para projetos JavaScript e TypeScript. É um executável único, escrito em Rust, que calcula 10 métricas e grava um relatório HTML que abre direto no navegador. Não usa servidor, banco de dados nem rede.

![Visão geral do relatório: um cartão para cada uma das 10 métricas, as ocorrências por severidade e os arquivos que pedem mais atenção](docs/images/visao-geral.png)

- [Instalação](#instalação)
- [Uso](#uso)
- [Métricas](#métricas)
- [Relatório](#relatório)
- [Configuração](#configuração)
- [Limitações conhecidas](#limitações-conhecidas)
- [Desempenho](#desempenho)
- [Desenvolvimento](#desenvolvimento)

## Instalação

É preciso ter o [Rust](https://rustup.rs) 1.94 ou mais novo. Na raiz deste repositório:

```sh
cargo install --path . --locked
```

O comando `rsonar` fica em `~/.cargo/bin`. `--locked` usa as versões das dependências com que ele foi testado. Para só compilar, use `cargo build --release`, que gera `target/release/rsonar`; o arquivo não depende de mais nada e pode ser copiado para outra máquina com o mesmo sistema.

A rede é usada apenas pelo Cargo, para baixar as dependências na primeira compilação. O `rsonar` nunca a acessa.

## Uso

```sh
rsonar analyze ./meu-projeto
```

```text
zod: 286 arquivos (170 de teste), 25.009 linhas de código

  Complexidade ciclomática      média 2,6, máximo 107, 86 acima de 10
  Complexidade cognitiva        média 1,8, máximo 164, 81 acima de 15
  CBO                           média 5,7, máximo 25, 1 acima de 14
  LCOM4                         média 1,2, máximo 6, 5 acima de 1
  Duplicação                    16,5% das linhas, 108 blocos
  Dependências circulares       1 ciclo com 2 módulos, mais 2 só entre tipos
  Acoplamento Ca/Ce             média de 3,3 dependências por módulo
  Profundidade de aninhamento   média 0,6, máximo 7, 12 acima de 4
  Código morto                  0 certas, 5 suspeitas
  Findings                      0 erros, 8 avisos, 0 informações

Ocorrências: 0 erros, 294 avisos, 13 informações
Relatório: rsonar-report/rsonar-report.html
Concluído em 35 ms
```

Abra o arquivo indicado no navegador. São analisados `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts` e `.cts`, com ES Modules ou CommonJS. Pastas como `node_modules`, `dist`, `build` e `coverage` e o que estiver no `.gitignore` ficam de fora.

| Opção | Padrão | O que faz |
|---|---|---|
| `-o`, `--output <diretório>` | `rsonar-report` | Onde gravar o relatório |
| `-f`, `--format <html,json>` | `html` | Um formato, ou os dois separados por vírgula |
| `-m`, `--metrics <lista>` | todas | Calcula só estas [métricas](#métricas), separadas por vírgula |
| `--min-severity <nível>` | `info` | Descarta ocorrências abaixo de `info`, `warning` ou `error` |
| `--fail-on <nível>` | `error` | Severidade que faz o comando terminar com código 1: `info`, `warning`, `error` ou `never` |
| `-h`, `--help` | | Exibe a ajuda |
| `-V`, `--version` | | Exibe a versão |

```sh
rsonar analyze ./meu-projeto --output ./reports --format html,json
rsonar analyze ./meu-projeto --metrics complexity,duplication
rsonar analyze ./meu-projeto --min-severity warning
```

### Em um pipeline

| Código de saída | Significado |
|---|---|
| 0 | A análise terminou e nada atinge `--fail-on` |
| 1 | Há ocorrências que atingem `--fail-on`, ou arquivos com erro de sintaxe |
| 2 | A análise não pôde ser feita: argumentos, configuração ou diretório inválidos |

```sh
rsonar analyze . --format html,json --output reports --fail-on warning
```

Guarde `reports/` como artefato do pipeline. O resumo vai para a saída padrão; o andamento e os erros de sintaxe, para a saída de erro. Fora de um terminal, o andamento ocupa uma linha por etapa. Um erro de sintaxe em um arquivo não interrompe a análise dos outros.

A análise usa todos os núcleos. Para limitar, defina `RAYON_NUM_THREADS`.

## Métricas

| Métrica | Nome em `--metrics` | O que mede | Limite padrão |
|---|---|---|---|
| Complexidade ciclomática | `cyclomatic` | Quantos caminhos independentes cada função tem | 10 |
| Complexidade cognitiva | `cognitive` | Quanto cada função é difícil de ler, pesando o aninhamento | 15 |
| CBO | `cbo` | De quantas classes e módulos cada classe depende | 14 |
| LCOM4 | `lcom` | Em quantos grupos sem relação os métodos de cada classe se dividem | 1 |
| Duplicação | `duplication` | Que parte das linhas está em blocos repetidos, e onde | 100 tokens em 10 linhas |
| Dependências circulares | `circular-dependencies` | Módulos que dependem uns dos outros, direta ou indiretamente | |
| Acoplamento Ca/Ce | `coupling` | Quantos módulos dependem de cada um, e de quantos ele depende | Ce 20 |
| Profundidade de aninhamento | `nesting` | Quantas estruturas estão uma dentro da outra em cada função | 4 |
| Código morto | `dead-code` | O que não é usado ou nunca executa | |
| Findings | `findings` | 27 regras para condições suspeitas, Promises esquecidas, operações perigosas e outros enganos | |

`complexity` equivale a `cyclomatic,cognitive`.

### Definições

| Métrica | Definição |
|---|---|
| Ciclomática | `V(f) = 1 + D(f)`, em que `D(f)` são os pontos de decisão de `f`: `if`, laços, cada `case`, `catch`, `?:`, `&&`, `\|\|` e `??` |
| Cognitiva | `C(f) = Σ (1 + n) + H + F`: cada estrutura de controle soma 1 mais o nível de aninhamento `n` em que aparece; `H` são os `else` e `else if`; `F`, as sequências de operadores lógicos, os desvios com rótulo e a recursão |
| CBO | `CBO(C) = \|T(C)\| + \|M(C)\|`: tipos distintos que a classe usa, mais os módulos de que ela só usa funções e valores |
| LCOM4 | Número de componentes conexos do grafo que liga cada método aos atributos e métodos que ele usa por `this` |
| Duplicação | `linhas em blocos repetidos ÷ linhas comparadas`, em que um bloco é uma sequência maximal de tokens normalizados que aparece em dois ou mais lugares |
| Ciclos | Componentes fortemente conectados de `G = (V, E)`, com os módulos em `V` e `(a, b) ∈ E` quando `a` depende de `b` |
| Acoplamento | `Ca(m)` é o grau de entrada de `m` em `G`; `Ce(m)`, o de saída; `I(m) = Ce ÷ (Ca + Ce)` é a instabilidade |
| Aninhamento | `ND(f)` é o maior número de estruturas abertas ao mesmo tempo em algum ponto de `f` |

[docs/metricas.md](docs/metricas.md) traz cada definição por completo, com o que conta, o que não conta, exemplos e como os cálculos foram validados. [docs/regras.md](docs/regras.md) lista as regras.

### Variantes

Duas ferramentas podem dar valores diferentes para a mesma métrica por usarem definições diferentes. As do rsonar são estas:

- **LCOM é LCOM4**, de Hitz e Montazeri (1995). As variantes LCOM1, LCOM2, LCOM3 e LCOM5 não são calculadas nem misturadas. Construtores e membros estáticos ficam de fora.
- **Complexidade cognitiva** segue o white paper da SonarSource, com três diferenças: cada função é medida sozinha, em vez de somar as aninhadas na externa; `{cond && <Elemento/>}` em JSX não conta; e só a recursão direta é detectada. A implementação atual do SonarQube para JavaScript também difere do white paper: não conta sequências de `||` nem recursão.
- **Complexidade ciclomática** é a variante estendida de McCabe, em que os operadores lógicos também são decisões.
- **CBO** conta só o que a classe usa, não quem a usa.
- **Duplicação** ignora literais e nomes de variáveis locais. As duas equivalências podem ser desligadas.

### Certeza e suspeita

O rsonar separa o que consegue demonstrar do que apenas parece. Uma variável local nunca lida é uma afirmação. Uma exportação que nenhum módulo do projeto importa é uma **suspeita**: ela pode fazer parte de uma API pública. Suspeitas são marcadas no relatório e aparecem como `info`.

## Relatório

O HTML é um arquivo só, com estilo, script e dados embutidos. Ele não faz nenhuma requisição (a política de segurança da página proíbe) e não contém o caminho absoluto do projeto. [docs/exemplo.html](docs/exemplo.html) é um relatório pronto, gerado com `rsonar analyze tests/fixtures`. As imagens abaixo são de projetos maiores, o zod e o npm.

**Visão geral.** As 10 métricas, as ocorrências por severidade e os arquivos que pedem mais atenção. Cada cartão leva aos detalhes.

**Complexidade.** A distribuição das funções por faixa, com o limite marcado, o ranking das mais complexas e a média por arquivo.

![Aba Complexidade: distribuições de complexidade ciclomática, cognitiva e aninhamento, e a tabela das funções mais complexas](docs/images/complexidade.png)

**Arquitetura.** Os ciclos, um navegador das relações entre módulos, a matriz de dependências entre diretórios, o acoplamento de cada módulo e a coesão de cada classe.

![Aba Arquitetura: a lista de ciclos e o navegador de relações entre módulos](docs/images/arquitetura.png)

**Duplicação.** O percentual, os blocos repetidos com o código e todos os lugares em que cada um aparece.

**Findings.** Todas as ocorrências, com regra, severidade, mensagem, arquivo, linha, coluna, código e sugestão de correção. Os filtros são por arquivo, métrica, severidade e tipo de ocorrência.

![Aba Findings: ocorrências filtradas pela métrica Findings, cada uma com o código e a sugestão de correção](docs/images/findings.png)

### JSON

`--format json` grava os mesmos dados em `rsonar-report.json`:

| Campo | Conteúdo |
|---|---|
| `schemaVersion` | Muda quando um campo é removido, renomeado ou passa a significar outra coisa |
| `project`, `tool`, `analysis` | Nome do projeto, versão do rsonar, data, duração de cada etapa e métricas calculadas |
| `limits` | Os limites usados |
| `summary` | Totais, médias, máximos e distribuições |
| `files` | Para cada arquivo: linhas, acoplamento, funções e classes com as medidas de cada uma |
| `cycles` | Grupos de módulos em ciclo e os ciclos de cada grupo |
| `duplicatedBlocks` | Blocos repetidos e onde aparecem |
| `issues` | Ocorrências: regra, severidade, confiança, arquivo, posição, mensagem e sugestão |
| `parseErrors` | Erros de sintaxe |
| `rules` | Descrição de cada regra |

Por exemplo, para listar os erros no terminal com o [jq](https://jqlang.org):

```sh
jq -r '.issues[] | select(.severity == "error") | "\(.file):\(.line) \(.message)"' reports/rsonar-report.json
```

## Configuração

O arquivo `.rsonar.toml`, na raiz do projeto analisado, é opcional. Estes são todos os valores padrão; basta escrever o que for mudar:

```toml
[project]
# name = "Minha loja"   # sem isto, o nome do package.json ou o do diretório
entry_points = []       # somados aos detectados automaticamente
production = []         # caminhos de produção, mesmo que casem com `tests`
tests = [
  "test", "tests", "__tests__", "__mocks__", "__fixtures__", "e2e", "cypress",
  "*.test.*", "*.spec.*", "*.cy.*", "*.e2e.*",
]

[files]
extensions = ["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"]
ignore_dirs = [
  "node_modules", "bower_components", "dist", "build", "out", "coverage", "vendor",
  ".git", ".*",
]
extra_ignore_dirs = []  # somados a ignore_dirs
ignore_files = [
  "*.min.js", "*.min.mjs", "*.min.cjs", "*.bundle.js", "*.umd.js",
  "*.d.ts", "*.d.mts", "*.d.cts", ".pnp.*",
]
extra_ignore_files = [] # somados a ignore_files
respect_gitignore = true

[limits]                # uma ocorrência é gerada quando o valor é maior
cyclomatic = 10
cognitive = 15
nesting = 4
cbo = 14
lcom4 = 1
efferent_coupling = 20

[duplication]
min_tokens = 100        # pelo menos 20
min_lines = 10
ignore_literals = true  # 'a' e 'b' são equivalentes
ignore_local_names = true
include_tests = false

[severity]              # por regra: off, info, warning ou error
# loose-equality = "off"
# floating-promise = "error"
```

**Caminhos.** Todas as listas de caminhos aceitam `*`, `**`, `?` e `[abc]`:

- sem barra, o padrão vale em qualquer nível: `dist`, `*.gen.ts`;
- com barra, ele parte da raiz do projeto: `src/legado`, `/scripts`;
- casar com um diretório inclui tudo o que há dentro dele.

Escrever `ignore_dirs`, `ignore_files` ou `tests` substitui a lista padrão. Para só acrescentar, use `extra_ignore_dirs` e `extra_ignore_files`.

**Pontos de entrada.** O rsonar os deduz do package.json, dos nomes usuais e das convenções de frameworks. Se um arquivo executado de outra forma aparecer como módulo sem importadores, inclua-o em `entry_points`.

Uma chave ou regra que não existe é um erro, com código de saída 2, para que um engano de digitação não passe despercebido.

## Limitações conhecidas

- **Não há verificador de tipos.** Promises devolvidas por bibliotecas externas, recursão indireta e métodos de classe que ninguém chama não são detectados.
- **Só classes escritas com `class`** têm CBO e LCOM4. Protótipos e fábricas são medidos como funções.
- **Componentes `.vue`, `.svelte` e `.astro`** não são analisados. Só os imports deles são lidos, para que o que eles usam não pareça código morto.
- **Flow não é suportado.** Anotações de tipo do Flow são relatadas como erro de sintaxe.
- **Aliases de bundlers** não são lidos. Funcionam os `paths` do tsconfig.json, os `imports` do package.json e as convenções `@/` e `~/`. Um alias desconhecido parece um pacote externo, e o módulo de destino pode aparecer como suspeita de código morto.
- **Não há comentário para silenciar uma ocorrência.** Dá para desligar a regra em `[severity]` ou ignorar o arquivo.
- **Cópias modificadas** com comandos inseridos ou removidos no meio só são detectadas pelas partes iguais.
- **Só foi testado no Linux**, em WSL2. O código trata os caminhos do Windows, mas isso não foi verificado.

As escolhas de cada métrica estão em [docs/metricas.md](docs/metricas.md).

## Desempenho

Resultados de `cargo bench` em um AMD Ryzen 5 5600X (12 threads), no WSL2, com Rust 1.94.1. **Comando** é o tempo de `rsonar analyze` do início do processo ao relatório gravado, com todas as métricas.

| Projeto | Arquivos | Linhas | Descoberta | Por arquivo | Entre arquivos | Relatório | Comando |
|---|---:|---:|---:|---:|---:|---:|---:|
| sintético, 100 módulos | 101 | 7.374 | 2,2 ms | 2,0 ms | 5,9 ms | 1,8 ms | **18,5 ms** |
| sintético, 1.000 módulos | 1.001 | 73.749 | 3,7 ms | 14,2 ms | 10,2 ms | 7,6 ms | **57,5 ms** |
| sintético, 10.000 módulos | 10.001 | 737.499 | 15,6 ms | 149,6 ms | 46,5 ms | 125,5 ms | **495,6 ms** |
| ajv 8.20.0 | 106 | 9.862 | 3,0 ms | 3,2 ms | 5,1 ms | 1,1 ms | **20,7 ms** |
| @anthropic-ai/sdk 0.104.1 | 145 | 41.763 | 2,4 ms | 4,7 ms | 9,1 ms | 2,4 ms | **31,4 ms** |
| zod 4.4.3 | 286 | 68.345 | 2,4 ms | 9,9 ms | 10,4 ms | 4,8 ms | **46,6 ms** |
| eslint 10.4.1 | 388 | 98.322 | 4,1 ms | 8,6 ms | 7,5 ms | 4,7 ms | **40,6 ms** |
| npm 11.9.0 | 623 | 79.437 | 5,8 ms | 15,9 ms | 13,1 ms | 4,0 ms | **60,2 ms** |
| typescript 6.0.3 | 2 | 335.504 | 2,2 ms | 253,3 ms | 26,5 ms | 27,2 ms | **472,2 ms** |

- Cada valor é a mediana de 5 a 40 execuções, com os arquivos já no cache do sistema. As etapas são medidas em um processo aquecido, então somam menos que o comando. As linhas são físicas e incluem os testes.
- Os projetos sintéticos são gerados pelo próprio benchmark, sempre iguais. Os reais são o código-fonte publicado nos pacotes npm; no caso do typescript, os dois arquivos compilados, de 15 MB somados. Eles medem o pior caso, já que um arquivo não é dividido entre threads.
- A memória ficou entre 13 MB (ajv) e 34 MB (zod), e chegou a 230 MB no typescript.

Para repetir, com ou sem projetos seus:

```sh
cargo bench
RSONAR_PROJECTS=~/projetos/loja:~/projetos/api cargo bench
```

**No WSL, mantenha o projeto no disco do Linux.** Em `/mnt/c`, cada acesso a arquivo atravessa a fronteira com o Windows. O zod leva 0,33 s em vez de 0,05 s, e o npm, 0,90 s em vez de 0,06 s.

### Comparação com o SonarQube

**Não foi medida**, então este projeto não afirma ser mais rápido. Uma comparação justa exige o mesmo projeto e as mesmas exclusões nos dois lados. No SonarQube, o servidor deve estar iniciado, e o tempo conta do início do `sonar-scanner` até a tarefa de processamento terminar no servidor. Dos dois lados, vale a mediana de várias execuções, sem a primeira. E é preciso lembrar que o SonarQube faz mais trabalho: tem centenas de regras, usa tipos e guarda histórico.

## Desenvolvimento

```text
src/
  cli/           argumentos, andamento e resumo no terminal
  config/        .rsonar.toml e padrões de caminho
  project/       descoberta de arquivos e pontos de entrada
  parser/        parsing com o Oxc
  semantic/      o que os analisadores compartilham: símbolos, funções, classes, imports, fluxo
  analysis/      o pipeline e um módulo para cada métrica
  graph/         grafo de módulos e ciclos, com o petgraph
  report/        modelo de resultados, JSON e HTML
  diagnostics/   métricas, regras, severidades e posições
```

Cada arquivo é lido uma única vez, em paralelo. Com a AST em mãos rodam todos os analisadores selecionados, e só os resultados deles sobrevivem: a memória da AST é reaproveitada pelo arquivo seguinte. O que depende do projeto inteiro (grafo, ciclos, duplicação, exportações) parte desses resultados.

**Para acrescentar uma métrica**: um valor em `Metric`, um módulo em `analysis/` que receba o `FileContext`, uma chamada em `analysis/mod.rs` e um campo no modelo em `report/model.rs`. Para uma regra, uma linha em `diagnostics/rules.rs` e o código que a gera.

```sh
cargo test                                   # unitários, projetos de referência, CLI e documentação
cargo clippy --all-targets -- -D warnings
cargo bench                                  # as tabelas acima
cargo build --profile profiling              # release com símbolos, para perf ou samply
```

Os testes conferem também esta documentação: os exemplos de [docs/metricas.md](docs/metricas.md) têm os valores escritos lá, a configuração acima é igual à padrão e todas as opções e regras estão descritas. Em `tests/oracles` há scripts opcionais, em JavaScript, que comparam o rsonar com o ESLint e o TypeScript; [docs/metricas.md](docs/metricas.md#validação) explica como usá-los.
