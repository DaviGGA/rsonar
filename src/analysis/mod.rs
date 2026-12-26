//! O pipeline de análise.
//!
//! Cada arquivo é lido uma vez, em paralelo. Com a AST em mãos rodam todos os analisadores
//! selecionados, e só os resultados deles sobrevivem. As métricas que dependem do projeto inteiro
//! partem desses resultados, sem voltar ao código.
//!
//! Para acrescentar uma métrica: um valor em [`Metric`], um módulo que receba o [`FileContext`] (ou
//! os fatos já extraídos) e uma chamada aqui.

pub mod cohesion;
pub mod complexity;
pub mod coupling;
pub mod dead_code;
pub mod dependencies;
pub mod duplication;
pub mod findings;
mod limits;
pub mod nesting;

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use oxc::allocator::Allocator;
use rayon::prelude::*;

use self::cohesion::Cohesion;
use self::complexity::{cognitive, cyclomatic};
use self::coupling::cbo;
use self::dependencies::{ModuleFacts, ModuleResolver, hosts};
use self::duplication::{Duplication, TokenStream};
use self::findings::PendingCall;
use crate::Error;
use crate::config::{Config, PathMatcher, RuleLevel};
use crate::diagnostics::{
    Confidence, FileId, Issue, LineIndex, Location, Metric, MetricSet, Severity,
};
use crate::graph::{CycleGroup, EdgeKind, ModuleGraph};
use crate::parser::{self, ParseError};
use crate::project::{EntryPoints, Project, Scope, normalize, parent};
use crate::semantic::flow::AsyncFunction;
use crate::semantic::{FileContext, FunctionKind, Imports, collect_classes, collect_functions};

/// Medidas de uma função. Métricas não selecionadas ficam vazias.
#[derive(Debug, Clone)]
pub struct FunctionMetrics {
    pub name: String,
    pub kind: FunctionKind,
    pub location: Location,
    pub cyclomatic: Option<u32>,
    pub cognitive: Option<u32>,
    pub nesting: Option<NestingMetrics>,
}

#[derive(Debug, Clone, Copy)]
pub struct NestingMetrics {
    pub depth: u32,
    pub deepest: Location,
}

#[derive(Debug, Clone)]
pub struct ClassMetrics {
    pub name: String,
    pub location: Location,
    /// Classes e módulos de que esta depende. O CBO é a quantidade.
    pub dependencies: Option<Vec<String>>,
    /// Vazio também para classes sem métodos de instância, em que LCOM4 não se aplica.
    pub cohesion: Option<Cohesion>,
}

#[derive(Debug, Default)]
pub struct FileAnalysis {
    /// Linhas físicas.
    pub lines: u32,
    /// Linhas com algo além de espaços e comentários.
    pub code_lines: u32,
    pub parse_errors: Vec<ParseError>,
    pub functions: Vec<FunctionMetrics>,
    pub classes: Vec<ClassMetrics>,
    /// Vazio se o arquivo não pôde ser lido ou se nenhuma métrica selecionada precisa dele.
    pub facts: Option<ModuleFacts>,
    issues: Vec<Issue>,
    pending: Vec<PendingCall>,
    tokens: Option<TokenStream>,
}

