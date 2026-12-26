# Regras

Cada ocorrência do relatório pertence a uma destas regras. O identificador é o que se usa em `[severity]`, no `.rsonar.toml`, para mudar a severidade ou desligar a regra:

```toml
[severity]
loose-equality = "off"
floating-promise = "error"
```

A severidade das tabelas é a padrão. Ocorrências marcadas como **suspeita**, em que a análise não tem como dar certeza, aparecem sempre como `info`, a menos que a regra tenha uma severidade configurada.

## Limites das métricas

Geradas quando uma medida passa do limite em `[limits]`. Valem só para código de produção. As definições estão em [metricas.md](metricas.md).

| Regra | Severidade | O que acusa |
|---|---|---|
| `high-cyclomatic-complexity` | warning | A função tem mais caminhos de execução independentes do que o limite configurado. |
| `high-cognitive-complexity` | warning | O fluxo da função é difícil de acompanhar: há muitas quebras de fluxo ou aninhamento. |
| `deep-nesting` | warning | Estruturas de controle e funções estão aninhadas além do limite configurado. |
| `high-class-coupling` | warning | A classe depende de mais classes e módulos do que o limite configurado (CBO). |
| `low-cohesion` | info | Os métodos formam grupos que não compartilham estado nem se chamam (LCOM4 acima do limite). |
| `high-efferent-coupling` | info | O módulo depende de mais módulos internos do que o limite configurado (Ce). |

## Estrutura do projeto

| Regra | Severidade | O que acusa |
|---|---|---|
| `circular-dependency` | warning | Módulos se importam em ciclo durante o carregamento, o que pode expor valores ainda não inicializados. |
| `type-only-cycle` | info | O ciclo só existe por causa de importações de tipo, que desaparecem na compilação. |
| `duplicated-code` | warning | O mesmo trecho, ignorando formatação, comentários, literais e nomes locais, aparece em mais de um lugar. |

## Código morto

| Regra | Severidade | O que acusa |
|---|---|---|
| `unused-import` | warning | O nome importado nunca é referenciado no arquivo. |
| `unused-variable` | warning | O valor da variável nunca é lido. |
| `unused-function` | warning | A função não é exportada nem referenciada fora do próprio corpo. |
| `unused-class` | warning | A classe não é exportada nem referenciada fora do próprio corpo. |
| `unused-type` | warning | A interface, o alias ou o enum não é exportado nem referenciado. |
| `unreachable-code` | warning | O trecho vem depois de um return, throw, break ou continue incondicional. |
| `unused-export` | info | Nenhum módulo do projeto importa este nome. |
| `unused-module` | info | Nenhum módulo do projeto importa o arquivo e ele não parece ser um ponto de entrada. |

