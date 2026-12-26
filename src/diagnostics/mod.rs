//! Tipos comuns a todos os analisadores: métricas, severidade, regras, posições e ocorrências.

mod line_index;
mod rules;

pub use line_index::{LineIndex, Location};
pub use rules::{RULES, Rule, RuleId};

use std::fmt;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

/// Índice de um arquivo em [`crate::project::Project::files`].
pub type FileId = u32;

/// As dez métricas do rsonar, na ordem em que aparecem no relatório.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Metric {
    Cyclomatic,
    Cognitive,
    Cbo,
    Lcom,
    Duplication,
    CircularDependencies,
    Coupling,
    Nesting,
    DeadCode,
    Findings,
}

impl Metric {
    pub const ALL: [Metric; 10] = [
        Metric::Cyclomatic,
        Metric::Cognitive,
        Metric::Cbo,
        Metric::Lcom,
        Metric::Duplication,
        Metric::CircularDependencies,
        Metric::Coupling,
        Metric::Nesting,
        Metric::DeadCode,
        Metric::Findings,
    ];

    /// Identificador usado na linha de comando e no JSON.
    pub fn id(self) -> &'static str {
        match self {
            Metric::Cyclomatic => "cyclomatic",
            Metric::Cognitive => "cognitive",
            Metric::Cbo => "cbo",
            Metric::Lcom => "lcom",
            Metric::Duplication => "duplication",
            Metric::CircularDependencies => "circular-dependencies",
            Metric::Coupling => "coupling",
            Metric::Nesting => "nesting",
            Metric::DeadCode => "dead-code",
            Metric::Findings => "findings",
        }
    }

    /// Nome exibido ao usuário.
    pub fn label(self) -> &'static str {
        match self {
            Metric::Cyclomatic => "Complexidade ciclomática",
            Metric::Cognitive => "Complexidade cognitiva",
            Metric::Cbo => "CBO",
            Metric::Lcom => "LCOM4",
            Metric::Duplication => "Duplicação",
            Metric::CircularDependencies => "Dependências circulares",
            Metric::Coupling => "Acoplamento Ca/Ce",
            Metric::Nesting => "Profundidade de aninhamento",
            Metric::DeadCode => "Código morto",
            Metric::Findings => "Findings",
        }
    }
}

/// Conjunto de métricas selecionadas para uma execução.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetricSet(u16);

impl MetricSet {
    pub fn all() -> Self {
        Metric::ALL.into_iter().collect()
    }

    pub fn contains(self, metric: Metric) -> bool {
        self.0 & (1 << metric as u16) != 0
    }

    pub fn contains_any(self, metrics: &[Metric]) -> bool {
        metrics.iter().any(|&metric| self.contains(metric))
    }

    pub fn iter(self) -> impl Iterator<Item = Metric> {
        Metric::ALL.into_iter().filter(move |&metric| self.contains(metric))
    }
}

impl FromIterator<Metric> for MetricSet {
    fn from_iter<I: IntoIterator<Item = Metric>>(iter: I) -> Self {
        MetricSet(iter.into_iter().fold(0, |bits, metric| bits | (1 << metric as u16)))
    }
}

/// Severidade de uma ocorrência, da menor para a maior.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        })
    }
}

/// O quanto a análise estática garante o que afirma.
///
/// `Suspect` marca o que depende de algo que o rsonar não enxerga: uso dinâmico, convenção de
/// framework, consumidores fora do projeto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    Certain,
    Suspect,
}

/// Outro ponto do projeto envolvido na mesma ocorrência.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Related {
    pub file: FileId,
    pub line: u32,
    pub end_line: u32,
}

/// Um problema encontrado, ainda sem severidade: ela depende da configuração e é resolvida no fim
/// do pipeline.
#[derive(Debug, Clone)]
pub struct Issue {
    pub rule: RuleId,
    pub file: FileId,
    pub location: Location,
    pub message: String,
    pub suggestion: Option<String>,
    pub confidence: Confidence,
    pub related: Vec<Related>,
}

impl Issue {
    pub fn new(rule: RuleId, file: FileId, location: Location, message: impl Into<String>) -> Self {
        Self {
            rule,
            file,
            location,
            message: message.into(),
            suggestion: None,
            confidence: Confidence::Certain,
            related: Vec::new(),
        }
    }

    pub fn suggest(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }

    pub fn confidence(mut self, confidence: Confidence) -> Self {
        self.confidence = confidence;
        self
    }

    pub fn related(mut self, related: Vec<Related>) -> Self {
        self.related = related;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_set_keeps_only_what_was_selected() {
        let set: MetricSet = [Metric::Duplication, Metric::Cbo].into_iter().collect();
        assert!(set.contains(Metric::Cbo));
        assert!(!set.contains(Metric::Lcom));
        assert!(set.contains_any(&[Metric::Lcom, Metric::Duplication]));
        // A iteração segue a ordem do relatório, não a de inserção.
        assert_eq!(set.iter().collect::<Vec<_>>(), [Metric::Cbo, Metric::Duplication]);
        assert_eq!(MetricSet::all().iter().count(), 10);
    }

    #[test]
    fn severity_is_ordered() {
        assert!(Severity::Info < Severity::Warning);
        assert!(Severity::Warning < Severity::Error);
    }
}
