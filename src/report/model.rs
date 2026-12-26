//! Modelo de resultados: o que o JSON expõe e o que o HTML exibe.
//!
//! Caminhos são sempre relativos à raiz do projeto. O caminho absoluto fica de fora de propósito,
//! para que o relatório possa ser compartilhado sem revelar nada da máquina que o gerou.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustc_hash::FxHashSet;
use serde::Serialize;

use crate::analysis::{Analysis, ClassMetrics, FileAnalysis, FunctionMetrics};
use crate::config::Limits;
use crate::diagnostics::{Confidence, FileId, Metric, RULES, Rule, Severity};
use crate::project::{Project, Scope};
use crate::semantic::FunctionKind;

/// Muda quando um campo é removido, renomeado ou passa a significar outra coisa.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report<'a> {
    pub schema_version: u32,
    pub tool: Tool,
    pub project: &'a str,
    pub analysis: Run,
    pub limits: LimitsReport,
    pub summary: Summary<'a>,
    pub files: Vec<FileReport<'a>>,
    pub cycles: Vec<CycleReport<'a>>,
    pub duplicated_blocks: Vec<BlockReport<'a>>,
    pub issues: Vec<IssueReport<'a>>,
    pub parse_errors: Vec<ParseErrorReport<'a>>,
    pub rules: &'static [Rule],
}

#[derive(Debug, Serialize)]
pub struct Tool {
    pub name: &'static str,
    pub version: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    /// Início da análise, em ISO 8601 e UTC.
    pub date: String,
    pub duration_ms: f64,
    pub phases: Phases,
    pub metrics: Vec<&'static str>,
}

/// Duração de cada etapa, em milissegundos.
#[derive(Debug, Serialize)]
pub struct Phases {
    pub discovery: f64,
    pub files: f64,
    pub project: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitsReport {
    pub cyclomatic: u32,
    pub cognitive: u32,
    pub nesting: u32,
    pub cbo: u32,
    pub lcom4: u32,
    pub efferent_coupling: u32,
}

/// Os números do projeto. As medidas consideram só o código de produção; os testes entram na conta
/// de arquivos, nos ciclos e nas ocorrências.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary<'a> {
    pub files: usize,
    pub test_files: usize,
    pub files_with_parse_errors: usize,
    pub lines: u32,
    pub code_lines: u32,
    pub functions: usize,
    pub classes: usize,
    pub issues: SeverityCount,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cyclomatic: Option<Distribution<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cognitive: Option<Distribution<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nesting: Option<Distribution<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cbo: Option<Distribution<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lcom4: Option<Distribution<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duplication: Option<DuplicationSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub circular_dependencies: Option<CyclesSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coupling: Option<CouplingSummary<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dead_code: Option<DeadCodeSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub findings: Option<SeverityCount>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SeverityCount {
    pub error: usize,
    pub warning: usize,
    pub info: usize,
}

impl SeverityCount {
    fn add(&mut self, severity: Severity) {
        match severity {
            Severity::Error => self.error += 1,
            Severity::Warning => self.warning += 1,
            Severity::Info => self.info += 1,
        }
    }
}

/// Como uma medida se distribui pelas funções ou classes do projeto.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Distribution<'a> {
    pub count: usize,
    pub average: f64,
    pub max: u32,
    /// Onde está o maior valor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_at: Option<Place<'a>>,
    pub limit: u32,
    pub above_limit: usize,
    pub buckets: Vec<Bucket>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Place<'a> {
    pub file: &'a str,
    pub line: u32,
    pub name: &'a str,
}

