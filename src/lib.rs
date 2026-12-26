//! Análise estática de qualidade para JavaScript e TypeScript.
//!
//! O pipeline tem quatro etapas, cada uma em seu módulo:
//!
//! 1. [`project`] descobre os arquivos.
//! 2. [`analysis`] lê cada arquivo uma única vez, em paralelo, e extrai dele tudo o que as métricas
//!    precisam. A AST é descartada em seguida.
//! 3. [`analysis`] cruza os fatos extraídos: grafo de dependências, duplicação e exportações.
//! 4. [`report`] monta o modelo de resultados e o grava em JSON ou HTML.

pub mod analysis;
pub mod cli;
pub mod config;
pub mod diagnostics;
pub mod graph;
pub mod parser;
pub mod project;
pub mod report;
pub mod semantic;

#[cfg(test)]
mod testing;

use std::fmt;

/// Erro que impede a análise, já com a mensagem para o usuário.
///
/// Problemas em arquivos individuais não passam por aqui: eles entram no relatório.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}