/// Uma ocorrência com a severidade que vale para este projeto.
#[derive(Debug, Clone)]
pub struct RatedIssue {
    pub issue: Issue,
    pub severity: Severity,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Timings {
    /// Leitura, parsing e análise de cada arquivo.
    pub files: Duration,
    /// Grafo, ciclos, duplicação e exportações.
    pub project: Duration,
}

#[derive(Debug)]
pub struct Analysis {
    pub metrics: MetricSet,
    /// Um item por arquivo do projeto, na mesma ordem.
    pub files: Vec<FileAnalysis>,
    pub graph: ModuleGraph,
    pub cycles: Vec<CycleGroup>,
    pub duplication: Duplication,
    /// Em ordem de arquivo e posição.
    pub issues: Vec<RatedIssue>,
    pub timings: Timings,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub metrics: MetricSet,
    /// Ocorrências abaixo desta severidade são descartadas.
    pub min_severity: Severity,
}

impl Default for Options {
    fn default() -> Self {
        Self { metrics: MetricSet::all(), min_severity: Severity::Info }
    }
}

/// Acompanha o andamento da análise.
pub trait Progress: Sync {
    fn file_done(&self) {}
    fn project_stage(&self) {}
}

/// Nenhum acompanhamento.
impl Progress for () {}

pub fn run(
    project: &Project,
    config: &Config,
    options: Options,
    progress: &dyn Progress,
) -> Result<Analysis, Error> {
    let started = Instant::now();
    let resolver = ModuleResolver::new(project);
    let stage = FileStage { project, config, metrics: options.metrics, resolver: &resolver };
    let mut files: Vec<FileAnalysis> = (0..project.files.len() as FileId)
        .into_par_iter()
        .map(|id| {
            let analysis = stage.run(id);
            progress.file_done();
            analysis
        })
        .collect();
    let files_time = started.elapsed();

    progress.project_stage();
    let started = Instant::now();
    let mut issues: Vec<Issue> = files.iter_mut().flat_map(|file| file.issues.drain(..)).collect();
    let stage = ProjectStage { project, config, metrics: options.metrics, resolver: &resolver };
    let (graph, cycles) = stage.dependencies(&mut files, &mut issues)?;
    let duplication = stage.duplication(&mut files, &mut issues);
    let issues = rate(issues, config, options);
    let timings = Timings { files: files_time, project: started.elapsed() };

    Ok(Analysis { metrics: options.metrics, files, graph, cycles, duplication, issues, timings })
}

/// Métricas cujo cálculo precisa de símbolos, referências ou da lista de nós.
const NEED_SEMANTIC: [Metric; 7] = [
    Metric::Cbo,
    Metric::Lcom,
    Metric::Duplication,
    Metric::CircularDependencies,
    Metric::Coupling,
    Metric::DeadCode,
    Metric::Findings,
];

const NEED_FUNCTIONS: [Metric; 3] = [Metric::Cyclomatic, Metric::Cognitive, Metric::Nesting];

/// Findings entra aqui por causa das funções async importadas de outros módulos.
const NEED_FACTS: [Metric; 4] =
    [Metric::CircularDependencies, Metric::Coupling, Metric::DeadCode, Metric::Findings];

thread_local! {
    /// A memória da AST de um arquivo é reaproveitada pelo seguinte na mesma thread.
    static ARENA: RefCell<Allocator> = RefCell::new(Allocator::default());
}

struct FileStage<'p> {
    project: &'p Project,
    config: &'p Config,
    metrics: MetricSet,
    resolver: &'p ModuleResolver<'p>,
}

