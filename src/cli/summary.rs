//! Resumo exibido no terminal ao fim da análise.

use std::fmt::Write as _;
use std::io::Write;
use std::time::Duration;

use crate::diagnostics::Metric;
use crate::report::{Distribution, Report, SeverityCount};

/// Erros de parsing listados no terminal; o relatório traz todos.
const MAX_PARSE_ERRORS: usize = 20;

pub fn parse_errors(output: &mut impl Write, report: &Report<'_>) {
    if report.parse_errors.is_empty() {
        return;
    }
    let files = report.summary.files_with_parse_errors;
    let mut text = format!("{} com erro de sintaxe:\n", count(files, "arquivo", "arquivos"));
    for error in report.parse_errors.iter().take(MAX_PARSE_ERRORS) {
        let _ =
            writeln!(text, "  {}:{}:{}: {}", error.file, error.line, error.column, error.message);
    }
    let hidden = report.parse_errors.len().saturating_sub(MAX_PARSE_ERRORS);
    if hidden > 0 {
        let _ = writeln!(text, "  ... e mais {hidden}");
    }
    let _ = writeln!(output, "{text}");
}

pub fn metrics(output: &mut impl Write, report: &Report<'_>) {
    let summary = &report.summary;
    let tests = match summary.test_files {
        0 => String::new(),
        tests => format!(" ({} de teste)", thousands(tests as u64)),
    };
    let mut text = format!(
        "{}: {}{tests}, {} de código\n\n",
        report.project,
        count(summary.files, "arquivo", "arquivos"),
        count(summary.code_lines as usize, "linha", "linhas"),
    );
    let rows = [
        (Metric::Cyclomatic, summary.cyclomatic.as_ref().map(distribution)),
        (Metric::Cognitive, summary.cognitive.as_ref().map(distribution)),
        (Metric::Cbo, summary.cbo.as_ref().map(distribution)),
        (Metric::Lcom, summary.lcom4.as_ref().map(distribution)),
        (
            Metric::Duplication,
            summary.duplication.as_ref().map(|it| {
                let blocks = count(it.blocks, "bloco", "blocos");
                format!("{}% das linhas, {blocks}", decimal(it.percent))
            }),
        ),
        (
            Metric::CircularDependencies,
            summary.circular_dependencies.as_ref().map(|it| {
                let cycles = match it.groups {
                    0 => "nenhuma".to_owned(),
                    groups => {
                        let modules = count(it.modules, "módulo", "módulos");
                        format!("{} com {modules}", count(groups, "ciclo", "ciclos"))
                    }
                };
                match it.type_only_groups {
                    0 => cycles,
                    types => format!("{cycles}, mais {types} só entre tipos"),
                }
            }),
        ),
        (
            Metric::Coupling,
            summary
                .coupling
                .as_ref()
                .map(|it| format!("média de {} dependências por módulo", decimal(it.average))),
        ),
        (Metric::Nesting, summary.nesting.as_ref().map(distribution)),
        (
            Metric::DeadCode,
            summary.dead_code.as_ref().map(|it| {
                let certain = count(it.certain, "certa", "certas");
                format!("{certain}, {}", count(it.suspect, "suspeita", "suspeitas"))
            }),
        ),
        (Metric::Findings, summary.findings.as_ref().map(severities)),
    ];
    for (metric, value) in rows {
        if let Some(value) = value {
            // `{:<width$}` conta caracteres, então os acentos não desalinham a coluna.
            let _ = writeln!(text, "  {:<30}{value}", metric.label());
        }
    }
    let _ = writeln!(text, "\nOcorrências: {}", severities(&summary.issues));
    let _ = write!(output, "{text}");
}

fn distribution(values: &Distribution<'_>) -> String {
    if values.count == 0 {
        return "não se aplica".to_owned();
    }
    let excess = match values.above_limit {
        0 => "nenhuma".to_owned(),
        excess => thousands(excess as u64),
    };
    let average = decimal(values.average);
    format!("média {average}, máximo {}, {excess} acima de {}", values.max, values.limit)
}

fn severities(counts: &SeverityCount) -> String {
    format!(
        "{}, {}, {}",
        count(counts.error, "erro", "erros"),
        count(counts.warning, "aviso", "avisos"),
        count(counts.info, "informação", "informações")
    )
}

fn count(value: usize, one: &str, many: &str) -> String {
    format!("{} {}", thousands(value as u64), if value == 1 { one } else { many })
}

pub fn duration(duration: Duration) -> String {
    if duration.as_millis() < 1000 {
        format!("{} ms", duration.as_millis())
    } else {
        format!("{:.2} s", duration.as_secs_f64()).replace('.', ",")
    }
}

/// Uma casa decimal, com vírgula.
fn decimal(value: f64) -> String {
    format!("{value:.1}").replace('.', ",")
}

/// Separa os milhares com ponto.
fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push('.');
        }
        text.push(digit);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_brazilian_conventions() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000), "1.000");
        assert_eq!(thousands(1_234_567), "1.234.567");
        assert_eq!(decimal(2.449), "2,4");
        assert_eq!(count(1, "erro", "erros"), "1 erro");
        assert_eq!(count(1_200, "erro", "erros"), "1.200 erros");
        assert_eq!(duration(Duration::from_millis(132)), "132 ms");
        assert_eq!(duration(Duration::from_millis(1_234)), "1,23 s");
    }
}
