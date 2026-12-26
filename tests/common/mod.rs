//! Apoio aos testes de integração.
#![allow(dead_code, reason = "cada arquivo de teste usa uma parte destas funções")]

use std::path::{Path, PathBuf};

use rsonar::analysis::{self, Analysis, ClassMetrics, FunctionMetrics, Options};
use rsonar::config::Config;
use rsonar::project::Project;

/// Um projeto já analisado, com consultas pelo que os testes conferem.
pub struct Analyzed {
    pub project: Project,
    pub analysis: Analysis,
}

pub fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

pub fn fixture(name: &str) -> Analyzed {
    analyze(&fixture_path(name))
}

/// Analisa um projeto temporário com estes arquivos: (caminho, conteúdo).
pub fn sample(files: &[(&str, &str)]) -> Analyzed {
    let temp = tempfile::tempdir().unwrap();
    for (path, content) in files {
        let path = temp.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    analyze(temp.path())
}

pub fn analyze(root: &Path) -> Analyzed {
    let config = Config::load(root).unwrap();
    let project = Project::discover(root, &config).unwrap();
    let analysis = analysis::run(&project, &config, Options::default(), &()).unwrap();
    Analyzed { project, analysis }
}

impl Analyzed {
    pub fn function(&self, name: &str) -> &FunctionMetrics {
        let mut functions = self.analysis.files.iter().flat_map(|file| &file.functions);
        functions.find(|function| function.name == name).unwrap_or_else(|| panic!("sem {name}"))
    }

    /// (ciclomática, cognitiva, aninhamento) de uma função.
    pub fn complexity(&self, name: &str) -> (u32, u32, u32) {
        let function = self.function(name);
        (function.cyclomatic.unwrap(), function.cognitive.unwrap(), function.nesting.unwrap().depth)
    }

    pub fn class(&self, name: &str) -> &ClassMetrics {
        let mut classes = self.analysis.files.iter().flat_map(|file| &file.classes);
        classes.find(|class| class.name == name).unwrap_or_else(|| panic!("sem {name}"))
    }

    pub fn path(&self, file: u32) -> &str {
        &self.project.file(file).relative
    }

    /// `arquivo:linha` de cada ocorrência da regra.
    pub fn issues(&self, rule: &str) -> Vec<String> {
        self.analysis
            .issues
            .iter()
            .filter(|rated| rated.issue.rule.id() == rule)
            .map(|rated| format!("{}:{}", self.path(rated.issue.file), rated.issue.location.line))
            .collect()
    }
}
