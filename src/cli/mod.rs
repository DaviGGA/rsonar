//! Interface de linha de comando.
//!
//! O andamento e os erros vão para a saída de erro; o resumo e o caminho do relatório, para a saída
//! padrão. Os códigos de saída estão descritos em `EXIT_CODES`.

mod progress;
mod summary;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Instant, SystemTime};

use clap::{ArgAction, Args, Parser, Subcommand, ValueEnum};

use self::progress::Reporter;
use crate::Error;
use crate::analysis::{self, Options};
use crate::config::Config;
use crate::diagnostics::{Metric, MetricSet, Severity};
use crate::project::Project;
use crate::report::{self, Format, Report, RunInfo};

const EXIT_CODES: &str = "\
Códigos de saída:
  0  Análise concluída sem nada que atinja --fail-on
  1  Há ocorrências que atingem --fail-on, ou arquivos com erro de sintaxe
  2  A análise não pôde ser feita (argumentos, configuração ou diretório inválidos)";

const TEMPLATE: &str = "{about}\n\nUso: {usage}\n\n{all-args}{after-help}";

#[derive(Debug, Parser)]
#[command(
    name = "rsonar",
    version,
    about = "Análise estática de qualidade para projetos JavaScript e TypeScript",
    help_template = TEMPLATE,
    override_usage = "rsonar <COMANDO>",
    subcommand_help_heading = "Comandos",
    next_help_heading = "Opções",
    disable_help_flag = true,
    disable_help_subcommand = true,
    disable_version_flag = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,

    /// Exibe esta ajuda
    #[arg(short, long, global = true, action = ArgAction::Help, display_order = 100)]
    help: Option<bool>,

    /// Exibe a versão
    #[arg(short = 'V', long, action = ArgAction::Version)]
    version: Option<bool>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Analisa um projeto e gera o relatório
    #[command(
        help_template = TEMPLATE,
        override_usage = "rsonar analyze [OPÇÕES] <PROJETO>",
        after_help = EXIT_CODES
    )]
    Analyze(AnalyzeArgs),
}

#[derive(Debug, Args)]
#[command(next_help_heading = "Opções")]
struct AnalyzeArgs {
    /// Diretório do projeto. As opções em .rsonar.toml, na raiz dele, são aplicadas
    #[arg(value_name = "PROJETO", help_heading = "Argumentos")]
    project: PathBuf,

    /// Diretório em que o relatório é gravado
    #[arg(
        short,
        long,
        value_name = "DIRETÓRIO",
        default_value = "rsonar-report",
        hide_default_value = true
    )]
    output: PathBuf,

    /// Formato do relatório: html (padrão), json, ou os dois separados por vírgula
    #[arg(
        short,
        long,
        value_name = "FORMATO",
        value_enum,
        value_delimiter = ',',
        default_value = "html",
        hide_default_value = true,
        hide_possible_values = true
    )]
    format: Vec<Format>,

    /// Métricas a calcular, separadas por vírgula. Sem esta opção, todas: complexity (cyclomatic e
    /// cognitive), cbo, lcom, duplication, circular-dependencies, coupling, nesting, dead-code e
    /// findings
    #[arg(
        short,
        long,
        value_name = "MÉTRICAS",
        value_enum,
        value_delimiter = ',',
        hide_possible_values = true
    )]
    metrics: Vec<MetricName>,

    /// Menor severidade a relatar: info (padrão), warning ou error
    #[arg(
        long,
        value_name = "SEVERIDADE",
        value_enum,
        default_value = "info",
        hide_default_value = true,
        hide_possible_values = true
    )]
    min_severity: Severity,

    /// Severidade a partir da qual o comando termina com código 1: info, warning, error (padrão) ou
    /// never
    #[arg(
        long,
        value_name = "SEVERIDADE",
        value_enum,
        default_value = "error",
        hide_default_value = true,
        hide_possible_values = true
    )]
    fail_on: FailOn,
}

/// As métricas como aparecem em `--metrics`: um nome para cada uma, mais `complexity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum MetricName {
    Complexity,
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