/// Faixa de valores, com os dois extremos incluídos. A última faixa não tem fim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Bucket {
    pub from: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<u32>,
    pub count: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicationSummary {
    pub duplicated_lines: u32,
    /// Linhas dos arquivos comparados.
    pub total_lines: u32,
    pub percent: f64,
    pub blocks: usize,
    pub files: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CyclesSummary {
    /// Componentes fortemente conectados que existem em tempo de execução.
    pub groups: usize,
    /// Componentes que só existem por causa de importações de tipo.
    pub type_only_groups: usize,
    pub direct_cycles: usize,
    pub indirect_cycles: usize,
    pub modules: usize,
    pub largest_group: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CouplingSummary<'a> {
    pub modules: usize,
    pub dependencies: usize,
    /// Dependências por módulo, ou seja, o `Ce` médio.
    pub average: f64,
    pub max_afferent: Option<ModuleValue<'a>>,
    pub max_efferent: Option<ModuleValue<'a>>,
    /// Módulos com `Ce` acima do limite.
    pub above_limit: usize,
}

#[derive(Debug, Serialize)]
pub struct ModuleValue<'a> {
    pub file: &'a str,
    pub value: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeadCodeSummary {
    pub certain: usize,
    pub suspect: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReport<'a> {
    pub path: &'a str,
    pub scope: Scope,
    pub lines: u32,
    pub code_lines: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duplicated_lines: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cyclomatic: Option<Aggregate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cognitive: Option<Aggregate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nesting: Option<Aggregate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cbo: Option<Aggregate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coupling: Option<CouplingReport<'a>>,
    pub functions: Vec<FunctionReport<'a>>,
    pub classes: Vec<ClassReport<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Aggregate {
    pub average: f64,
    pub max: u32,
}

#[derive(Debug, Serialize)]
pub struct CouplingReport<'a> {
    /// `Ca`: módulos que dependem deste.
    pub afferent: usize,
    /// `Ce`: módulos de que este depende.
    pub efferent: usize,
    /// `I = Ce / (Ca + Ce)`, ausente em módulos isolados.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instability: Option<f64>,
    pub dependencies: Vec<&'a str>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionReport<'a> {
    pub name: &'a str,
    pub kind: FunctionKind,
    pub line: u32,
    pub end_line: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cyclomatic: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cognitive: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nesting: Option<u32>,
    /// Linha da estrutura mais profunda.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deepest_line: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassReport<'a> {
    pub name: &'a str,
    pub line: u32,
    pub end_line: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cbo: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lcom4: Option<u32>,
    /// Métodos de cada componente do LCOM4.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method_groups: Option<&'a [Vec<String>]>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CycleReport<'a> {
    pub modules: Vec<&'a str>,
    /// Ciclos elementares, dos mais curtos para os mais longos. O último módulo de cada lista
    /// depende do primeiro.
    pub cycles: Vec<Vec<&'a str>>,
    #[serde(skip_serializing_if = "is_false")]
    pub truncated: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub type_only: bool,
}

#[derive(Debug, Serialize)]
pub struct BlockReport<'a> {
    pub tokens: u32,
    pub lines: u32,
    pub occurrences: Vec<Range<'a>>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Range<'a> {
    pub file: &'a str,
    pub line: u32,
    pub end_line: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueReport<'a> {
    pub rule: &'static str,
    pub severity: Severity,
    pub confidence: Confidence,
    pub file: &'a str,
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<Range<'a>>,
}

#[derive(Debug, Serialize)]
pub struct ParseErrorReport<'a> {
    pub file: &'a str,
    pub line: u32,
    pub column: u32,
    pub message: &'a str,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// Dados da execução que a análise em si não conhece.
#[derive(Debug, Clone, Copy)]
pub struct RunInfo {
    pub started_at: SystemTime,
    pub total: Duration,
    pub discovery: Duration,
}

impl<'a> Report<'a> {
    pub fn new(
        project: &'a Project,
        analysis: &'a Analysis,
        limits: &Limits,
        run: RunInfo,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            tool: Tool { name: env!("CARGO_PKG_NAME"), version: env!("CARGO_PKG_VERSION") },
            project: &project.name,
            analysis: Run {
                date: iso_date(run.started_at),
                duration_ms: milliseconds(run.total),
                phases: Phases {
                    discovery: milliseconds(run.discovery),
                    files: milliseconds(analysis.timings.files),
                    project: milliseconds(analysis.timings.project),
                },
                metrics: analysis.metrics.iter().map(Metric::id).collect(),
            },
            limits: LimitsReport {
                cyclomatic: limits.cyclomatic,
                cognitive: limits.cognitive,
                nesting: limits.nesting,
                cbo: limits.cbo,
                lcom4: limits.lcom4,
                efferent_coupling: limits.efferent_coupling,
            },
            summary: Builder { project, analysis }.summary(limits),
            files: Builder { project, analysis }.files(),
            cycles: Builder { project, analysis }.cycles(),
            duplicated_blocks: Builder { project, analysis }.blocks(),
            issues: Builder { project, analysis }.issues(),
            parse_errors: Builder { project, analysis }.parse_errors(),
            rules: RULES,
        }
    }
}

#[derive(Clone, Copy)]
struct Builder<'a> {
    project: &'a Project,
    analysis: &'a Analysis,
}

