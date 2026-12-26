//! Apoio aos testes unitários.

use std::path::Path;

use oxc::allocator::Allocator;
use tempfile::TempDir;

use crate::diagnostics::LineIndex;
use crate::parser;
use crate::semantic::FileContext;

/// Projeto temporário criado a partir de pares (caminho, conteúdo).
pub struct TempProject(TempDir);

impl TempProject {
    pub fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::Builder::new().prefix("rsonar").tempdir().unwrap();
        for (path, content) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        Self(dir)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

/// Lê `source` como se fosse o arquivo `name` e entrega o contexto completo, com semântica e
/// tokens. Falha se houver erro de sintaxe: um teste com código inválido estaria medindo nada.
pub fn with_context<R>(name: &str, source: &str, test: impl FnOnce(&FileContext<'_>) -> R) -> R {
    let allocator = Allocator::default();
    let lines = LineIndex::new(source);
    let parsed = parser::parse(&allocator, source, Path::new(name), true);
    let errors = parser::errors(&parsed.diagnostics, source, &lines);
    assert!(errors.is_empty(), "código de teste inválido: {errors:?}\n{source}");
    let program = allocator.alloc(parsed.program);
    let mut ctx =
        FileContext::new(0, source, &lines, program, &parsed.module_record, &parsed.tokens);
    ctx.build_semantic();
    test(&ctx)
}
