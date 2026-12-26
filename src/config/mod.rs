//! Configuração opcional lida de `.rsonar.toml`, na raiz do projeto analisado.

mod matcher;

pub use matcher::PathMatcher;

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::Error;
use crate::diagnostics::{RULES, RuleId, Severity};

pub const FILE_NAME: &str = ".rsonar.toml";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub project: ProjectConfig,
    pub files: FilesConfig,
    pub limits: Limits,
    pub duplication: DuplicationConfig,
    /// Severidade por regra; `off` desliga a regra.
    pub severity: BTreeMap<String, RuleLevel>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectConfig {
    /// Nome exibido no relatório. Sem ele, vale o `name` do package.json ou o nome do diretório.
    pub name: Option<String>,
    /// Pontos de entrada, somados aos detectados automaticamente.
    pub entry_points: Vec<String>,
    /// Caminhos que são código de produção mesmo que casem com `tests`.
    pub production: Vec<String>,
    /// Caminhos considerados código de teste.
    pub tests: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilesConfig {
    pub extensions: Vec<String>,
    /// Diretórios ignorados. Definir esta chave substitui a lista padrão.
    pub ignore_dirs: Vec<String>,
    /// Diretórios ignorados além dos de `ignore_dirs`.
    pub extra_ignore_dirs: Vec<String>,
    /// Arquivos ignorados. Definir esta chave substitui a lista padrão.
    pub ignore_files: Vec<String>,
    /// Arquivos ignorados além dos de `ignore_files`.
    pub extra_ignore_files: Vec<String>,
    pub respect_gitignore: bool,
}

/// Valores máximos aceitos; uma ocorrência é gerada quando o valor medido é maior.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub cyclomatic: u32,
    pub cognitive: u32,
    pub nesting: u32,
    pub cbo: u32,
    pub lcom4: u32,
    pub efferent_coupling: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DuplicationConfig {
    pub min_tokens: usize,
    pub min_lines: u32,
    /// Trata todas as strings como iguais entre si, e todos os números também.
    pub ignore_literals: bool,
    /// Trata todos os nomes de variáveis locais e parâmetros como iguais.
    pub ignore_local_names: bool,
    pub include_tests: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleLevel {
    Off,
    Info,
    Warning,
    Error,
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|&value| value.to_owned()).collect()
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            name: None,
            entry_points: Vec::new(),
            production: Vec::new(),
            tests: strings(&[
                "test",
                "tests",
                "__tests__",
                "__mocks__",
                "__fixtures__",
                "e2e",
                "cypress",
                "*.test.*",
                "*.spec.*",
                "*.cy.*",
                "*.e2e.*",
            ]),
        }
    }
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self {
            extensions: strings(&["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"]),
            ignore_dirs: strings(&[
                "node_modules",
                "bower_components",
                "dist",
                "build",
                "out",
                "coverage",
                "vendor",
                ".git",
                // Demais diretórios ocultos: .next, .nuxt, .cache, .yarn...
                ".*",
            ]),
            extra_ignore_dirs: Vec::new(),
            ignore_files: strings(&[
                "*.min.js",
                "*.min.mjs",
                "*.min.cjs",
                "*.bundle.js",
                "*.umd.js",
                "*.d.ts",
                "*.d.mts",
                "*.d.cts",
                ".pnp.*",
            ]),
            extra_ignore_files: Vec::new(),
            respect_gitignore: true,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self { cyclomatic: 10, cognitive: 15, nesting: 4, cbo: 14, lcom4: 1, efferent_coupling: 20 }
    }
}

impl Default for DuplicationConfig {
    fn default() -> Self {
        Self {
            min_tokens: 100,
            min_lines: 10,
            ignore_literals: true,
            ignore_local_names: true,
            include_tests: false,
        }
    }
}

impl Config {
    /// Lê a configuração do projeto, ou devolve a padrão se o arquivo não existir.
    pub fn load(root: &Path) -> Result<Self, Error> {
        let path = root.join(FILE_NAME);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text)
                .map_err(|error| Error::new(format!("{}: {error}", path.display()))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(Error::new(format!("{}: {error}", path.display()))),
        }
    }

    pub fn parse(text: &str) -> Result<Self, Error> {
        let config: Self = toml::from_str(text).map_err(|error| Error::new(error.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), Error> {
        for id in self.severity.keys() {
            if !RULES.iter().any(|rule| rule.id == id) {
                let known: Vec<_> = RULES.iter().map(|rule| rule.id).collect();
                return Err(Error::new(format!(
                    "regra desconhecida em [severity]: \"{id}\". Regras disponíveis: {}",
                    known.join(", ")
                )));
            }
        }
        // Com menos do que isso, qualquer expressão comum viraria "duplicação".
        if self.duplication.min_tokens < 20 {
            return Err(Error::new("duplication.min_tokens deve ser pelo menos 20"));
        }
        if self.files.extensions.is_empty() {
            return Err(Error::new("files.extensions não pode ser vazio"));
        }
        Ok(())
    }

    /// Severidade definida pelo usuário para a regra, se houver.
    pub fn level(&self, rule: RuleId) -> Option<RuleLevel> {
        self.severity.get(rule.id()).copied()
    }
}

impl RuleLevel {
    pub fn severity(self) -> Option<Severity> {
        match self {
            RuleLevel::Off => None,
            RuleLevel::Info => Some(Severity::Info),
            RuleLevel::Warning => Some(Severity::Warning),
            RuleLevel::Error => Some(Severity::Error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_means_defaults() {
        let config = Config::parse("").unwrap();
        assert_eq!(config.limits.cyclomatic, 10);
        assert_eq!(config.limits.cognitive, 15);
        assert_eq!(config.duplication.min_tokens, 100);
        assert!(config.files.ignore_dirs.contains(&"node_modules".to_owned()));
    }

    #[test]
    fn overrides_only_what_is_set() {
        let config = Config::parse(
            r#"
            [project]
            entry_points = ["src/cli.ts"]
            [limits]
            nesting = 2
            [files]
            extra_ignore_dirs = ["generated"]
            [severity]
            loose-equality = "off"
            unused-import = "error"
            "#,
        )
        .unwrap();
        assert_eq!(config.limits.nesting, 2);
        assert_eq!(config.limits.cyclomatic, 10);
        assert_eq!(config.project.entry_points, ["src/cli.ts"]);
        assert!(!config.project.tests.is_empty());
        assert!(config.files.ignore_dirs.contains(&"dist".to_owned()));
        assert_eq!(config.level(RuleId::LooseEquality), Some(RuleLevel::Off));
        assert_eq!(config.level(RuleId::UnusedImport).unwrap().severity(), Some(Severity::Error));
        assert_eq!(config.level(RuleId::UnusedClass), None);
    }

    #[test]
    fn rejects_typos_instead_of_ignoring_them() {
        let error = Config::parse("[limits]\nciclomatica = 3").unwrap_err().to_string();
        assert!(error.contains("ciclomatica"), "{error}");
        let error = Config::parse("[severity]\nunused-imports = \"off\"").unwrap_err().to_string();
        assert!(error.contains("unused-imports") && error.contains("unused-import,"), "{error}");
        assert!(Config::parse("[duplication]\nmin_tokens = 3").is_err());
    }
}