/// Um arquivo: identificador, caminho, escopo e análise.
type Entry<'a> = (FileId, &'a str, Scope, &'a FileAnalysis);

impl<'a> Builder<'a> {
    fn path(self, file: FileId) -> &'a str {
        &self.project.file(file).relative
    }

    /// Arquivos com o caminho e a análise de cada um.
    fn each(self) -> impl Iterator<Item = Entry<'a>> {
        self.project.files.iter().zip(&self.analysis.files).enumerate().map(
            |(id, (file, analysis))| (id as FileId, file.relative.as_str(), file.scope, analysis),
        )
    }

    fn summary(self, limits: &Limits) -> Summary<'a> {
        // Em um diretório só de testes, eles são o objeto da análise.
        let has_production = self.each().any(|(_, _, scope, _)| scope == Scope::Production);
        let counted = move |scope: Scope| scope == Scope::Production || !has_production;
        let measured: Vec<Entry> = self.each().filter(|(_, _, scope, _)| counted(*scope)).collect();

        let wants = |metric| self.analysis.metrics.contains(metric);
        let functions = |value: fn(&FunctionMetrics) -> Option<u32>| {
            measured.iter().flat_map(move |&(_, path, _, file)| {
                file.functions.iter().filter_map(move |function| {
                    let line = function.location.line;
                    Some((value(function)?, Place { file: path, line, name: &function.name }))
                })
            })
        };
        let classes = |value: fn(&ClassMetrics) -> Option<u32>| {
            measured.iter().flat_map(move |&(_, path, _, file)| {
                file.classes.iter().filter_map(move |class| {
                    let line = class.location.line;
                    Some((value(class)?, Place { file: path, line, name: &class.name }))
                })
            })
        };

        let mut issues = SeverityCount::default();
        let mut findings = SeverityCount::default();
        let mut dead_code = DeadCodeSummary { certain: 0, suspect: 0 };
        for rated in &self.analysis.issues {
            issues.add(rated.severity);
            let metrics = rated.issue.rule.rule().metrics;
            if metrics.contains(&Metric::Findings) {
                findings.add(rated.severity);
            }
            if metrics.contains(&Metric::DeadCode) {
                match rated.issue.confidence {
                    Confidence::Certain => dead_code.certain += 1,
                    Confidence::Suspect => dead_code.suspect += 1,
                }
            }
        }

        let is_function = |function: &&FunctionMetrics| function.kind != FunctionKind::Module;
        Summary {
            files: self.project.files.len(),
            test_files: self.each().filter(|(_, _, scope, _)| *scope == Scope::Test).count(),
            files_with_parse_errors: self
                .each()
                .filter(|(_, _, _, file)| !file.parse_errors.is_empty())
                .count(),
            lines: measured.iter().map(|(_, _, _, file)| file.lines).sum(),
            code_lines: measured.iter().map(|(_, _, _, file)| file.code_lines).sum(),
            functions: measured
                .iter()
                .map(|(_, _, _, file)| file.functions.iter().filter(is_function).count())
                .sum(),
            classes: measured.iter().map(|(_, _, _, file)| file.classes.len()).sum(),
            issues,
            cyclomatic: wants(Metric::Cyclomatic)
                .then(|| distribution(functions(|it| it.cyclomatic), 1, limits.cyclomatic)),
            cognitive: wants(Metric::Cognitive)
                .then(|| distribution(functions(|it| it.cognitive), 0, limits.cognitive)),
            nesting: wants(Metric::Nesting).then(|| {
                distribution(functions(|it| it.nesting.map(|it| it.depth)), 0, limits.nesting)
            }),
            cbo: wants(Metric::Cbo).then(|| {
                let count = |it: &ClassMetrics| it.dependencies.as_ref().map(|it| it.len() as u32);
                distribution(classes(count), 0, limits.cbo)
            }),
            lcom4: wants(Metric::Lcom).then(|| {
                let count = |it: &ClassMetrics| it.cohesion.as_ref().map(|it| it.lcom4());
                distribution(classes(count), 1, limits.lcom4)
            }),
            duplication: wants(Metric::Duplication).then(|| self.duplication()),
            circular_dependencies: wants(Metric::CircularDependencies)
                .then(|| self.cycles_summary()),
            coupling: wants(Metric::Coupling)
                .then(|| self.coupling_summary(&measured, limits.efferent_coupling)),
            dead_code: wants(Metric::DeadCode).then_some(dead_code),
            findings: wants(Metric::Findings).then_some(findings),
        }
    }

    fn duplication(self) -> DuplicationSummary {
        let duplication = &self.analysis.duplication;
        let compared = &duplication.compared_files;
        let total_lines =
            compared.iter().map(|&file| self.analysis.files[file as usize].lines).sum();
        let duplicated_lines = duplication.duplicated_lines.values().sum();
        DuplicationSummary {
            duplicated_lines,
            total_lines,
            percent: percent(duplicated_lines, total_lines),
            blocks: duplication.blocks.len(),
            files: duplication.duplicated_lines.len(),
        }
    }

    fn cycles_summary(self) -> CyclesSummary {
        let (type_only, runtime): (Vec<_>, Vec<_>) =
            self.analysis.cycles.iter().partition(|group| group.is_type_only);
        let cycles = || runtime.iter().flat_map(|group| &group.cycles);
        let modules: FxHashSet<FileId> =
            runtime.iter().flat_map(|group| group.modules.iter().copied()).collect();
        CyclesSummary {
            groups: runtime.len(),
            type_only_groups: type_only.len(),
            direct_cycles: cycles().filter(|cycle| cycle.len() <= 2).count(),
            indirect_cycles: cycles().filter(|cycle| cycle.len() > 2).count(),
            modules: modules.len(),
            largest_group: runtime.iter().map(|group| group.modules.len()).max().unwrap_or(0),
        }
    }

    fn coupling_summary(self, measured: &[Entry<'a>], limit: u32) -> CouplingSummary<'a> {
        let graph = &self.analysis.graph;
        let modules = measured.len();
        let (mut dependencies, mut above_limit) = (0, 0);
        let mut max_afferent: Option<ModuleValue> = None;
        let mut max_efferent: Option<ModuleValue> = None;
        let raise = |max: &mut Option<ModuleValue<'a>>, file: &'a str, value: usize| {
            let value = value as u32;
            if value > max.as_ref().map_or(0, |max| max.value) {
                *max = Some(ModuleValue { file, value });
            }
        };
        for &(id, path, _, _) in measured {
            let efferent = graph.dependencies(id).len();
            dependencies += efferent;
            above_limit += usize::from(efferent > limit as usize);
            raise(&mut max_afferent, path, graph.dependents(id).len());
            raise(&mut max_efferent, path, efferent);
        }
        CouplingSummary {
            modules,
            dependencies,
            average: rounded(dependencies as f64 / modules.max(1) as f64),
            max_afferent,
            max_efferent,
            above_limit,
        }
    }

    fn files(self) -> Vec<FileReport<'a>> {
        let duplicated = &self.analysis.duplication;
        let wants_coupling = self.analysis.metrics.contains(Metric::Coupling);
        self.each()
            .map(|(id, path, scope, file)| {
                let functions = || file.functions.iter();
                let count =
                    |class: &ClassMetrics| class.dependencies.as_ref().map(|it| it.len() as u32);
                FileReport {
                    path,
                    scope,
                    lines: file.lines,
                    code_lines: file.code_lines,
                    duplicated_lines: duplicated
                        .compared_files
                        .contains(&id)
                        .then(|| duplicated.duplicated_lines.get(&id).copied().unwrap_or(0)),
                    cyclomatic: aggregate(functions().filter_map(|it| it.cyclomatic)),
                    cognitive: aggregate(functions().filter_map(|it| it.cognitive)),
                    nesting: aggregate(functions().filter_map(|it| Some(it.nesting?.depth))),
                    cbo: aggregate(file.classes.iter().filter_map(count)),
                    coupling: wants_coupling.then(|| self.coupling(id)),
                    functions: functions().map(function_report).collect(),
                    classes: file.classes.iter().map(class_report).collect(),
                }
            })
            .collect()
    }

    fn coupling(self, file: FileId) -> CouplingReport<'a> {
        let graph = &self.analysis.graph;
        let dependencies = graph.dependencies(file);
        let (afferent, efferent) = (graph.dependents(file).len(), dependencies.len());
        let total = afferent + efferent;
        CouplingReport {
            afferent,
            efferent,
            instability: (total > 0).then(|| rounded(efferent as f64 / total as f64)),
            dependencies: dependencies.into_iter().map(|it| self.path(it)).collect(),
        }
    }

    fn cycles(self) -> Vec<CycleReport<'a>> {
        let paths = |modules: &[FileId]| {
            modules.iter().map(|&module| self.path(module)).collect::<Vec<_>>()
        };
        self.analysis
            .cycles
            .iter()
            .map(|group| CycleReport {
                modules: paths(&group.modules),
                cycles: group.cycles.iter().map(|cycle| paths(cycle)).collect(),
                truncated: group.is_truncated,
                type_only: group.is_type_only,
            })
            .collect()
    }

    fn blocks(self) -> Vec<BlockReport<'a>> {
        self.analysis
            .duplication
            .blocks
            .iter()
            .map(|block| BlockReport {
                tokens: block.tokens,
                lines: block.lines,
                occurrences: block
                    .occurrences
                    .iter()
                    .map(|it| Range {
                        file: self.path(it.file),
                        line: it.start_line,
                        end_line: it.end_line,
                    })
                    .collect(),
            })
            .collect()
    }

    fn issues(self) -> Vec<IssueReport<'a>> {
        self.analysis
            .issues
            .iter()
            .map(|rated| {
                let issue = &rated.issue;
                IssueReport {
                    rule: issue.rule.id(),
                    severity: rated.severity,
                    confidence: issue.confidence,
                    file: self.path(issue.file),
                    line: issue.location.line,
                    column: issue.location.column,
                    end_line: issue.location.end_line,
                    end_column: issue.location.end_column,
                    message: &issue.message,
                    suggestion: issue.suggestion.as_deref(),
                    related: issue
                        .related
                        .iter()
                        .map(|it| Range {
                            file: self.path(it.file),
                            line: it.line,
                            end_line: it.end_line,
                        })
                        .collect(),
                }
            })
            .collect()
    }

    fn parse_errors(self) -> Vec<ParseErrorReport<'a>> {
        self.each()
            .flat_map(|(_, path, _, file)| {
                file.parse_errors.iter().map(move |error| ParseErrorReport {
                    file: path,
                    line: error.location.line,
                    column: error.location.column,
                    message: &error.message,
                })
            })
            .collect()
    }
}

