//! Relatório HTML autocontido.
//!
//! Estilo, script e dados vão embutidos em um único arquivo, que não faz nenhuma requisição: a
//! política de segurança declarada no próprio documento proíbe qualquer recurso externo.

mod excerpts;

use std::path::Path;

use serde::Serialize;

use self::excerpts::{Excerpt, read_excerpts};
use super::Report;

const TEMPLATE: &str = include_str!("template.html");
const STYLE: &str = include_str!("style.css");
const SCRIPT: &str = include_str!("app.js");

/// Linhas de código mostradas para cada bloco duplicado.
const BLOCK_LINES: u32 = 30;

/// O modelo do relatório, acrescido do código que a página exibe.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Page<'a> {
    #[serde(flatten)]
    report: &'a Report<'a>,
    /// Primeira linha de cada ocorrência, na ordem de `issues`.
    issue_code: Vec<Option<String>>,
    /// Início de cada bloco duplicado, na ordem de `duplicatedBlocks`.
    block_code: Vec<Option<String>>,
}

pub fn render(report: &Report<'_>, root: &Path) -> Vec<u8> {
    let issues = report
        .issues
        .iter()
        .map(|issue| Excerpt { file: issue.file, line: issue.line, end_line: issue.line })
        .collect();
    let blocks = report
        .duplicated_blocks
        .iter()
        .filter_map(|block| block.occurrences.first())
        .map(|first| Excerpt {
            file: first.file,
            line: first.line,
            end_line: first.end_line.min(first.line + BLOCK_LINES - 1),
        })
        .collect();
    let page = Page {
        report,
        issue_code: read_excerpts(root, issues),
        block_code: read_excerpts(root, blocks),
    };
    let data = serde_json::to_string(&page).expect("o modelo do relatório é serializável");

    // `</script>` dentro de uma string encerraria o elemento antes da hora.
    let data = data.replace('<', "\\u003c");
    fill(
        TEMPLATE,
        &[
            ("title", &escape(report.project)),
            ("style", STYLE),
            ("data", &data),
            ("script", SCRIPT),
        ],
    )
    .into_bytes()
}

/// Substitui cada `{{nome}}` do modelo, uma vez e em ordem. O conteúdo inserido não é reexaminado.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let size = template.len() + values.iter().map(|(_, value)| value.len()).sum::<usize>();
    let mut page = String::with_capacity(size);
    let mut rest = template;
    for (name, value) in values {
        let marker = format!("{{{{{name}}}}}");
        let (before, after) = rest.split_once(&marker).expect("marcador ausente no modelo HTML");
        page.push_str(before);
        page.push_str(value);
        rest = after;
    }
    page.push_str(rest);
    page
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_has_every_marker_in_order() {
        let values = [("title", "T"), ("style", "S"), ("data", "D"), ("script", "J")];
        let page = fill(TEMPLATE, &values);
        assert!(!page.contains("{{"), "sobrou um marcador no modelo");
    }

    #[test]
    fn inserted_content_is_not_expanded_again() {
        assert_eq!(fill("{{a}}-{{b}}", &[("a", "{{b}}"), ("b", "2")]), "{{b}}-2");
    }

    #[test]
    fn assets_do_not_reference_anything_external() {
        for asset in [TEMPLATE, STYLE, SCRIPT] {
            for forbidden in ["http://", "https://", "@import", "fetch(", "XMLHttpRequest", "url("]
            {
                assert!(!asset.contains(forbidden), "o relatório referencia {forbidden}");
            }
        }
    }

    #[test]
    fn the_script_never_builds_html_from_strings() {
        // Nomes de arquivos e trechos de código vêm do projeto analisado e não são confiáveis.
        for forbidden in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write"] {
            assert!(!SCRIPT.contains(forbidden), "o script usa {forbidden}");
        }
    }

    #[test]
    fn escapes_the_title() {
        assert_eq!(escape("<b>\"a\" & b"), "&lt;b&gt;&quot;a&quot; &amp; b");
    }
}
