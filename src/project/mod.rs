//! Descoberta dos arquivos do projeto.

mod entry_points;

pub use entry_points::{EntryPoints, source_stems};

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;

use ignore::{DirEntry, WalkBuilder, WalkState};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

use crate::Error;
use crate::config::{Config, PathMatcher};
use crate::diagnostics::FileId;

/// Extensões que o rsonar não analisa, mas cujos imports contam como uso.
const HOST_EXTENSIONS: [&str; 5] = ["vue", "svelte", "astro", "mdx", "html"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Production,
    Test,
}

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: PathBuf,
    /// Caminho relativo à raiz, sempre com `/`.
    pub relative: String,
    pub scope: Scope,
}

impl SourceFile {
    /// Diretório do arquivo, relativo à raiz.
    pub fn dir(&self) -> &str {
        parent(&self.relative)
    }
}

/// Um package.json do projeto.
#[derive(Debug, Clone)]
pub struct Manifest {
    /// Diretório do pacote relativo à raiz; vazio para a própria raiz.
    pub dir: String,
    pub json: serde_json::Value,
}

#[derive(Debug)]
pub struct Project {
    /// Raiz canônica: o resolvedor de módulos também devolve caminhos canônicos.
    pub root: PathBuf,
    pub name: String,
    /// Arquivos em ordem de caminho. A posição é o [`FileId`].
    pub files: Vec<SourceFile>,
    pub manifests: Vec<Manifest>,
    /// Se há algum tsconfig.json no projeto.
    pub has_tsconfig: bool,
    /// Se há links simbólicos. A varredura não os segue, mas um import pode passar por eles.
    pub has_symlinks: bool,
    /// Arquivos de `HOST_EXTENSIONS`.
    pub hosts: Vec<PathBuf>,
    /// Entradas que não puderam ser lidas durante a varredura.
    pub warnings: Vec<String>,
    /// Extensões analisadas, com as de TypeScript primeiro, como na resolução do compilador.
    extensions: Vec<String>,
    by_path: FxHashMap<PathBuf, FileId>,
}

enum Found {
    Source(PathBuf, String),
    Manifest(PathBuf, String),
    Tsconfig,
    Symlink,
    Host(PathBuf),
    Warning(String),
}

impl Project {
    pub fn discover(path: &Path, config: &Config) -> Result<Self, Error> {
        let root = canonical(path).map_err(|error| {
            Error::new(format!("não foi possível abrir {}: {error}", path.display()))
        })?;
        if !root.is_dir() {
            return Err(Error::new(format!("{} não é um diretório", path.display())));
        }

        let files_config = &config.files;
        let ignore_dirs = PathMatcher::new(
            files_config.ignore_dirs.iter().chain(&files_config.extra_ignore_dirs),
        )?;
        let ignore_files = Arc::new(PathMatcher::new(
            files_config.ignore_files.iter().chain(&files_config.extra_ignore_files),
        )?);
        let extensions: Arc<FxHashSet<String>> = Arc::new(extensions(config).into_iter().collect());

        let mut walker = WalkBuilder::new(&root);
        walker
            // Entradas ocultas são decididas por `ignore_dirs` e `ignore_files`.
            .hidden(false)
            .git_ignore(files_config.respect_gitignore)
            .git_global(files_config.respect_gitignore)
            .git_exclude(files_config.respect_gitignore)
            .parents(files_config.respect_gitignore)
            // Arquivos `.ignore` são uma convenção de ferramentas de busca, não do projeto.
            .ignore(false)
            .require_git(false)
            .threads(rayon::current_num_threads());
        let walk_root = root.clone();
        walker.filter_entry(move |entry| {
            entry.depth() == 0
                || !entry.file_type().is_some_and(|kind| kind.is_dir())
                || !ignore_dirs.is_match(&relative(&walk_root, entry.path()))
        });

        let (sender, receiver) = mpsc::channel();
        walker.build_parallel().run(|| {
            let sender = sender.clone();
            let root = root.clone();
            let ignore_files = Arc::clone(&ignore_files);
            let extensions = Arc::clone(&extensions);
            Box::new(move |entry| {
                let found = match entry {
                    Ok(entry) => classify(&root, &entry, &ignore_files, &extensions),
                    Err(error) => Some(Found::Warning(error.to_string())),
                };
                if let Some(found) = found {
                    // O receptor vive até o fim da varredura.
                    let _ = sender.send(found);
                }
                WalkState::Continue
            })
        });
        drop(sender);

        Self::from_found(root, receiver.into_iter(), config)
    }