`unused-export` e `unused-module` são sempre suspeitas. O que nenhuma delas acusa está em [metricas.md](metricas.md#código-morto). `unreachable-code` ignora declarações de função, que são içadas, tipos, e o `break` depois de um `return` em um `case`.

`unused-variable` e `unreachable-code` são também findings: contam nas duas métricas, mas cada ocorrência aparece uma vez.

## Condições e comparações

| Regra | Severidade | O que acusa |
|---|---|---|
| `constant-condition` | warning | O resultado da condição é sempre o mesmo. |
| `contradictory-comparison` | error | A combinação de comparações sobre o mesmo valor é sempre verdadeira ou sempre falsa. |
| `identical-operands` | error | Os dois lados do operador são a mesma expressão. |
| `invalid-typeof` | error | O valor comparado nunca é produzido por typeof. |
| `nan-comparison` | error | NaN é diferente de tudo, inclusive de si mesmo. |
| `new-object-comparison` | error | Objetos são comparados por referência, então um literal novo nunca é igual a outro valor. |
| `loose-equality` | info | == e != convertem os operandos antes de comparar. |
| `comparison-as-statement` | error | O resultado da comparação é descartado; provavelmente era uma atribuição. |
| `unsafe-negation` | error | A negação se aplica só ao lado esquerdo de in ou instanceof. |
| `assignment-in-condition` | warning | A condição atribui um valor em vez de comparar. |
| `promise-in-condition` | error | Uma Promise é sempre verdadeira; faltou await. |

O que elas deixam passar de propósito:

- `constant-condition` não avalia variáveis, nem mesmo constantes: `if (DEPURAR)` é uma chave deliberada. `while (true)`, `for (;;)` e `do … while (false)` são idiomas. Ela também acusa `a === 'x' || 'y'` e `a < b ?? c`, em que falta repetir a comparação ou pôr parênteses.
- `identical-operands` aceita `x !== x`, o teste clássico de NaN, e ignora expressões que podem mudar entre uma avaliação e outra, como chamadas.
- `loose-equality` aceita `== null`, comparações com `typeof` e entre dois literais.
- `assignment-in-condition` aceita parênteses duplos: `if ((m = re.exec(s)))`.

## Padrões propensos a erros

| Regra | Severidade | O que acusa |
|---|---|---|
| `duplicate-condition` | error | Um ramo anterior já trata a mesma condição, então este nunca executa. |
| `duplicate-key` | error | A segunda definição substitui a primeira em silêncio. |
| `identical-branches` | warning | Todos os ramos fazem a mesma coisa, então a condição é inútil. |
| `switch-fallthrough` | warning | O case termina sem break, return ou throw e continua no seguinte. |
| `missing-callback-return` | warning | O método usa o valor devolvido pelo callback, mas o callback nunca devolve nada. |
| `loop-runs-once` | warning | O corpo do laço sempre sai antes da segunda iteração. |
| `const-reassignment` | error | Escrever em const ou em um import lança TypeError em tempo de execução. |
| `unsafe-finally` | error | Um desvio dentro de finally descarta o retorno ou a exceção do bloco try. |
| `empty-catch` | warning | O bloco catch está vazio e não explica por quê. |

O que elas deixam passar de propósito:

- `duplicate-key` olha objetos, membros de classe e atributos JSX. Aceita redefinir uma chave depois de um spread, pares de getter e setter e sobrecargas do TypeScript.
- `identical-branches` só acusa um `if` quando há `else` e todos os ramos são iguais. Dois ramos iguais entre vários podem ser uma tabela de casos escrita por extenso.
- `switch-fallthrough` aceita `case` vazios e um comentário como `// falls through` ou `// sem break`.
- `loop-runs-once` aceita `while (true)` e `for (;;)` que terminam em `break` ou `return`.
- `empty-catch` aceita um comentário dentro do bloco e nomes como `_` ou `ignorado` para o erro.

## Promises

| Regra | Severidade | O que acusa |
|---|---|---|
| `floating-promise` | warning | O resultado e uma eventual rejeição da Promise são ignorados. |
| `async-promise-executor` | error | Erros lançados em um executor async não rejeitam a Promise. |

Sem um verificador de tipos, só há certeza de que uma chamada devolve uma Promise quando a declaração da função está à vista: no mesmo arquivo, como método da mesma classe, ou em outro módulo do projeto, seguindo reexportações. Também são reconhecidos `fetch`, `new Promise`, `Promise.all`, `Promise.race`, `Promise.any`, `Promise.reject` e cadeias de `.then()`. Chamadas a bibliotecas externas não são.

`floating-promise` aceita `await`, `void`, `.catch(…)`, um segundo argumento em `.then(…)` e funções async que tratam os próprios erros com `try`.

## Operações perigosas

| Regra | Severidade | O que acusa |
|---|---|---|
| `dangerous-eval` | warning | Texto é executado como código, o que abre espaço para injeção. |
| `unsafe-html` | warning | Conteúdo dinâmico inserido como HTML pode permitir XSS. |
| `shell-injection` | warning | Valores interpolados em um comando de shell podem executar comandos arbitrários. |

- `dangerous-eval` cobre `eval`, `Function`, `new Function` e `setTimeout` ou `setInterval` com texto.
- `unsafe-html` cobre `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `document.write` e `dangerouslySetInnerHTML`. HTML fixo é aceito, assim como o que passa por uma função com `sanitize`, `purify` ou `escape` no nome.
- `shell-injection` cobre `exec` e `execSync` de `child_process` com um comando montado por interpolação ou concatenação.
