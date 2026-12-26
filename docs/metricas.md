# Métricas: definições, variantes e validação

Este documento diz exatamente o que cada número do rsonar significa: a definição formal, o que conta, o que não conta e no que ele difere da referência original. As regras de código morto e de findings têm a própria lista em [regras.md](regras.md).

Os exemplos marcados com `// =>` são executados por `cargo test`. Se uma mudança no código alterar um valor, o teste falha até que este texto seja corrigido.

- [Convenções](#convenções)
- [Complexidade ciclomática](#complexidade-ciclomática)
- [Complexidade cognitiva](#complexidade-cognitiva)
- [CBO](#cbo)
- [LCOM4](#lcom4)
- [Duplicação](#duplicação)
- [Dependências circulares](#dependências-circulares)
- [Acoplamento Ca/Ce](#acoplamento-cace)
- [Profundidade de aninhamento](#profundidade-de-aninhamento)
- [Código morto](#código-morto)
- [Findings](#findings)
- [Validação](#validação)

## Convenções

**Função** é tudo o que tem parâmetros e corpo: declarações, expressões, arrow functions, métodos, construtores, getters e setters. Assinaturas sem corpo (sobrecargas, métodos abstratos, `declare`) não são medidas.

**Código solto do módulo.** O que está fora de qualquer função é medido como uma função chamada `(módulo)`. Ela só aparece, e só entra nas médias, quando tem alguma lógica.

**Módulo** é um arquivo analisado.

**Produção e testes.** Um arquivo é de teste quando casa com `project.tests`. Testes são analisados como os demais, com três diferenças:

- as médias, distribuições e percentuais do resumo consideram só a produção;
- limites de complexidade, aninhamento, CBO, LCOM4 e Ce não geram ocorrências em testes;
- a duplicação não olha para os testes, a menos que `duplication.include_tests` esteja ligado.

Se o projeto só tem testes, eles são tratados como o objeto da análise e entram no resumo.

**Limites.** Uma ocorrência é gerada quando o valor é *maior* que o limite.

## Complexidade ciclomática

> `V(f) = 1 + D(f)`, em que `D(f)` é o número de pontos de decisão no corpo de `f`.

É a definição de McCabe (1976) na variante estendida, em que cada operador lógico também é uma decisão, porque o curto-circuito cria um caminho de execução.

| Conta 1 | Não conta |
|---|---|
| `if` e `else if` | `else` |
| `for`, `for…in`, `for…of`, `while`, `do…while` | `break`, `continue`, `return` |
| cada `case` | `default` e o próprio `switch` |
| `catch` | `try` e `finally` |
| `?:` | |
| `&&`, `\|\|`, `??` | `?.` |
| `&&=`, `\|\|=`, `??=` | valores padrão de parâmetros e de desestruturação |

Uma função aninhada tem a própria medida e não aumenta a da função que a contém.

```js
function frete(pedido, cliente) {
  if (pedido.itens.length === 0) return 0; // ciclomática +1, cognitiva +1
  for (const item of pedido.itens) {       // ciclomática +1, cognitiva +1
    if (item.fragil && item.peso > 10) {   // ciclomática +2, cognitiva +3
      return 80;
    }
  }
  return cliente?.premium ? 0 : 25;        // ciclomática +1, cognitiva +1
}
// => frete: ciclomática 6, cognitiva 6, aninhamento 2
```

**Diferenças.** A regra `complexity` do ESLint conta também valores padrão e `?.`, que o rsonar deixa de fora por não serem desvios que alguém precise testar ou acompanhar. A [definição do SonarQube](https://docs.sonarsource.com/sonarqube-server/latest/user-guide/code-metrics/metrics-definition/) para JavaScript inclui `throw` e não lista `??`. Os valores das três ferramentas são próximos, mas não iguais.

## Complexidade cognitiva

> `C(f) = Σ (1 + n) + H + F`
>
> A soma percorre as estruturas de `f`, e `n` é o nível de aninhamento em que cada uma aparece. `H` é o número de incrementos híbridos e `F`, o de fundamentais.

A referência é o white paper [Cognitive Complexity](https://www.sonarsource.com/resources/cognitive-complexity/), de G. Ann Campbell (SonarSource).

| Incremento | Valor | O que o causa |
|---|---|---|
| Estrutural | `1 + n` | `if`, `?:`, `switch`, `for`, `for…in`, `for…of`, `while`, `do…while`, `catch` |
| Híbrido | `1` | `else if` e `else` |
| Fundamental | `1` | cada sequência de `&&` iguais ou de `\|\|` iguais |
| Fundamental | `1` | `break` e `continue` com rótulo |
| Fundamental | `1` | recursão direta, uma vez por função |

O aninhamento cresce dentro do corpo de cada estrutura da primeira linha e dentro dos ramos `else if` e `else`. `try`, `finally`, `?.` e `??` são gratuitos. Trocar de operador começa uma sequência nova: `a && b && c` soma 1, e `a && b || c` soma 2.

O que separa esta métrica da anterior é que ela pesa o que atrapalha a leitura. Estas duas funções têm a mesma complexidade ciclomática:

```js
function porExtenso(n) {
  switch (n) {                              // +1, qualquer que seja o número de casos
    case 1: return 'um';
    case 2: return 'dois';
    case 3: return 'três';
    default: return 'muitos';
  }
}

function somaDePrimos(max) {
  let total = 0;
  externo: for (let i = 2; i <= max; i++) { // +1
    for (let j = 2; j < i; j++) {           // +2
      if (i % j === 0) continue externo;    // +3, e +1 pelo rótulo
    }
    total += i;
  }
  return total;
}
// => porExtenso: ciclomática 4, cognitiva 1, aninhamento 1
// => somaDePrimos: ciclomática 4, cognitiva 7, aninhamento 3
```

### Diferenças em relação à especificação original

| Situação | White paper | rsonar | Por quê |
|---|---|---|---|
| Função aninhada | Soma no total da função externa, com um nível a mais, exceto quando a externa só contém declarações | Cada função é medida sozinha, a partir de zero | Em JavaScript, callbacks são a forma normal de escrever laços. Somá-los atribuiria ao componente ou ao módulo inteiro a complexidade de cada parte. |
| `{cond && <Elemento/>}` em JSX | Não trata | Não conta | É a forma idiomática de renderizar algo condicionalmente. |
| Recursão indireta (`a` chama `b`, que chama `a`) | Conta | Não detecta | Exigiria um grafo de chamadas, que não é confiável sem tipos. |

Recursão direta é a função chamar a si mesma pelo nome, pela variável que a guarda ou por `this.metodo()`, inclusive de dentro de um callback.

**E o SonarQube?** A implementação do SonarQube para JavaScript também se afastou do white paper. Na versão consultada em dezembro de 2026 ([regra S3776](https://github.com/SonarSource/SonarJS/blob/master/packages/analysis/src/jsts/rules/S3776/rule.ts)), sequências de `||` e recursão não somam nada. O rsonar segue o white paper nesses dois pontos, então pode dar valores maiores para a mesma função. As funções aninhadas também são pontuadas à parte lá, e o limite padrão, 15, é o mesmo.

## CBO

> `CBO(C) = |T(C)| + |M(C)|`
>
> - `T(C)`: classes e tipos distintos, diferentes de `C`, que `C` referencia.
> - `M(C)`: módulos dos quais `C` só usa funções e valores. Um módulo que já contribuiu com um tipo em `T(C)` não conta de novo.

*Coupling between objects*, de Chidamber e Kemerer (1994).

Entram em `T(C)` as classes e interfaces do próprio arquivo e os nomes importados que aparecem onde só cabe uma classe ou um tipo: `new X()`, `extends X`, `implements X`, `x instanceof X` ou uma anotação de tipo. `import` e `require` são equivalentes. Repetir uma referência não muda o valor.

Não contam os globais da linguagem e do ambiente (`Map`, `Promise`, `HTMLElement`), a própria classe e o que está em uma classe aninhada, que pertence a ela.

```ts
import { Repositorio } from './repositorio';
import { formatar, normalizar } from './texto';
import type { Pedido } from './tipos';

class Auditoria {
  registrar(texto: string) { console.log(texto); }
}

class Servico extends Auditoria {                      // T: Auditoria
  private pedidos = new Map<string, Pedido>();         // T: Pedido. Map é global
  constructor(private repositorio: Repositorio) {      // T: Repositorio
    super();
  }

  salvar(pedido: Pedido) {
    this.registrar(formatar(normalizar(pedido.id)));   // M: ./texto, uma vez
    this.pedidos.set(pedido.id, pedido);
    return this.repositorio.salvar(pedido);
  }
}
// => Auditoria: CBO 0, LCOM4 1
// => Servico: CBO 4, LCOM4 1
```

**Diferença.** A definição original conta o acoplamento nos dois sentidos: quem a classe usa e quem usa a classe. O rsonar conta só o primeiro. Saber quem usa uma classe exige inferir o tipo de cada expressão do projeto; o equivalente por módulo, que não depende de tipos, é o [Ca](#acoplamento-cace).

## LCOM4

> Seja `G = (V, E)` o grafo não direcionado em que `V` são os métodos e atributos de instância da classe e `E` liga
>
> - um método a cada atributo que ele acessa por `this`;
> - um método a cada método que ele menciona por `this`.
>
> `LCOM4` é o número de componentes conexos de `G` que contêm algum método.

É a variante de Hitz e Montazeri (1995), a única usada pelo rsonar. As outras (LCOM1, LCOM2, LCOM3 e LCOM5) têm escalas diferentes e não são comparáveis com ela.

O valor `1` é uma classe coesa. Um valor `n > 1` indica `n` grupos de métodos que não compartilham estado nem se chamam, ou seja, `n` classes possíveis. O relatório mostra quais métodos estão em cada grupo.

```js
class Relatorio {
  linhas = [];
  destinatarios = new Set();

  adicionar(linha) { this.linhas.push(linha); }
  total() { return this.linhas.length; }

  inscrever(email) { this.destinatarios.add(email); }
  enviar() { for (const email of this.destinatarios) this.notificar(email); }
  notificar(email) { console.log(email); }
}
// => Relatorio: LCOM4 2, CBO 0
```

Os grupos são `{adicionar, total}`, ligados por `linhas`, e `{inscrever, enviar, notificar}`, ligados por `destinatarios` e pela chamada.

Decisões que a definição deixa em aberto:

- **Construtor** fica de fora. Ele costuma inicializar tudo e ligaria qualquer par de atributos.
- **Membros estáticos** ficam de fora: não pertencem à instância.
- **Campos com função** (`salvar = () => {…}`) são métodos.
- **Getter e setter** de mesmo nome são um único vértice.
- **Membros herdados** contam como atributos quando acessados por `this`.
- **`this`** é seguido por arrow functions, por apelidos (`const self = this`) e por desestruturação (`const { a } = this`). Dentro de uma `function` comum ou de outra classe, ele é outro objeto.
- **Classes sem métodos de instância** não têm LCOM4.

Um método que não usa `this` forma um grupo só dele. Isso é intencional: ele poderia ser uma função.

## Duplicação

> Um **bloco duplicado** é uma sequência maximal de tokens normalizados que aparece em dois ou mais lugares, com pelo menos `min_tokens` tokens e `min_lines` linhas.
>
> `duplicação = linhas cobertas por algum bloco ÷ linhas dos arquivos comparados`

Maximal quer dizer que nenhum token pode ser acrescentado, de nenhum dos lados, sem que alguma ocorrência fique diferente das outras. As linhas são físicas, incluindo comentários e linhas em branco, e uma linha coberta por dois blocos conta uma vez.

**Normalização.** A comparação é feita sobre os tokens do parser, não sobre o texto:

| Diferença entre os trechos | São iguais? |
|---|---|
| Espaços, quebras de linha, comentários | Sim |
| `;`, vírgula final, `'a'` ou `"a"` | Sim |
| Valor de strings, números, templates e texto em JSX | Sim, a menos que `ignore_literals = false` |
| Nomes de variáveis locais e parâmetros | Sim, a menos que `ignore_local_names = false` |
| Nomes de propriedades, tipos, funções importadas e tudo o que está no escopo do módulo | Não |

Imports, reexportações e listas de `require` são pulados: são iguais entre arquivos por natureza.

**O que é descartado.** Cada repetição é recortada em fronteiras sintáticas, para que o bloco comece no início de um comando, membro ou propriedade e não feche nada que tenha sido aberto antes dele. Depois do recorte, ainda precisa ter `min_tokens` tokens. Um bloco também precisa ter variedade: pelo menos `min_tokens ÷ 2` sequências diferentes de 6 tokens. É isso que tira do relatório tabelas de dados e listas de constantes, que se repetem sem que nada tenha sido copiado.

Os padrões, 100 tokens em 10 linhas, são [os do SonarQube](https://docs.sonarsource.com/sonarqube-server/latest/user-guide/code-metrics/metrics-definition/) para JavaScript, assim como a fórmula do percentual. O SonarQube documenta que ignora só a indentação e o conteúdo das strings. O rsonar ignora também nomes locais, então tende a encontrar mais; para se aproximar dele, use `ignore_local_names = false`.

Não são encontradas cópias em que um comando foi inserido ou removido no meio, exceto pelas partes iguais que ainda sejam grandes o bastante.

## Dependências circulares

> `G = (V, E)`, em que `V` são os módulos do projeto e `(a, b) ∈ E` quando `a` depende de `b`.
>
> Um **ciclo** é um componente fortemente conectado de `G` com mais de um módulo, ou um módulo que importa a si mesmo.

Há três tipos de aresta, e o tipo decide se ela pode formar um ciclo:

| Tipo | Origem | Forma ciclo? |
|---|---|---|
| Execução | `import`, `export … from`, `import x = require()` e `require()` no nível superior | Sim |
| Tipo | `import type`, `export type … from`, `import('…')` em posição de tipo e, em TypeScript, imports usados só como tipo | Só na categoria à parte `type-only-cycle` |
| Sob demanda | `import()`, `require()` dentro de funções, `require.resolve()` e `import.meta.glob()` | Não: quebram o ciclo de carregamento |

Um ciclo de execução pode expor valores ainda não inicializados. Um ciclo só de tipos desaparece na compilação, e por isso é relatado apenas como informação.

Para cada componente o relatório lista os ciclos diretos (`a → b → a`) e, para cada aresta que não está em nenhum deles, o ciclo mais curto que passa por ela. O número total de ciclos de um grafo pode ser exponencial, então a lista para em 100 por componente.

**Resolução.** Valem as regras do Node.js e do TypeScript: caminhos relativos, extensões omitidas, `index`, `./a.js` que na verdade é `./a.ts`, `main` de um package.json, `paths` do tsconfig.json, `imports` e `exports` do package.json. Há ainda duas convenções: `@/x` e `~/x` apontam para `src/` ou para a raiz do pacote, e o nome de um pacote do próprio monorepo aponta para o código dele, mesmo sem uma instalação. O que não leva a um arquivo do projeto é externo e fica fora do grafo; `node_modules` nem é consultado.

Quando o caminho é montado em execução, como em `require(path.join(__dirname, 'rotas', nome))`, a dependência é de cada arquivo que ele pode alcançar: `./rotas/*`. Um caminho que não diz nem o diretório é ignorado.

## Acoplamento Ca/Ce

> `Ca(m) = |{x ∈ V : (x, m) ∈ E, x ≠ m}|`, o acoplamento aferente: quantos módulos dependem de `m`.
>
> `Ce(m) = |{x ∈ V : (m, x) ∈ E, x ≠ m}|`, o acoplamento eferente: de quantos módulos `m` depende.
>
> `I(m) = Ce ÷ (Ca + Ce)`, a instabilidade.

As definições são de Robert C. Martin, aplicadas a módulos em vez de pacotes. O grafo é o mesmo dos ciclos, com os três tipos de aresta: um import de tipo ou sob demanda também acopla. Importar o mesmo módulo várias vezes conta uma.

`I` perto de 0 é um módulo de que muitos dependem e que é caro mudar. Perto de 1, um módulo que depende de muitos e de que quase ninguém depende. Módulos isolados não têm instabilidade.

Os testes contam no `Ca` dos módulos que importam. O limite `efferent_coupling` se aplica só a `Ce`; um `Ca` alto não é, por si só, um problema.

## Profundidade de aninhamento

> `ND(f)` é o maior número de estruturas abertas ao mesmo tempo em algum ponto do corpo de `f`.

| Soma um nível para o que está dentro | Não soma |
|---|---|
| `if`, incluindo o ramo `else` | `else if`, que fica no nível do `if` original |
| `for`, `for…in`, `for…of`, `while`, `do…while` | a condição de qualquer estrutura |
| `switch` | cada `case` |
| `try`: os blocos `try`, `catch` e `finally` ficam no mesmo nível | blocos `{ }` soltos, `?:` |
| função aninhada | |

**Funções aninhadas.** Uma função dentro de outra soma um nível para a externa e também recebe a própria medida, a partir de zero. O código solto do módulo não conta as funções declaradas nele.

```js
function carregar(ids) {
  return ids.map(id => {      // nível 1 de carregar
    if (!cache.has(id)) {     // nível 2 de carregar, nível 1 do callback
      cache.set(id, buscar(id));
    }
    return cache.get(id);
  });
}
// => carregar: ciclomática 1, cognitiva 0, aninhamento 2
// => callback de map: ciclomática 2, cognitiva 1, aninhamento 1
```

O relatório aponta a linha do ponto mais fundo, que é onde está o problema. Quando uma função e as que a contêm passam do limite por causa do mesmo ponto, só a mais interna é acusada.

## Código morto

Cada ocorrência é uma **afirmação** ou uma **suspeita**:

- **Afirmação**: a análise semântica enxerga todos os usos possíveis. Vale para imports, variáveis, funções, classes e tipos que não saem do arquivo, e para código depois de um desvio incondicional.
- **Suspeita**: quem usa o código pode estar fora do alcance da análise. Vale para exportações e módulos que ninguém no projeto importa, nomes globais de scripts sem módulos e qualquer variável de um arquivo que chame `eval`.

Uma suspeita aparece com severidade `info`, a menos que a regra tenha uma severidade configurada.

**Uso** é leitura do valor. Uma variável só escrita, ou uma função só chamada por ela mesma, não é usada.

**Não são acusados**: nomes que começam com `_`, parâmetros, a variável de `catch` e de laços, `using`, propriedades retiradas de um objeto por desestruturação (`const { senha, ...publico } = usuario`), classes com decorators, declarações `declare` e o `React` que o JSX clássico usa sem mencionar.

**Exportações.** O uso se propaga pelas reexportações: importar `a` de um arquivo que faz `export { a } from './b'` é usar o `a` de `./b`. Um módulo não é acusado, nem as exportações dele, quando:

- é um **ponto de entrada**: está em `main`, `module`, `browser`, `types`, `bin`, `exports`, `source` ou `scripts` de um package.json (caminhos compilados como `dist/cli.js` são associados a `src/cli.ts`), está em `project.entry_points`, ou é um `index`, `main`, `server`, `app` ou `cli` na raiz do pacote ou em `src/`;
- segue uma **convenção**: testes, arquivos ocultos, `*.config.*`, `*.setup.*`, `*.stories.*`, `*.worker.*`, `middleware`, os arquivos especiais do Next.js, do Remix e do SvelteKit e tudo o que está em `scripts`, `bin`, `examples`, `benchmarks`, `migrations`, `seeds`, `pages` ou `routes`;
- é carregado **dinamicamente**: por `import.meta.glob`, por `require.resolve`, ou por um `import()` ou `require()` cujo caminho só se conhece em parte, como `path.join(__dirname, 'comandos', nome)`;
- tem o caminho **mencionado** em uma string de outro arquivo;
- é importado por um arquivo `.vue`, `.svelte`, `.astro`, `.mdx` ou `.html`.

Sem nenhum ponto de entrada conhecido, módulos sem importadores não são acusados: qualquer um deles pode ser o principal.

## Findings

São 27 regras: 25 próprias e 2 compartilhadas com código morto. Cada uma acusa só o que dá para demonstrar no código; na dúvida, ela se cala. A lista completa, com o que cada regra deixa passar de propósito, está em [regras.md](regras.md).

## Validação

Uma métrica que só produz números não está implementada. Cada uma foi conferida de até três formas.

**Exemplos de referência.** Os testes unitários incluem os exemplos do white paper de complexidade cognitiva com os valores publicados (`sumOfPrimes` 7, `getWords` 1, `myMethod` 9, `overriddenSymbolFrom` 19, `toRegexp` 20 e `addVersion`, 35 no original em Java e 33 aqui, porque JavaScript não tem o segundo `catch`) e o exemplo de LCOM4 da documentação do Project Metrics. Os projetos em `tests/fixtures` têm valores calculados à mão, anotados nos próprios arquivos.

**Força bruta.** A detecção de duplicação é comparada com uma busca exaustiva em centenas de sequências aleatórias.

**Oráculos.** As métricas foram reimplementadas em JavaScript sobre a AST do ESLint e o resolvedor do TypeScript, a partir das definições acima e sem reaproveitar nada do código em Rust. Os resultados foram comparados em cinco projetos:

| Projeto | Arquivos | Funções | Classes | Dependências |
|---|---:|---:|---:|---:|
| ajv 8.20.0 | 106 | 898 | 40 | 495 |
| zod 4.4.3 | 286 | 6.115 | 63 | 602 |
| @anthropic-ai/sdk 0.104.1 | 145 | 894 | 74 | 619 |
| eslint 10.4.1 | 388 | 4.120 | 73 | 651 |
| npm 11.9.0 | 623 | 5.155 | 212 | 1.522 |
| **Total** | **1.548** | **17.182** | **462** | **3.889** |

| Medida | Comparada com | Divergências |
|---|---|---:|
| Ciclomática | regra `complexity` do ESLint 10.4.1, sem valores padrão e `?.` | 0 |
| Cognitiva, aninhamento | reimplementação sobre a AST do ESLint | 0 |
| LCOM4, CBO | reimplementação sobre a AST e os escopos do ESLint | 0 |
| Dependências | resolvedor do TypeScript 6.0.3 | 0 |
| Ciclos de execução e de tipos | alcance mútuo no grafo que o TypeScript emite | 0 |

O rsonar encontra 874 dependências que o TypeScript não resolve. São pacotes do próprio projeto importados pelo nome e `require` com partes dinâmicas, e não contam como divergência.

Oráculos protegem contra erros de implementação, não contra uma definição mal escolhida, já que partem da mesma definição. É para isso que servem os exemplos de referência.

Para repetir a comparação é preciso ter o Node.js. Os oráculos não têm dependências próprias: recebem o caminho de um `node_modules` com `eslint`, `@typescript-eslint/parser` e `typescript`.

```sh
rsonar analyze projeto --format json --output /tmp/rsonar --fail-on never
node tests/oracles/functions.js ./node_modules projeto /tmp/rsonar/rsonar-report.json
node tests/oracles/classes.js   ./node_modules projeto /tmp/rsonar/rsonar-report.json
node tests/oracles/graph.js     ./node_modules projeto /tmp/rsonar/rsonar-report.json
```

**Findings e código morto** não têm um oráculo, porque a escolha do que acusar é parte da definição. As ocorrências nesses cinco projetos foram revisadas à mão, e os falsos positivos encontrados foram corrigidos e viraram testes. Entre os achados há defeitos reais, como uma comparação repetida em `space-unary-ops.js`, do ESLint, e um `a <= b ?? -1` em `log.js`, do node-gyp, em que o `??` nunca tem efeito.
