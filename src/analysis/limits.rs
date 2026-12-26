//! Ocorrências geradas quando uma medida passa do limite configurado.
//!
//! Valem só para código de produção: em testes, funções longas e aninhadas são o normal.

use rustc_hash::FxHashSet;

use super::duplication::Block;
use super::{ClassMetrics, FunctionMetrics};
use crate::config::Limits;
use crate::diagnostics::{FileId, Issue, Location, Related, RuleId};
use crate::graph::{CycleGroup, ModuleGraph};
use crate::project::Project;

pub fn functions(file: FileId, functions: &[FunctionMetrics], limits: &Limits) -> Vec<Issue> {
    let mut issues = Vec::new();
    for function in functions {
        let name = &function.name;
        if let Some(value) = function.cyclomatic.filter(|&value| value > limits.cyclomatic) {
            let limit = limits.cyclomatic;
            issues.push(
                Issue::new(
                    RuleId::HighCyclomaticComplexity,
                    file,
                    function.location,
                    format!("`{name}` tem complexidade ciclomática {value} (limite {limit})."),
                )
                .suggest("Divida a função, ou troque cadeias de condições por uma tabela."),
            );
        }
        if let Some(value) = function.cognitive.filter(|&value| value > limits.cognitive) {
            let limit = limits.cognitive;
            issues.push(
                Issue::new(
                    RuleId::HighCognitiveComplexity,
                    file,
                    function.location,
                    format!("`{name}` tem complexidade cognitiva {value} (limite {limit})."),
                )
                .suggest("Use retornos antecipados e extraia os blocos aninhados para funções."),
            );
        }
    }
    issues.extend(nesting(file, functions, limits.nesting));
    issues
}

/// Uma função e as que a contêm chegam ao mesmo ponto mais profundo. Só a mais interna é acusada.
fn nesting(file: FileId, functions: &[FunctionMetrics], limit: u32) -> Vec<Issue> {
    let mut reported = FxHashSet::default();
    let mut issues: Vec<Issue> = functions
        .iter()
        .rev()
        .filter_map(|function| {
            let nesting = function.nesting.filter(|nesting| nesting.depth > limit)?;
            let deepest = (nesting.deepest.line, nesting.deepest.column);
            reported.insert(deepest).then(|| {
                Issue::new(
                    RuleId::DeepNesting,
                    file,
                    nesting.deepest,
                    format!(
                        "`{}` chega a {} níveis de aninhamento neste ponto (limite {limit}).",
                        function.name, nesting.depth
                    ),
                )
                .suggest("Inverta condições para sair cedo, ou extraia o bloco interno.")
            })
        })
        .collect();
    issues.reverse();
    issues
}

pub fn classes(file: FileId, classes: &[ClassMetrics], limits: &Limits) -> Vec<Issue> {
    let mut issues = Vec::new();
    for class in classes {
        let name = &class.name;
        if let Some(dependencies) = &class.dependencies
            && dependencies.len() as u32 > limits.cbo
        {
            let (count, limit) = (dependencies.len(), limits.cbo);
            issues.push(
                Issue::new(
                    RuleId::HighClassCoupling,
                    file,
                    class.location,
                    format!(
                        "`{name}` depende de {count} classes e módulos (limite {limit}): {}.",
                        dependencies.join(", ")
                    ),
                )
                .suggest("Separe responsabilidades ou agrupe dependências que andam juntas."),
            );
        }
        if let Some(cohesion) = &class.cohesion
            && cohesion.lcom4() > limits.lcom4
        {
            let groups: Vec<_> =
                cohesion.groups.iter().map(|group| format!("{{{}}}", group.join(", "))).collect();
            issues.push(
                Issue::new(
                    RuleId::LowCohesion,
                    file,
                    class.location,
                    format!(
                        "Os métodos de `{name}` formam {} grupos sem relação entre si: {}.",
                        cohesion.lcom4(),
                        groups.join(" ")
                    ),
                )
                .suggest(
                    "Considere uma classe para cada grupo, ou funções para os que não usam estado.",
                ),
            );
        }
    }
    issues
}

pub fn efferent_coupling(project: &Project, graph: &ModuleGraph, limit: u32) -> Vec<Issue> {
    (0..project.files.len() as FileId)
        .filter_map(|file| {
            let count = graph.dependencies(file).len() as u32;
            (count > limit).then(|| {
                Issue::new(
                    RuleId::HighEfferentCoupling,
                    file,
                    Location::FILE,
                    format!("O módulo depende de {count} módulos do projeto (limite {limit})."),
                )
                .suggest("Divida o módulo ou introduza uma fachada para dependências relacionadas.")
            })
        })
        .collect()
}

pub fn cycles(project: &Project, graph: &ModuleGraph, groups: &[CycleGroup]) -> Vec<Issue> {
    groups
        .iter()
        .filter_map(|group| {
            let shortest = group.cycles.first()?;
            let first = *shortest.first()?;
            let next = *shortest.get(1).unwrap_or(&first);
            let line = graph.import_line(first, next).unwrap_or(1);
            let path: Vec<_> = shortest
                .iter()
                .chain([&first])
                .map(|&module| project.file(module).relative.as_str())
                .collect();
            let path = path.join(" → ");
            let message = if group.modules.len() > shortest.len() {
                format!(
                    "{} módulos dependem uns dos outros. O menor ciclo é {path}.",
                    group.modules.len()
                )
            } else {
                format!("Os módulos formam um ciclo: {path}.")
            };
            let (rule, suggestion) = if group.is_type_only {
                (RuleId::TypeOnlyCycle, "Mova os tipos compartilhados para um módulo só deles.")
            } else {
                (
                    RuleId::CircularDependency,
                    "Mova o que é compartilhado para um terceiro módulo, ou inverta uma das dependências.",
                )
            };
            let related = group
                .modules
                .iter()
                .filter(|&&module| module != first)
                .map(|&file| Related { file, line: 1, end_line: 1 })
                .collect();
            let location = Location { line, column: 1, end_line: line, end_column: 1 };
            Some(Issue::new(rule, first, location, message).suggest(suggestion).related(related))
        })
        .collect()
}

pub fn duplicated_blocks(blocks: &[Block]) -> Vec<Issue> {
    blocks
        .iter()
        .filter_map(|block| {
            let (first, others) = block.occurrences.split_first()?;
            let location = Location {
                line: first.start_line,
                column: 1,
                end_line: first.end_line,
                end_column: 1,
            };
            let related = others
                .iter()
                .map(|it| Related { file: it.file, line: it.start_line, end_line: it.end_line })
                .collect();
            Some(
                Issue::new(
                    RuleId::DuplicatedCode,
                    first.file,
                    location,
                    format!(
                        "Bloco de {} linhas ({} tokens) repetido em {} lugares.",
                        block.lines,
                        block.tokens,
                        block.occurrences.len()
                    ),
                )
                .suggest("Extraia o trecho comum para uma função ou módulo compartilhado.")
                .related(related),
            )
        })
        .collect()
}