impl FileStage<'_> {
    fn run(&self, id: FileId) -> FileAnalysis {
        let failure = |message: String| FileAnalysis {
            parse_errors: vec![ParseError { message, location: Location::FILE }],
            ..FileAnalysis::default()
        };
        let source = match std::fs::read(&self.project.file(id).path) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(source) => source,
                Err(_) => return failure("O arquivo não é texto UTF-8 válido.".to_owned()),
            },
            Err(error) => return failure(format!("Não foi possível ler o arquivo: {error}.")),
        };
        // Um arquivo que derrube o parser ou um analisador não deve impedir a análise dos outros.
        catch_unwind(AssertUnwindSafe(|| {
            ARENA.with_borrow_mut(|arena| {
                arena.reset();
                self.analyze(id, &source, arena)
            })
        }))
        .unwrap_or_else(|_| failure("Erro interno do rsonar ao analisar o arquivo.".to_owned()))
    }

    fn analyze(&self, id: FileId, source: &str, arena: &Allocator) -> FileAnalysis {
        let file = self.project.file(id);
        let metrics = self.metrics;
        let is_production = file.scope == Scope::Production;
        let wants_tokens = metrics.contains(Metric::Duplication)
            && (is_production || self.config.duplication.include_tests);

        let lines = LineIndex::new(source);
        let parsed = parser::parse(arena, source, &file.path, wants_tokens);
        let mut result = FileAnalysis {
            lines: lines.line_count(source),
            parse_errors: parser::errors(&parsed.diagnostics, source, &lines),
            ..FileAnalysis::default()
        };
        if parsed.panicked {
            return result;
        }
        let program = arena.alloc(parsed.program);
        result.code_lines =
            lines.code_lines(source, program.comments.iter().map(|comment| comment.span));

        let mut ctx =
            FileContext::new(id, source, &lines, program, &parsed.module_record, &parsed.tokens);
        if metrics.contains_any(&NEED_SEMANTIC) {
            ctx.build_semantic();
        }
        if metrics.contains_any(&NEED_FUNCTIONS) {
            result.functions = self.functions(&ctx);
            if is_production {
                result.issues.extend(limits::functions(id, &result.functions, &self.config.limits));
            }
        }
        if metrics.contains_any(&NEED_FACTS) {
            let mut facts = dependencies::extract(&ctx);
            for dependency in &mut facts.dependencies {
                dependency.target = self.resolver.resolve(id, &dependency.specifier);
            }
            result.facts = Some(facts);
        }
        if metrics.contains_any(&[Metric::Cbo, Metric::Lcom, Metric::Findings]) {
            let imports = Imports::collect(ctx.semantic());
            result.classes = self.classes(&ctx, &imports);
            if is_production {
                result.issues.extend(limits::classes(id, &result.classes, &self.config.limits));
            }
            if metrics.contains(Metric::Findings) {
                let found = findings::check(&ctx, &imports);
                result.issues.extend(found.issues);
                result.pending = found.pending;
            }
        }
        // Variáveis não usadas e código inacessível são também findings.
        if metrics.contains_any(&[Metric::DeadCode, Metric::Findings]) {
            let syntax = result.facts.as_ref().map(|facts| facts.syntax).unwrap_or_default();
            result.issues.extend(dead_code::symbols::check(&ctx, syntax));
            result.issues.extend(dead_code::unreachable::check(&ctx));
        }
        if wants_tokens {
            result.tokens = Some(duplication::normalize(&ctx, &self.config.duplication));
        }
        result
    }

    fn functions(&self, ctx: &FileContext<'_>) -> Vec<FunctionMetrics> {
        let wants = |metric| self.metrics.contains(metric);
        let functions = collect_functions(ctx.program, ctx.source);
        let cyclomatic = wants(Metric::Cyclomatic).then(|| cyclomatic::measure(ctx.program));
        let cognitive =
            wants(Metric::Cognitive).then(|| cognitive::measure(ctx.program, &functions));
        let nesting = wants(Metric::Nesting).then(|| nesting::measure(ctx.program));
        functions
            .iter()
            .enumerate()
            .map(|(index, function)| FunctionMetrics {
                name: function.name.to_string(),
                kind: function.kind,
                location: ctx.location(function.span),
                cyclomatic: cyclomatic.as_ref().map(|values| values[index]),
                cognitive: cognitive.as_ref().map(|values| values[index]),
                nesting: nesting.as_ref().map(|values| NestingMetrics {
                    depth: values[index].depth,
                    deepest: ctx.location(values[index].deepest),
                }),
            })
            // O código solto do módulo só interessa quando tem alguma lógica.
            .filter(|function| {
                function.kind != FunctionKind::Module
                    || function.cyclomatic.is_some_and(|value| value > 1)
                    || function.cognitive.is_some_and(|value| value > 0)
                    || function.nesting.is_some_and(|nesting| nesting.depth > 0)
            })
            .collect()
    }

    fn classes<'a>(&self, ctx: &FileContext<'a>, imports: &Imports<'a>) -> Vec<ClassMetrics> {
        let wants_cbo = self.metrics.contains(Metric::Cbo);
        let wants_lcom = self.metrics.contains(Metric::Lcom);
        if !wants_cbo && !wants_lcom {
            return Vec::new();
        }
        let classes = collect_classes(ctx.semantic(), ctx.source);
        let mut coupling = wants_cbo.then(|| cbo::measure(ctx, &classes, imports).into_iter());
        classes
            .iter()
            .map(|class| ClassMetrics {
                name: class.name.to_string(),
                location: ctx.location(class.span()),
                dependencies: coupling.as_mut().and_then(Iterator::next),
                cohesion: wants_lcom
                    .then(|| cohesion::measure(class.class, ctx.semantic().scoping()))
                    .flatten(),
            })
            .collect()
    }
}

