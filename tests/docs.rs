//! A documentação é conferida contra o código: exemplos, valores padrão, opções, regras e links.

mod common;

use std::path::Path;
use std::process::Command;

use common::{Analyzed, sample};
use rsonar::config::Config;
use rsonar::diagnostics::{Metric, RULES};

const DOCUMENTS: [&str; 3] = ["README.md", "docs/metricas.md", "docs/regras.md"];

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap().replace("\r\n", "\n")
}

/// Blocos de código de um documento: (linguagem, conteúdo).
fn code_blocks(document: &str) -> Vec<(&str, &str)> {
    document.split("```").skip(1).step_by(2).filter_map(|block| block.split_once('\n')).collect()
}

#[test]
fn configuration_examples_are_valid() {
    let mut examples = 0;
    for document in DOCUMENTS.map(read) {
        for (_, text) in code_blocks(&document).iter().filter(|(language, _)| *language == "toml") {
            if let Err(error) = Config::parse(text) {
                panic!("{error}\n{text}");
            }
            examples += 1;
        }
    }
    assert!(examples >= 2);
}

#[test]
fn the_readme_lists_the_default_configuration() {
    let readme = read("README.md");
    let blocks = code_blocks(&readme);
    let (_, text) = blocks.iter().find(|(language, _)| *language == "toml").unwrap();
    let default = format!("{:#?}", Config::default());
    assert_eq!(format!("{:#?}", Config::parse(text).unwrap()), default);

    // Uma chave esquecida teria o valor padrão e passaria despercebida acima.
    let fields = default.lines().filter_map(|line| line.trim().split_once(": "));
    for (name, _) in fields {
        let is_documented =
            text.contains(&format!("{name} =")) || text.contains(&format!("[{name}]"));
        assert!(is_documented, "falta `{name}` na configuração do README");
    }
}

#[test]
fn every_option_and_metric_is_in_the_readme() {
    let readme = read("README.md");
    let help = Command::new(env!("CARGO_BIN_EXE_rsonar")).args(["analyze", "--help"]).output();
    let help = String::from_utf8(help.unwrap().stdout).unwrap();
    for option in help.split_whitespace().filter(|word| word.starts_with("--")) {
        let option = option.trim_end_matches(',');
        assert!(readme.contains(option), "falta {option} no README");
    }
    for metric in Metric::ALL {
        assert!(readme.contains(&format!("`{}`", metric.id())), "falta {metric:?} no README");
    }
}

#[test]
fn every_rule_is_documented() {
    let document = read("docs/regras.md");
    for rule in RULES {
        let row = format!("| `{}` | {} | {} |", rule.id, rule.severity, rule.description);
        assert!(document.contains(&row), "falta em docs/regras.md:\n{row}");
    }
    let rows = document.lines().filter(|line| line.starts_with("| `")).count();
    assert_eq!(rows, RULES.len(), "docs/regras.md descreve regras que não existem");

    let findings = RULES.iter().filter(|rule| rule.metrics.contains(&Metric::Findings)).count();
    for document in ["README.md", "docs/metricas.md"] {
        assert!(read(document).contains(&format!("{findings} regras")), "contagem em {document}");
    }
}

/// `// => nome: ciclomática 6, cognitiva 6, aninhamento 2`
#[test]
fn examples_have_the_documented_values() {
    let document = read("docs/metricas.md");
    let mut checked = 0;
    for (language, code) in code_blocks(&document) {
        let mut expectations =
            code.lines().filter_map(|line| line.strip_prefix("// => ")).peekable();
        if expectations.peek().is_none() {
            continue;
        }
        let project = sample(&[(&format!("exemplo.{language}"), code)]);
        for expectation in expectations {
            let (name, values) = expectation.split_once(": ").unwrap();
            for value in values.split(", ") {
                let (metric, expected) = value.split_once(' ').unwrap();
                assert_eq!(measured(&project, name, metric).to_string(), expected, "{expectation}");
                checked += 1;
            }
        }
    }
    assert!(checked >= 20, "só {checked} valores conferidos");
}

fn measured(project: &Analyzed, name: &str, metric: &str) -> u32 {
    match metric {
        "ciclomática" => project.complexity(name).0,
        "cognitiva" => project.complexity(name).1,
        "aninhamento" => project.complexity(name).2,
        "CBO" => project.class(name).dependencies.as_ref().unwrap().len() as u32,
        "LCOM4" => project.class(name).cohesion.as_ref().unwrap().lcom4(),
        other => panic!("métrica desconhecida: {other}"),
    }
}

#[test]
fn links_between_documents_work() {
    for path in DOCUMENTS {
        let document = read(path);
        let directory = root().join(path).parent().unwrap().to_owned();
        let links = document.split("](").skip(1).filter_map(|rest| rest.split(')').next());
        for link in links.filter(|link| !link.starts_with("http")) {
            let (target, anchor) = link.split_once('#').unwrap_or((link, ""));
            let file = if target.is_empty() { root().join(path) } else { directory.join(target) };
            assert!(file.exists(), "{path}: {link} não existe");
            if !anchor.is_empty() {
                let target = std::fs::read_to_string(&file).unwrap();
                let mut headings = target.lines().filter(|line| line.starts_with('#'));
                assert!(
                    headings.any(|heading| slug(heading) == anchor),
                    "{path}: não há título para {link}"
                );
            }
        }
    }
}

/// A âncora que o GitHub gera para um título.
fn slug(heading: &str) -> String {
    heading
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .chars()
        .filter(|it| it.is_alphanumeric() || matches!(it, ' ' | '-' | '_'))
        .map(|it| if it == ' ' { '-' } else { it })
        .collect()
}