fn function_report(function: &FunctionMetrics) -> FunctionReport<'_> {
    let nesting = function.nesting;
    FunctionReport {
        name: &function.name,
        kind: function.kind,
        line: function.location.line,
        end_line: function.location.end_line,
        cyclomatic: function.cyclomatic,
        cognitive: function.cognitive,
        nesting: nesting.map(|nesting| nesting.depth),
        deepest_line: nesting.filter(|it| it.depth > 0).map(|nesting| nesting.deepest.line),
    }
}

fn class_report(class: &ClassMetrics) -> ClassReport<'_> {
    ClassReport {
        name: &class.name,
        line: class.location.line,
        end_line: class.location.end_line,
        cbo: class.dependencies.as_ref().map(Vec::len),
        dependencies: class.dependencies.as_deref(),
        lcom4: class.cohesion.as_ref().map(|cohesion| cohesion.lcom4()),
        method_groups: class.cohesion.as_ref().map(|cohesion| cohesion.groups.as_slice()),
    }
}

/// `first` é o menor valor possível da medida.
fn distribution<'a>(
    values: impl Iterator<Item = (u32, Place<'a>)>,
    first: u32,
    limit: u32,
) -> Distribution<'a> {
    let mut buckets = buckets(first, limit);
    let (mut count, mut sum, mut above_limit) = (0, 0_u64, 0);
    let mut max: Option<(u32, Place)> = None;
    for (value, place) in values {
        count += 1;
        sum += u64::from(value);
        above_limit += usize::from(value > limit);
        // No empate fica o primeiro, em ordem de arquivo.
        if max.is_none_or(|(highest, _)| value > highest) {
            max = Some((value, place));
        }
        let bucket = buckets.iter_mut().find(|bucket| bucket.to.is_none_or(|to| value <= to));
        if let Some(bucket) = bucket {
            bucket.count += 1;
        }
    }
    Distribution {
        count,
        average: rounded(sum as f64 / count.max(1) as f64),
        max: max.map_or(0, |(value, _)| value),
        max_at: max.map(|(_, place)| place),
        limit,
        above_limit,
        buckets,
    }
}