    fn from_found(
        root: PathBuf,
        found: impl Iterator<Item = Found>,
        config: &Config,
    ) -> Result<Self, Error> {
        let tests = PathMatcher::new(&config.project.tests)?;
        let production = PathMatcher::new(&config.project.production)?;

        let mut files = Vec::new();
        let mut manifests = Vec::new();
        let (mut has_tsconfig, mut has_symlinks) = (false, false);
        let mut hosts = Vec::new();
        let mut warnings = Vec::new();
        for item in found {
            match item {
                Found::Source(path, relative) => {
                    let is_test = tests.is_match(&relative) && !production.is_match(&relative);
                    let scope = if is_test { Scope::Test } else { Scope::Production };
                    files.push(SourceFile { path, relative, scope });
                }
                Found::Manifest(path, relative) => manifests.push((path, relative)),
                Found::Tsconfig => has_tsconfig = true,
                Found::Symlink => has_symlinks = true,
                Found::Host(path) => hosts.push(path),
                Found::Warning(warning) => warnings.push(warning),
            }
        }
        let mut manifests: Vec<Manifest> = manifests
            .into_par_iter()
            .filter_map(|(path, relative)| {
                // Um package.json inválido só reduz as pistas sobre pontos de entrada.
                let json = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
                let dir = relative.trim_end_matches("package.json").trim_end_matches('/');
                Some(Manifest { dir: dir.to_owned(), json })
            })
            .collect();
        // A varredura é paralela; a ordenação torna a análise determinística.
        files.sort_unstable_by(|a, b| a.relative.cmp(&b.relative));
        manifests.sort_unstable_by(|a, b| a.dir.cmp(&b.dir));
        hosts.sort_unstable();
        warnings.sort_unstable();

        let by_path =
            files.iter().enumerate().map(|(id, file)| (file.path.clone(), id as FileId)).collect();
        let name = project_name(&root, &manifests, config);
        let mut extensions = extensions(config);
        extensions.sort_by_key(|extension| !extension.contains("ts"));
        Ok(Self {
            root,
            name,
            files,
            manifests,
            has_tsconfig,
            has_symlinks,
            hosts,
            warnings,
            extensions,
            by_path,
        })
    }

    pub fn file(&self, id: FileId) -> &SourceFile {
        &self.files[id as usize]
    }

    /// Arquivo do projeto com este caminho absoluto e canônico.
    pub fn find(&self, path: &Path) -> Option<FileId> {
        self.by_path.get(path).copied()
    }

    /// Arquivo do projeto com este caminho relativo à raiz.
    pub fn find_relative(&self, relative: &str) -> Option<FileId> {
        let index = self.files.binary_search_by(|file| file.relative.as_str().cmp(relative));
        index.ok().map(|index| index as FileId)
    }

    /// Arquivos dentro de um diretório relativo à raiz, em qualquer nível.
    pub fn files_in(&self, dir: &str) -> impl Iterator<Item = FileId> + use<'_> {
        let prefix = if dir.is_empty() { String::new() } else { format!("{dir}/") };
        // Os caminhos estão em ordem, então os de um mesmo diretório são vizinhos.
        let first = self.files.partition_point(|file| file.relative < prefix);
        let inside =
            self.files[first..].iter().take_while(move |file| file.relative.starts_with(&prefix));
        inside.enumerate().map(move |(index, _)| (first + index) as FileId)
    }

    /// Arquivo-fonte de um caminho sem extensão: `base.ts`, `base.js`, `base/index.ts`...
    pub fn find_source(&self, base: &str) -> Option<FileId> {
        self.find_file(base).or_else(|| self.find_file(&join(base, "index")))
    }

    /// O arquivo com este caminho, com ou sem uma das extensões analisadas.
    pub fn find_file(&self, path: &str) -> Option<FileId> {
        self.find_relative(path).or_else(|| {
            self.extensions.iter().find_map(|ext| self.find_relative(&format!("{path}.{ext}")))
        })
    }

    /// Caminho relativo à raiz, sempre com `/`.
    pub fn relative(&self, path: &Path) -> String {
        relative(&self.root, path)
    }
}

