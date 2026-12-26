//! Catálogo de regras: a única fonte de identificadores, severidades padrão e descrições.

use serde::Serialize;

use super::{Metric, Severity};

/// Descrição de uma regra, como aparece no relatório.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// Métricas a que a regra pertence. Variáveis não usadas e código inacessível contam tanto como
    /// código morto quanto como findings, mas são verificados e relatados uma única vez.
    pub metrics: &'static [Metric],
    #[serde(rename = "defaultSeverity")]
    pub severity: Severity,
}

macro_rules! rules {
    ($($variant:ident = $id:literal, $severity:ident, [$($metric:ident),+], $title:literal, $description:literal;)+) => {
        /// Identificador de uma regra, usado como índice em [`RULES`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum RuleId { $($variant),+ }

        /// Todas as regras, na ordem de [`RuleId`].
        pub static RULES: &[Rule] = &[$(
            Rule {
                id: $id,
                title: $title,
                description: $description,
                metrics: &[$(Metric::$metric),+],
                severity: Severity::$severity,
            }
        ),+];
    };
}

rules! {
    // Limites das métricas estruturais.
    HighCyclomaticComplexity = "high-cyclomatic-complexity", Warning, [Cyclomatic],
        "Complexidade ciclomática alta",
        "A função tem mais caminhos de execução independentes do que o limite configurado.";
    HighCognitiveComplexity = "high-cognitive-complexity", Warning, [Cognitive],
        "Complexidade cognitiva alta",
        "O fluxo da função é difícil de acompanhar: há muitas quebras de fluxo ou aninhamento.";
    DeepNesting = "deep-nesting", Warning, [Nesting],
        "Aninhamento profundo",
        "Estruturas de controle e funções estão aninhadas além do limite configurado.";
    HighClassCoupling = "high-class-coupling", Warning, [Cbo],
        "Classe muito acoplada",
        "A classe depende de mais classes e módulos do que o limite configurado (CBO).";
    LowCohesion = "low-cohesion", Info, [Lcom],
        "Classe pouco coesa",
        "Os métodos formam grupos que não compartilham estado nem se chamam (LCOM4 acima do limite).";
    HighEfferentCoupling = "high-efferent-coupling", Info, [Coupling],
        "Módulo com dependências demais",
        "O módulo depende de mais módulos internos do que o limite configurado (Ce).";
    CircularDependency = "circular-dependency", Warning, [CircularDependencies],
        "Dependência circular",
        "Módulos se importam em ciclo durante o carregamento, o que pode expor valores ainda não inicializados.";
    TypeOnlyCycle = "type-only-cycle", Info, [CircularDependencies],
        "Ciclo apenas de tipos",
        "O ciclo só existe por causa de importações de tipo, que desaparecem na compilação.";
    DuplicatedCode = "duplicated-code", Warning, [Duplication],
        "Código duplicado",
        "O mesmo trecho, ignorando formatação, comentários, literais e nomes locais, aparece em mais de um lugar.";

    // Código morto.
    UnusedImport = "unused-import", Warning, [DeadCode],
        "Import não utilizado",
        "O nome importado nunca é referenciado no arquivo.";
    UnusedVariable = "unused-variable", Warning, [DeadCode, Findings],
        "Variável não utilizada",
        "O valor da variável nunca é lido.";
    UnusedFunction = "unused-function", Warning, [DeadCode],
        "Função não referenciada",
        "A função não é exportada nem referenciada fora do próprio corpo.";
    UnusedClass = "unused-class", Warning, [DeadCode],
        "Classe não utilizada",
        "A classe não é exportada nem referenciada fora do próprio corpo.";
    UnusedType = "unused-type", Warning, [DeadCode],
        "Tipo não utilizado",
        "A interface, o alias ou o enum não é exportado nem referenciado.";
    UnreachableCode = "unreachable-code", Warning, [DeadCode, Findings],
        "Código inacessível",
        "O trecho vem depois de um return, throw, break ou continue incondicional.";
    UnusedExport = "unused-export", Info, [DeadCode],
        "Exportação sem uso no projeto",
        "Nenhum módulo do projeto importa este nome.";
    UnusedModule = "unused-module", Info, [DeadCode],
        "Módulo sem importadores",
        "Nenhum módulo do projeto importa o arquivo e ele não parece ser um ponto de entrada.";

    // Condições e comparações.
    ConstantCondition = "constant-condition", Warning, [Findings],
        "Condição constante",
        "O resultado da condição é sempre o mesmo.";
    ContradictoryComparison = "contradictory-comparison", Error, [Findings],
        "Comparações contraditórias",
        "A combinação de comparações sobre o mesmo valor é sempre verdadeira ou sempre falsa.";
    IdenticalOperands = "identical-operands", Error, [Findings],
        "Operandos idênticos",
        "Os dois lados do operador são a mesma expressão.";
    InvalidTypeof = "invalid-typeof", Error, [Findings],
        "Comparação de typeof inválida",
        "O valor comparado nunca é produzido por typeof.";
    NanComparison = "nan-comparison", Error, [Findings],
        "Comparação com NaN",
        "NaN é diferente de tudo, inclusive de si mesmo.";
    NewObjectComparison = "new-object-comparison", Error, [Findings],
        "Comparação com objeto recém-criado",
        "Objetos são comparados por referência, então um literal novo nunca é igual a outro valor.";
    LooseEquality = "loose-equality", Info, [Findings],
        "Igualdade com coerção de tipos",
        "== e != convertem os operandos antes de comparar.";
    ComparisonAsStatement = "comparison-as-statement", Error, [Findings],
        "Comparação sem efeito",
        "O resultado da comparação é descartado; provavelmente era uma atribuição.";
    UnsafeNegation = "unsafe-negation", Error, [Findings],
        "Negação aplicada ao operando errado",
        "A negação se aplica só ao lado esquerdo de in ou instanceof.";
    AssignmentInCondition = "assignment-in-condition", Warning, [Findings],
        "Atribuição dentro de condição",
        "A condição atribui um valor em vez de comparar.";
    PromiseInCondition = "promise-in-condition", Error, [Findings],
        "Promise usada como condição",
        "Uma Promise é sempre verdadeira; faltou await.";

    // Padrões propensos a erros.
    DuplicateCondition = "duplicate-condition", Error, [Findings],
        "Condição repetida",
        "Um ramo anterior já trata a mesma condição, então este nunca executa.";
    DuplicateKey = "duplicate-key", Error, [Findings],
        "Chave duplicada",
        "A segunda definição substitui a primeira em silêncio.";
    IdenticalBranches = "identical-branches", Warning, [Findings],
        "Ramos idênticos",
        "Todos os ramos fazem a mesma coisa, então a condição é inútil.";
    SwitchFallthrough = "switch-fallthrough", Warning, [Findings],
        "Queda para o próximo case",
        "O case termina sem break, return ou throw e continua no seguinte.";
    MissingCallbackReturn = "missing-callback-return", Warning, [Findings],
        "Callback sem retorno",
        "O método usa o valor devolvido pelo callback, mas o callback nunca devolve nada.";
    LoopRunsOnce = "loop-runs-once", Warning, [Findings],
        "Laço que executa no máximo uma vez",
        "O corpo do laço sempre sai antes da segunda iteração.";
    ConstReassignment = "const-reassignment", Error, [Findings],
        "Reatribuição de constante",
        "Escrever em const ou em um import lança TypeError em tempo de execução.";
    UnsafeFinally = "unsafe-finally", Error, [Findings],
        "Desvio de fluxo em finally",
        "Um desvio dentro de finally descarta o retorno ou a exceção do bloco try.";
    EmptyCatch = "empty-catch", Warning, [Findings],
        "Erro ignorado em silêncio",
        "O bloco catch está vazio e não explica por quê.";

    // Promises.
    FloatingPromise = "floating-promise", Warning, [Findings],
        "Promise não tratada",
        "O resultado e uma eventual rejeição da Promise são ignorados.";
    AsyncPromiseExecutor = "async-promise-executor", Error, [Findings],
        "Executor de Promise assíncrono",
        "Erros lançados em um executor async não rejeitam a Promise.";

    // Operações perigosas.
    DangerousEval = "dangerous-eval", Warning, [Findings],
        "Execução dinâmica de código",
        "Texto é executado como código, o que abre espaço para injeção.";
    UnsafeHtml = "unsafe-html", Warning, [Findings],
        "HTML inserido sem sanitização",
        "Conteúdo dinâmico inserido como HTML pode permitir XSS.";
    ShellInjection = "shell-injection", Warning, [Findings],
        "Comando de shell montado com dados dinâmicos",
        "Valores interpolados em um comando de shell podem executar comandos arbitrários.";
}

impl RuleId {
    pub fn rule(self) -> &'static Rule {
        &RULES[self as usize]
    }

    pub fn id(self) -> &'static str {
        self.rule().id
    }
}

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashSet;

    use super::*;

    #[test]
    fn table_follows_the_enum_and_ids_are_unique() {
        assert_eq!(RuleId::HighCyclomaticComplexity.id(), "high-cyclomatic-complexity");
        assert_eq!(RuleId::ShellInjection.id(), "shell-injection");
        assert_eq!(RuleId::ShellInjection as usize, RULES.len() - 1);

        let ids: FxHashSet<_> = RULES.iter().map(|rule| rule.id).collect();
        assert_eq!(ids.len(), RULES.len());
    }

    #[test]
    fn every_metric_has_at_least_one_rule() {
        for metric in Metric::ALL {
            assert!(
                RULES.iter().any(|rule| rule.metrics.contains(&metric)),
                "{metric:?} sem regra"
            );
        }
    }
}
