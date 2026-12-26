//! Do resultado da análise aos arquivos de relatório.

pub mod html;
pub mod json;
mod model;

pub use model::*;

use std::fs;
use std::path::{Path, PathBuf};

use clap::ValueEnum;

use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Html,
    Json,
}

impl Format {
    fn file_name(self) -> &'static str {
        match self {
            Format::Html => "rsonar-report.html",
            Format::Json => "rsonar-report.json",
        }
    }
}

/// Grava o relatório em `directory`, criando-o se preciso, e devolve o caminho do arquivo.
///
/// `root` é a raiz do projeto analisado, de onde o HTML tira os trechos de código que exibe.
pub fn write(
    report: &Report<'_>,
    format: Format,
    root: &Path,
    directory: &Path,
) -> Result<PathBuf, Error> {
    let path = directory.join(format.file_name());
    let content = match format {
        Format::Html => html::render(report, root),
        Format::Json => json::render(report),
    };
    fs::create_dir_all(directory).and_then(|()| fs::write(&path, content)).map_err(|error| {
        Error::new(format!("não foi possível gravar {}: {error}", path.display()))
    })?;
    Ok(path)
}