/// Extensões analisadas, sem o ponto inicial.
fn extensions(config: &Config) -> Vec<String> {
    config.files.extensions.iter().map(|ext| ext.trim_start_matches('.').to_owned()).collect()
}

fn classify(
    root: &Path,
    entry: &DirEntry,
    ignore_files: &PathMatcher,
    extensions: &FxHashSet<String>,
) -> Option<Found> {
    let kind = entry.file_type()?;
    if !kind.is_file() {
        return kind.is_symlink().then_some(Found::Symlink);
    }
    let path = entry.path();
    let relative = relative(root, path);
    if ignore_files.is_match(&relative) {
        return None;
    }
    if entry.file_name() == "package.json" {
        return Some(Found::Manifest(path.to_path_buf(), relative));
    }
    if entry.file_name() == "tsconfig.json" {
        return Some(Found::Tsconfig);
    }
    let extension = path.extension()?.to_str()?;
    if extensions.contains(extension) {
        Some(Found::Source(path.to_path_buf(), relative))
    } else if HOST_EXTENSIONS.contains(&extension) {
        Some(Found::Host(path.to_path_buf()))
    } else {
        None
    }
}

fn project_name(root: &Path, manifests: &[Manifest], config: &Config) -> String {
    if let Some(name) = &config.project.name {
        return name.clone();
    }
    manifests
        .iter()
        .find(|manifest| manifest.dir.is_empty())
        .and_then(|manifest| manifest.json.get("name")?.as_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| Some(root.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_else(|| root.display().to_string())
}

/// Junta caminhos relativos à raiz, que é o diretório vazio.
pub fn join(dir: &str, path: &str) -> String {
    if dir.is_empty() { path.to_owned() } else { format!("{dir}/{path}") }
}

/// Diretório que contém um caminho relativo à raiz.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// Um caminho escrito em relação a `dir`, agora em relação à raiz. `None` se ele sai do projeto.
pub fn normalize(dir: &str, path: &str) -> Option<String> {
    let mut segments: Vec<&str> = Vec::new();
    for segment in dir.split('/').chain(path.split('/')) {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            _ => segments.push(segment),
        }
    }
    Some(segments.join("/"))
}

fn relative(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path).to_string_lossy();
    if std::path::MAIN_SEPARATOR == '/' {
        relative.into_owned()
    } else {
        relative.replace(std::path::MAIN_SEPARATOR, "/")
    }
}

