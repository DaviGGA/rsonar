//! Tudo o que os analisadores de arquivo compartilham: AST, símbolos e posições.

mod classes;
pub mod flow;
mod functions;
mod imports;
pub mod usage;

pub use classes::{ClassInfo, collect_classes};
pub use functions::{FunctionInfo, FunctionKind, PerFunction, SelfReference, collect_functions};
pub use imports::{Import, ImportedName, Imports, require_specifier};

use oxc::ast::ast::Program;
use oxc::parser::Token;
use oxc::semantic::{Semantic, SemanticBuilder};
use oxc::span::Span;
use oxc::syntax::module_record::ModuleRecord;

use crate::diagnostics::{FileId, Issue, LineIndex, Location, RuleId};

/// Um arquivo já lido, visto por todos os analisadores.
pub struct FileContext<'a> {
    pub id: FileId,
    pub source: &'a str,
    pub lines: &'a LineIndex,
    pub program: &'a Program<'a>,
    pub record: &'a ModuleRecord<'a>,
    /// Vazio quando a duplicação não foi pedida.
    pub tokens: &'a [Token],
    semantic: Option<Semantic<'a>>,
}

impl<'a> FileContext<'a> {
    pub fn new(
        id: FileId,
        source: &'a str,
        lines: &'a LineIndex,
        program: &'a Program<'a>,
        record: &'a ModuleRecord<'a>,
        tokens: &'a [Token],
    ) -> Self {
        Self { id, source, lines, program, record, tokens, semantic: None }
    }

    /// Resolve escopos, símbolos e referências. Custa quase tanto quanto o parsing, então só é
    /// feito quando alguma métrica selecionada precisa.
    pub fn build_semantic(&mut self) {
        let result = SemanticBuilder::new().with_build_nodes(true).build(self.program);
        self.semantic = Some(result.semantic);
    }

    /// # Panics
    ///
    /// Se [`FileContext::build_semantic`] não foi chamado, o que é um erro de programação no
    /// pipeline.
    pub fn semantic(&self) -> &Semantic<'a> {
        self.semantic.as_ref().expect("a análise semântica não foi executada para este arquivo")
    }

    pub fn text(&self, span: Span) -> &'a str {
        span.source_text(self.source)
    }

    pub fn location(&self, span: Span) -> Location {
        self.lines.location(self.source, span)
    }

    pub fn issue(&self, rule: RuleId, span: Span, message: impl Into<String>) -> Issue {
        Issue::new(rule, self.id, self.location(span), message)
    }
}