impl MetricName {
    fn metrics(self) -> &'static [Metric] {
        match self {
            MetricName::Complexity => &[Metric::Cyclomatic, Metric::Cognitive],
            MetricName::Cyclomatic => &[Metric::Cyclomatic],
            MetricName::Cognitive => &[Metric::Cognitive],
            MetricName::Cbo => &[Metric::Cbo],
            MetricName::Lcom => &[Metric::Lcom],
            MetricName::Duplication => &[Metric::Duplication],
            MetricName::CircularDependencies => &[Metric::CircularDependencies],
            MetricName::Coupling => &[Metric::Coupling],
            MetricName::Nesting => &[Metric::Nesting],
            MetricName::DeadCode => &[Metric::DeadCode],
            MetricName::Findings => &[Metric::Findings],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum FailOn {
    Info,
    Warning,
    Error,
    Never,
}

impl FailOn {
    fn severity(self) -> Option<Severity> {
        match self {
            FailOn::Info => Some(Severity::Info),
            FailOn::Warning => Some(Severity::Warning),
            FailOn::Error => Some(Severity::Error),
            FailOn::Never => None,
        }
    }
}

pub fn run() -> ExitCode {
    let cli = Cli::parse();
    // Um arquivo que derrube um analisador é relatado como erro dele; o rastro padrão do Rust só
    // assustaria. `RUST_BACKTRACE` mantém o comportamento normal.
    if std::env::var_os("RUST_BACKTRACE").is_none() {
        std::panic::set_hook(Box::new(|info| eprintln!("erro interno: {info}")));
    }
    // Expressões geradas por ferramentas chegam a milhares de níveis, e tanto o parser quanto os
    // visitors são recursivos. A memória da pilha só é ocupada se for usada.
    let pool = rayon::ThreadPoolBuilder::new().stack_size(64 << 20).build_global();
    let result =
        pool.map_err(|error| Error::new(error.to_string())).and_then(|()| match cli.command {
            Command::Analyze(args) => analyze(&args),
        });
    result.unwrap_or_else(|error| {
        eprintln!("erro: {error}");
        ExitCode::from(2)
    })
}

fn analyze(args: &AnalyzeArgs) -> Result<ExitCode, Error> {
    let started_at = SystemTime::now();
    let started = Instant::now();
    let config = Config::load(&args.project)?;
    let project = Project::discover(&args.project, &config)?;
    let discovery = started.elapsed();
    for warning in &project.warnings {
        eprintln!("aviso: {warning}");
    }
    if project.files.is_empty() {
        return Err(Error::new(format!(
            "nenhum arquivo {} encontrado em {}",
            config.files.extensions.join(", "),
            args.project.display()
        )));
    }

    let metrics = if args.metrics.is_empty() {
        MetricSet::all()
    } else {
        args.metrics.iter().flat_map(|name| name.metrics().iter().copied()).collect()
    };
    let options = Options { metrics, min_severity: args.min_severity };
    let reporter = Reporter::start(project.files.len());
    let analysis = analysis::run(&project, &config, options, &reporter)?;
    reporter.finish();

    let run = RunInfo { started_at, total: started.elapsed(), discovery };
    let report = Report::new(&project, &analysis, &config.limits, run);
    let mut written = Vec::new();
    for (index, &format) in args.format.iter().enumerate() {
        if !args.format[..index].contains(&format) {
            written.push(report::write(&report, format, &project.root, &args.output)?);
        }
    }

    summary::parse_errors(&mut io::stderr().lock(), &report);
    let mut output = io::stdout().lock();
    summary::metrics(&mut output, &report);
    for path in written {
        // Quem fecha a saída antes da hora, como `head`, não quer ler o resto.
        let _ = writeln!(output, "Relatório: {}", path.display());
    }
    let _ = writeln!(output, "Concluído em {}", summary::duration(started.elapsed()));

    let fails = args.fail_on.severity().is_some_and(|threshold| {
        !report.parse_errors.is_empty()
            || analysis.issues.iter().any(|rated| rated.severity >= threshold)
    });
    Ok(ExitCode::from(u8::from(fails)))
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    fn parse(arguments: &[&str]) -> AnalyzeArgs {
        let Command::Analyze(args) =
            Cli::try_parse_from([&["rsonar", "analyze"], arguments].concat()).unwrap().command;
        args
    }

    #[test]
    fn the_command_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn defaults() {
        let args = parse(&["./app"]);
        assert_eq!(args.project, PathBuf::from("./app"));
        assert_eq!(args.output, PathBuf::from("rsonar-report"));
        assert_eq!(args.format, [Format::Html]);
        assert!(args.metrics.is_empty());
        assert_eq!(args.min_severity, Severity::Info);
        assert_eq!(args.fail_on, FailOn::Error);
    }

    #[test]
    fn lists_are_separated_by_commas() {
        let args = parse(&["app", "--metrics", "complexity,duplication", "--format", "html,json"]);
        assert_eq!(args.metrics, [MetricName::Complexity, MetricName::Duplication]);
        assert_eq!(args.format, [Format::Html, Format::Json]);
    }

    #[test]
    fn every_metric_can_be_selected() {
        let selectable: MetricSet = MetricName::value_variants()
            .iter()
            .flat_map(|name| name.metrics().iter().copied())
            .collect();
        assert_eq!(selectable, MetricSet::all());
        // Os nomes da linha de comando são os mesmos do JSON.
        for name in MetricName::value_variants().iter().filter(|it| **it != MetricName::Complexity)
        {
            let value = name.to_possible_value().unwrap();
            assert_eq!(value.get_name(), name.metrics()[0].id());
        }
    }

    #[test]
    fn rejects_unknown_values() {
        for arguments in [
            &["rsonar", "analyze", "app", "--metrics", "beleza"][..],
            &["rsonar", "analyze", "app", "--min-severity", "fatal"],
            &["rsonar", "analyze"],
            &["rsonar"],
        ] {
            assert!(Cli::try_parse_from(arguments).is_err(), "{arguments:?}");
        }
    }
}