struct ProjectStage<'p> {
    project: &'p Project,
    config: &'p Config,
    metrics: MetricSet,
    resolver: &'p ModuleResolver<'p>,
}

impl ProjectStage<'_> {
    /// Grafo, ciclos, acoplamento, exportações sem uso e chamadas async entre módulos.
    fn dependencies(
        &self,
        files: &mut [FileAnalysis],
        issues: &mut Vec<Issue>,
    ) -> Result<(ModuleGraph, Vec<CycleGroup>), Error> {
        if !self.metrics.contains_any(&NEED_FACTS) {
            return Ok((ModuleGraph::default(), Vec::new()));
        }
        // Os fatos saem dos arquivos enquanto o projeto é analisado e voltam no fim.
        let facts: Vec<Option<ModuleFacts>> =
            files.iter_mut().map(|file| file.facts.take()).collect();
        let (graph, globbed) = self.graph(&facts);

        for call in files.iter_mut().flat_map(|file| file.pending.drain(..)) {
            let origin = self
                .resolver
                .resolve(call.issue.file, &call.specifier)
                .and_then(|module| dead_code::exports::origin_of(&facts, module, &call.name));
            let is_confirmed = match origin.and_then(|origin| origin.async_function) {
                Some(AsyncFunction::MayReject) => true,
                Some(AsyncFunction::HandlesErrors) => !call.must_reject,
                None => false,
            };
            if is_confirmed {
                issues.push(call.issue);
            }
        }

        let mut cycles = Vec::new();
        if self.metrics.contains(Metric::CircularDependencies) {
            cycles = graph.cycles();
            issues.extend(limits::cycles(self.project, &graph, &cycles));
        }
        if self.metrics.contains(Metric::Coupling) {
            let limit = self.config.limits.efferent_coupling;
            issues.extend(
                limits::efferent_coupling(self.project, &graph, limit)
                    .into_iter()
                    .filter(|issue| self.project.file(issue.file).scope == Scope::Production),
            );
        }
        if self.metrics.contains(Metric::DeadCode) {
            let entry_points = EntryPoints::detect(self.project, self.config)?;
            let mut external_uses = hosts::referenced_modules(self.project, self.resolver);
            external_uses.extend(globbed);
            external_uses.extend(self.mentioned_by_unreadable_files(files));
            external_uses.par_extend(facts.par_iter().enumerate().flat_map_iter(
                |(from, facts)| {
                    let mentions = facts.iter().flat_map(|facts| &facts.mentions);
                    mentions.filter_map(move |path| self.resolver.resolve(from as FileId, path))
                },
            ));
            issues.extend(dead_code::exports::check(&facts, &graph, &entry_points, &external_uses));
        }
        for (file, facts) in files.iter_mut().zip(facts) {
            file.facts = facts;
        }
        Ok((graph, cycles))
    }

    /// O grafo de módulos e os arquivos alcançados por carregamentos dinâmicos.
    fn graph(&self, facts: &[Option<ModuleFacts>]) -> (ModuleGraph, Vec<FileId>) {
        let mut graph = ModuleGraph::new(facts.len());
        let mut globbed = Vec::new();
        for (index, facts) in facts.iter().enumerate() {
            let (from, Some(facts)) = (index as FileId, facts) else { continue };
            for dependency in &facts.dependencies {
                if let Some(to) = dependency.target {
                    graph.add(from, to, dependency.kind, dependency.line);
                }
            }
            for to in facts.globs.iter().flat_map(|glob| self.glob(from, glob)) {
                graph.add(from, to, EdgeKind::Lazy, 1);
                globbed.push(to);
            }
        }
        (graph, globbed)
    }

    /// Arquivos que casam com um glob relativo a `from`, de `import.meta.glob` ou de um caminho
    /// montado em execução.
    fn glob(&self, from: FileId, glob: &str) -> Vec<FileId> {
        let base = if glob.starts_with('.') { self.project.file(from).dir() } else { "" };
        let Some(pattern) = normalize(base, glob) else { return Vec::new() };
        // `require('./rotas/' + nome)` também carrega `./rotas/nome/index.js`.
        let patterns = [format!("/{pattern}"), format!("/{pattern}/index.*")];
        let Ok(matcher) = PathMatcher::new(patterns) else { return Vec::new() };
        // Só interessam os arquivos do diretório fixo que abre o padrão.
        let is_fixed = |segment: &&str| !segment.contains(['*', '?', '[', '{']);
        let fixed: Vec<&str> = parent(&pattern).split('/').take_while(is_fixed).collect();
        self.project
            .files_in(&fixed.join("/"))
            .filter(|&id| id != from && matcher.is_exact_match(&self.project.file(id).relative))
            .collect()
    }

    /// Um arquivo com erro de sintaxe também importa coisas. A busca textual evita acusar o que só
    /// ele usa.
    fn mentioned_by_unreadable_files(&self, files: &[FileAnalysis]) -> Vec<FileId> {
        let unreadable: Vec<_> = files
            .iter()
            .zip(&self.project.files)
            .filter(|(analysis, _)| !analysis.parse_errors.is_empty())
            .map(|(_, file)| file.path.clone())
            .collect();
        hosts::mentioned_modules(self.project, self.resolver, &unreadable)
    }

    fn duplication(&self, files: &mut [FileAnalysis], issues: &mut Vec<Issue>) -> Duplication {
        let streams: Vec<(FileId, TokenStream)> = files
            .iter_mut()
            .enumerate()
            .filter_map(|(id, file)| Some((id as FileId, file.tokens.take()?)))
            .collect();
        let streams: Vec<_> = streams.iter().map(|(id, stream)| (*id, stream)).collect();
        let duplication = duplication::detect(&streams, &self.config.duplication);
        issues.extend(limits::duplicated_blocks(&duplication.blocks));
        duplication
    }
}

/// Define a severidade de cada ocorrência e descarta as que não foram pedidas.
fn rate(issues: Vec<Issue>, config: &Config, options: Options) -> Vec<RatedIssue> {
    let mut rated: Vec<RatedIssue> = issues
        .into_iter()
        .filter(|issue| options.metrics.contains_any(issue.rule.rule().metrics))
        .filter_map(|issue| {
            let severity = match config.level(issue.rule).map(RuleLevel::severity) {
                Some(configured) => configured?,
                // O que não é certo não passa de informação, a menos que o usuário decida.
                None if issue.confidence == Confidence::Suspect => Severity::Info,
                None => issue.rule.rule().severity,
            };
            (severity >= options.min_severity).then_some(RatedIssue { issue, severity })
        })
        .collect();
    rated.sort_by(|a, b| {
        let key = |it: &RatedIssue| {
            (it.issue.file, it.issue.location.line, it.issue.location.column, it.issue.rule)
        };
        key(a).cmp(&key(b)).then_with(|| a.issue.message.cmp(&b.issue.message))
    });
    rated
}