/// Caminho canônico. No Windows, sem o prefixo `\\?\`, que o resolvedor de módulos não usa.
fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    if cfg!(windows)
        && let Some(stripped) = path.to_str().and_then(|text| text.strip_prefix(r"\\?\"))
        && !stripped.starts_with("UNC\\")
    {
        return Ok(PathBuf::from(stripped));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempProject;

    fn paths(project: &Project) -> Vec<&str> {
        project.files.iter().map(|file| file.relative.as_str()).collect()
    }

    #[test]
    fn finds_supported_files_and_skips_build_output() {
        let temp = TempProject::new(&[
            ("src/a.js", ""),
            ("src/b.jsx", ""),
            ("src/c.ts", ""),
            ("src/d.tsx", ""),
            ("src/e.mjs", ""),
            ("src/f.cjs", ""),
            ("src/types.d.ts", ""),
            ("src/lib.min.js", ""),
            ("src/style.css", ""),
            ("node_modules/x/index.js", ""),
            ("dist/index.js", ""),
            ("build/index.js", ""),
            ("coverage/index.js", ""),
            (".git/hooks/a.js", ""),
            ("packages/a/dist/index.js", ""),
        ]);
        let project = Project::discover(temp.path(), &Config::default()).unwrap();
        assert_eq!(
            paths(&project),
            ["src/a.js", "src/b.jsx", "src/c.ts", "src/d.tsx", "src/e.mjs", "src/f.cjs"]
        );
        assert_eq!(project.find(&project.files[2].path), Some(2));
    }

    #[test]
    fn configuration_overrides_the_defaults() {
        let temp = TempProject::new(&[
            ("src/a.js", ""),
            ("src/gerado/b.js", ""),
            ("dist/c.js", ""),
            ("src/d.ts", ""),
        ]);
        let config =
            Config::parse("[files]\nextensions = [\"js\"]\nignore_dirs = [\"src/gerado\"]\n")
                .unwrap();
        let project = Project::discover(temp.path(), &config).unwrap();
        assert_eq!(paths(&project), ["dist/c.js", "src/a.js"]);
    }

    #[test]
    fn respects_gitignore_unless_told_otherwise() {
        let temp =
            TempProject::new(&[(".gitignore", "gerado/\n"), ("gerado/a.js", ""), ("src/b.js", "")]);
        let project = Project::discover(temp.path(), &Config::default()).unwrap();
        assert_eq!(paths(&project), ["src/b.js"]);
        let config = Config::parse("[files]\nrespect_gitignore = false").unwrap();
        let project = Project::discover(temp.path(), &config).unwrap();
        assert_eq!(paths(&project), ["gerado/a.js", "src/b.js"]);
    }

    #[test]
    fn separates_production_from_tests() {
        let temp = TempProject::new(&[
            ("src/a.ts", ""),
            ("src/a.test.ts", ""),
            ("src/__tests__/b.ts", ""),
            ("tests/c.ts", ""),
            ("src/test/harness.ts", ""),
        ]);
        let config = Config::parse("[project]\nproduction = [\"src/test\"]").unwrap();
        let project = Project::discover(temp.path(), &config).unwrap();
        let production: Vec<_> = project
            .files
            .iter()
            .filter(|file| file.scope == Scope::Production)
            .map(|file| file.relative.as_str())
            .collect();
        assert_eq!(production, ["src/a.ts", "src/test/harness.ts"]);
    }

    #[test]
    fn normalizes_paths_inside_the_project() {
        assert_eq!(normalize("src/a", "./b.js").as_deref(), Some("src/a/b.js"));
        assert_eq!(normalize("src/a", "../..//c/./d").as_deref(), Some("c/d"));
        assert_eq!(normalize("", "./a").as_deref(), Some("a"));
        assert_eq!(normalize("src", "..").as_deref(), Some(""));
        assert_eq!(normalize("src", "../../fora"), None);
    }

    #[test]
    fn lists_the_files_of_a_directory() {
        let temp = TempProject::new(&[
            ("a.js", ""),
            ("src/b.js", ""),
            ("src/c/d.js", ""),
            ("src-antigo/e.js", ""),
            ("srcs.js", ""),
        ]);
        let project = Project::discover(temp.path(), &Config::default()).unwrap();
        let files = |dir: &str| {
            project.files_in(dir).map(|id| project.file(id).relative.as_str()).collect::<Vec<_>>()
        };
        assert_eq!(files("src"), ["src/b.js", "src/c/d.js"]);
        assert_eq!(files("src/c"), ["src/c/d.js"]);
        assert_eq!(files("nada"), [""; 0]);
        assert_eq!(files("").len(), 5);
    }

    #[test]
    fn name_comes_from_the_configuration_then_the_manifest() {
        let temp = TempProject::new(&[("package.json", r#"{"name": "loja"}"#), ("a.js", "")]);
        assert_eq!(Project::discover(temp.path(), &Config::default()).unwrap().name, "loja");
        let config = Config::parse("[project]\nname = \"Loja Web\"").unwrap();
        assert_eq!(Project::discover(temp.path(), &config).unwrap().name, "Loja Web");
    }

    #[test]
    fn rejects_paths_that_are_not_directories() {
        let temp = TempProject::new(&[("a.js", "")]);
        assert!(Project::discover(&temp.path().join("a.js"), &Config::default()).is_err());
        assert!(Project::discover(&temp.path().join("nada"), &Config::default()).is_err());
    }
}
