//! Parsing de JavaScript e TypeScript com o Oxc.

use std::path::Path;

use oxc::allocator::Allocator;
use oxc::diagnostics::OxcDiagnostic;
use oxc::parser::config::RuntimeParserConfig;
use oxc::parser::{ParseOptions, Parser, ParserReturn};
use oxc::span::{SourceType, Span};

use crate::diagnostics::{LineIndex, Location};

/// Um erro que impediu a leitura, total ou parcial, de um arquivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub location: Location,
}

/// Analisa um arquivo. Os tokens só são guardados quando a detecção de duplicação precisa deles.
pub fn parse<'a>(
    allocator: &'a Allocator,
    source: &'a str,
    path: &Path,
    collect_tokens: bool,
) -> ParserReturn<'a> {
    Parser::new(allocator, source, source_type(path))
        .with_options(ParseOptions {
            // Válido no nível superior de um módulo CommonJS.
            allow_return_outside_function: true,
            // `(a)` e `a` são equivalentes para todas as métricas.
            preserve_parens: false,
            ..ParseOptions::default()
        })
        .with_config(RuntimeParserConfig::new(collect_tokens))
        .parse()
}

/// Linguagem de um arquivo pela extensão.
///
/// `.js` e `.ts` ficam como "unambiguous": o Oxc decide entre módulo e script pelo conteúdo.
fn source_type(path: &Path) -> SourceType {
    let source_type =
        SourceType::from_path(path).unwrap_or_else(|_| SourceType::unambiguous().with_jsx(true));
    if source_type.is_javascript() {
        // É comum haver JSX em arquivos .js, e em JavaScript isso não cria ambiguidade.
        source_type.with_jsx(true)
    } else {
        source_type
    }
}

/// Converte os diagnósticos do Oxc, descartando os que não são erros.
pub fn errors(diagnostics: &[OxcDiagnostic], source: &str, lines: &LineIndex) -> Vec<ParseError> {
    diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == oxc::diagnostics::Severity::Error)
        .map(|diagnostic| ParseError {
            message: diagnostic.message.to_string(),
            location: diagnostic.labels.first().map_or(Location::FILE, |label| {
                let start = (label.offset() as usize).min(source.len());
                let end = (start + label.len() as usize).min(source.len());
                lines.location(source, Span::new(start as u32, end as u32))
            }),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_errors(name: &str, source: &str) -> Vec<ParseError> {
        let allocator = Allocator::default();
        let parsed = parse(&allocator, source, Path::new(name), false);
        errors(&parsed.diagnostics, source, &LineIndex::new(source))
    }

    #[test]
    fn accepts_each_supported_language() {
        let valid = [
            ("a.js", "const f = () => <b>{1}</b>; await f();"),
            ("a.jsx", "export const A = () => <><b/></>;"),
            ("a.ts", "const x = <T,>(a: T): a is T & {} => !!a; enum E { A }"),
            ("a.tsx", "const A = <T,>(p: { a: T }) => <B<T> a={p.a}/>;"),
            ("a.mjs", "import a from 'a'; await a();"),
            ("a.cjs", "const a = require('a'); if (!a) return; module.exports = a;"),
            ("a.mts", "import type { A } from './a.mjs'; export type { A };"),
            ("a.cts", "import a = require('a'); export = a;"),
            ("a.js", "with (a) { b = 010 }"),
        ];
        for (name, source) in valid {
            assert_eq!(parse_errors(name, source), [], "{name}: {source}");
        }
    }

    #[test]
    fn typescript_syntax_is_an_error_in_javascript() {
        assert!(!parse_errors("a.js", "let a: number = 1;").is_empty());
        assert!(!parse_errors("a.ts", "const a = <b>texto</b>;").is_empty());
    }

    #[test]
    fn errors_point_to_the_source() {
        let errors = parse_errors("a.js", "let a = 1;\nlet b = ;\n");
        assert_eq!(errors.len(), 1);
        assert_eq!((errors[0].location.line, errors[0].location.column), (2, 9));
        assert!(!errors[0].message.is_empty());
    }
}