/// Faixas alinhadas ao limite: até a metade, até o limite, até o dobro, até cinco vezes e além.
fn buckets(first: u32, limit: u32) -> Vec<Bucket> {
    let mut from = first;
    let mut buckets = Vec::new();
    for to in [limit / 2, limit, limit * 2, limit * 5] {
        // Limites pequenos produzem faixas vazias; elas se fundem com a seguinte.
        if to >= from {
            buckets.push(Bucket { from, to: Some(to), count: 0 });
            from = to + 1;
        }
    }
    buckets.push(Bucket { from, to: None, count: 0 });
    buckets
}

fn aggregate(values: impl Iterator<Item = u32>) -> Option<Aggregate> {
    let (count, sum, max) = values.fold((0_u32, 0_u64, 0), |(count, sum, max), value| {
        (count + 1, sum + u64::from(value), value.max(max))
    });
    (count > 0).then(|| Aggregate { average: rounded(sum as f64 / f64::from(count)), max })
}

fn percent(part: u32, total: u32) -> f64 {
    if total == 0 { 0.0 } else { rounded(f64::from(part) * 100.0 / f64::from(total)) }
}

/// Duas casas decimais bastam para médias e percentuais.
fn rounded(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn milliseconds(duration: Duration) -> f64 {
    rounded(duration.as_secs_f64() * 1000.0)
}

/// `AAAA-MM-DDThh:mm:ssZ`.
fn iso_date(time: SystemTime) -> String {
    let seconds = time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Algoritmo "civil_from_days", de Howard Hinnant: anos que começam em março deixam o dia
    // bissexto no fim.
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACE: Place<'static> = Place { file: "a.js", line: 1, name: "f" };

    #[test]
    fn dates_are_iso_8601_in_utc() {
        let at = |seconds| iso_date(UNIX_EPOCH + Duration::from_secs(seconds));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_782_399), "2000-02-28T23:59:59Z");
        assert_eq!(at(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(at(1_798_293_600), "2026-12-26T14:00:00Z");
        assert_eq!(at(4_107_542_400), "2100-03-01T00:00:00Z");
    }

    #[test]
    fn buckets_are_aligned_with_the_limit() {
        let ranges = |first, limit| {
            buckets(first, limit).iter().map(|it| (it.from, it.to)).collect::<Vec<_>>()
        };
        assert_eq!(
            ranges(1, 10),
            [(1, Some(5)), (6, Some(10)), (11, Some(20)), (21, Some(50)), (51, None)]
        );
        assert_eq!(ranges(1, 1), [(1, Some(1)), (2, Some(2)), (3, Some(5)), (6, None)]);
        assert_eq!(ranges(0, 0), [(0, Some(0)), (1, None)]);
    }

    #[test]
    fn distributions_summarize_values() {
        let values = [1, 4, 10, 11, 60].map(|value| (value, PLACE));
        let found = distribution(values.into_iter(), 1, 10);
        assert_eq!((found.count, found.average, found.max), (5, 17.2, 60));
        assert_eq!(found.above_limit, 2);
        assert_eq!(found.buckets.iter().map(|it| it.count).collect::<Vec<_>>(), [2, 1, 1, 0, 1]);

        let empty = distribution(std::iter::empty(), 1, 10);
        assert_eq!((empty.count, empty.average, empty.max), (0, 0.0, 0));
        assert!(empty.max_at.is_none());
    }

    #[test]
    fn aggregates_ignore_empty_files() {
        assert_eq!(aggregate(std::iter::empty()), None);
        assert_eq!(aggregate([1, 2, 6].into_iter()), Some(Aggregate { average: 3.0, max: 6 }));
        assert_eq!(percent(1, 3), 33.33);
        assert_eq!(percent(0, 0), 0.0);
    }
}
