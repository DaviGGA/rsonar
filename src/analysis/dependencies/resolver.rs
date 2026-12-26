//! Resolução de especificadores de importação para arquivos do projeto.
//!
//! Quase todo import do projeto é relativo e leva a um arquivo que a varredura já encontrou, então a
//! resposta sai da memória. O disco só é consultado quando há algo a interpretar nele, como os
//! `paths` de um tsconfig.json ou os `exports` de um package.json. Pacotes instalados nem são
//! procurados. Onde o acesso a arquivos é lento, isso é a maior parte do tempo da análise.

use std::path::Path;

use oxc_resolver::{ResolveError, ResolveOptions, Resolver, TsconfigDiscovery};
use rustc_hash::FxHashMap;

use crate::diagnostics::FileId;
use crate::project::{Manifest, Project, join, normalize, parent, source_stems};

/// Em TypeScript com ESM, `./a.js` se refere a `./a.ts`.
const SOURCES_OF: [(&str, &[&str]); 4] = [
    (".js", &[".ts", ".tsx", ".js", ".jsx"]),
    (".jsx", &[".tsx", ".jsx"]),
    (".mjs", &[".mts", ".mjs"]),
    (".cjs", &[".cts", ".cjs"]),
];

/// Campos do package.json que apontam para o módulo principal, em ordem de preferência.
const MAIN_FIELDS: [&str; 3] = ["source", "module", "main"];

/// Resolve imports com as regras do Node.js e do TypeScript.
///
/// Só interessam alvos dentro do projeto: pacotes externos, arquivos que não são código e módulos
/// nativos dão todos `None`.
pub struct ModuleResolver<'p> {
    project: &'p Project,
    /// Ausente se não há nenhum tsconfig.json.
    with_tsconfig: Option<Resolver>,
    without_tsconfig: Resolver,
    /// Se o próprio projeto inclui pacotes instalados.
    has_node_modules: bool,
    manifests: FxHashMap<&'p str, &'p Manifest>,
    packages: FxHashMap<&'p str, Package<'p>>,
}

/// Um pacote do próprio projeto (monorepo).
struct Package<'p> {
    dir: &'p str,
    main: Option<FileId>,
    has_exports: bool,
}

impl<'p> ModuleResolver<'p> {
    pub fn new(project: &'p Project) -> Self {
        let has_node_modules = project
            .files
            .iter()
            .any(|file| file.relative.split('/').any(|it| it == "node_modules"));
        let strings = |values: &[&str]| values.iter().map(|&value| value.to_owned()).collect();
        let options = ResolveOptions {
            extensions: strings(&[
                ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".json",
            ]),
            extension_alias: SOURCES_OF
                .iter()
                .map(|(extension, sources)| ((*extension).to_owned(), strings(sources)))
                .collect(),
            condition_names: strings(&[
                "source", "import", "module", "require", "node", "browser", "default",
            ]),
            main_fields: strings(&MAIN_FIELDS),
            modules: if has_node_modules { strings(&["node_modules"]) } else { Vec::new() },
            ..ResolveOptions::default()
        };
        let without_tsconfig = Resolver::new(options.clone());
        // O tsconfig.json de um monorepo pode estar acima do diretório analisado.
        let has_tsconfig = project.has_tsconfig
            || project.root.ancestors().skip(1).any(|dir| dir.join("tsconfig.json").is_file());
        let with_tsconfig = has_tsconfig.then(|| {
            let tsconfig = Some(TsconfigDiscovery::Auto);
            without_tsconfig.clone_with_options(ResolveOptions { tsconfig, ..options })
        });
        Self {
            project,
            with_tsconfig,
            without_tsconfig,
            has_node_modules,
            manifests: project.manifests.iter().map(|it| (it.dir.as_str(), it)).collect(),
            packages: packages(project),
        }
    }

    /// Arquivo do projeto importado por `from` como `specifier`.
    pub fn resolve(&self, from: FileId, specifier: &str) -> Option<FileId> {
        let file = self.project.file(from);
        self.resolve_from(&file.path, &file.relative, specifier)
    }

    /// Como [`ModuleResolver::resolve`], para um arquivo que o rsonar não analisa.
    pub fn resolve_from(&self, path: &Path, relative: &str, specifier: &str) -> Option<FileId> {
        if specifier.is_empty() || specifier.starts_with("node:") {
            return None;
        }
        if specifier.starts_with('.') {
            let known = self.find_known(parent(relative), specifier);
            // Só por um link simbólico o disco saberia mais do que a varredura.
            if known.is_some() || !self.project.has_symlinks {
                return known;
            }
        }
        // `#nome` vem do campo `imports` do package.json.
        let is_configurable = self.with_tsconfig.is_some() || self.has_node_modules;
        let found = if is_configurable || specifier.starts_with(['.', '#']) {
            self.resolve_on_disk(path, specifier)
        } else {
            None
        };
        found.or_else(|| self.resolve_by_convention(relative, specifier))
    }

    /// Resolve um caminho relativo só com o que a varredura encontrou.
    fn find_known(&self, dir: &str, specifier: &str) -> Option<FileId> {
        // `./a.js?raw` é uma convenção de bundlers.
        let specifier = specifier.split_once('?').map_or(specifier, |(path, _)| path);
        let path = normalize(dir, specifier)?;
        // `.`, `..` e `./a/` só podem ser diretórios, mesmo que exista um arquivo de mesmo nome.
        let is_directory = specifier.ends_with(['.', '/']);
        let file = if is_directory { None } else { self.find_file(&path) };
        file.or_else(|| self.find_directory(&path))
    }

    fn find_file(&self, path: &str) -> Option<FileId> {
        let source = SOURCES_OF.iter().find_map(|(extension, sources)| {
            let stem = path.strip_suffix(extension)?;
            sources.iter().find_map(|source| self.project.find_relative(&format!("{stem}{source}")))
        });
        source.or_else(|| self.project.find_file(path))
    }

    fn find_directory(&self, path: &str) -> Option<FileId> {
        let index = |dir: &str| self.project.find_file(&join(dir, "index"));
        let main = self.manifests.get(path).and_then(|manifest| {
            MAIN_FIELDS.iter().find_map(|field| {
                let main = normalize(path, manifest.json.get(field)?.as_str()?)?;
                self.find_file(&main).or_else(|| index(&main))
            })
        });
        main.or_else(|| index(path))
    }

    fn resolve_on_disk(&self, from: &Path, specifier: &str) -> Option<FileId> {
        let resolution = match &self.with_tsconfig {
            Some(resolver) => match resolver.resolve_file(from, specifier) {
                Err(ResolveError::NotFound(_)) => return None,
                // O tsconfig.json pode não ser legível, por exemplo por estender um pacote que não
                // está instalado.
                other => other.ok(),
            },
            None => None,
        };
        let resolution = match resolution {
            Some(resolution) => resolution,
            None => self.without_tsconfig.resolve(from.parent()?, specifier).ok()?,
        };
        self.project.find(resolution.path())
    }

    /// Alvos que dependem de uma instalação, de uma compilação ou da configuração do bundler, mas
    /// que dá para deduzir pela estrutura do projeto.
    fn resolve_by_convention(&self, from: &str, specifier: &str) -> Option<FileId> {
        // `@/x` e `~/x` apontam, por convenção, para a raiz do código do pacote.
        if let Some(path) = specifier.strip_prefix("@/").or_else(|| specifier.strip_prefix("~/")) {
            let dir = self.package_dir(from);
            return self
                .project
                .find_source(&join(dir, &format!("src/{path}")))
                .or_else(|| self.project.find_source(&join(dir, path)));
        }

        // Pacote do monorepo. De dentro dele, o próprio nome é resolvido pelo campo `exports`, sem
        // precisar de uma instalação.
        let (name, subpath) = split_package(specifier)?;
        let package = self.packages.get(name)?;
        let exported = || {
            let dir = self.project.root.join(package.dir);
            self.project.find(self.without_tsconfig.resolve(dir, specifier).ok()?.path())
        };
        let found = if package.has_exports { exported() } else { None };
        // Sem `exports`, ou se ele aponta para código ainda não compilado.
        found.or_else(|| match subpath {
            None => package.main,
            Some(subpath) => source_stems(subpath)
                .into_iter()
                .chain([format!("src/{subpath}")])
                .find_map(|stem| self.project.find_source(&join(package.dir, &stem))),
        })
    }

    /// Diretório do pacote que contém o arquivo.
    fn package_dir(&self, relative: &str) -> &'p str {
        let mut dir = relative;
        while !dir.is_empty() {
            dir = parent(dir);
            if let Some(manifest) = self.manifests.get(dir) {
                return &manifest.dir;
            }
        }
        ""
    }
}

fn packages(project: &Project) -> FxHashMap<&str, Package<'_>> {
    project
        .manifests
        .iter()
        .filter_map(|manifest| {
            let name = manifest.json.get("name")?.as_str()?;
            let main = manifest
                .main_paths()
                .into_iter()
                .flat_map(source_stems)
                .chain(["src/index", "index", "src/main"].map(str::to_owned))
                .find_map(|stem| project.find_source(&join(&manifest.dir, &stem)));
            let has_exports = manifest.json.get("exports").is_some();
            Some((name, Package { dir: &manifest.dir, main, has_exports }))
        })
        .collect()
}

/// Separa `@escopo/pacote/sub/caminho` em nome do pacote e subcaminho.
fn split_package(specifier: &str) -> Option<(&str, Option<&str>)> {
    if specifier.starts_with(['.', '/', '#']) {
        return None;
    }
    let name_end = if specifier.starts_with('@') {
        let scope_end = specifier.find('/')?;
        specifier[scope_end + 1..].find('/').map(|at| scope_end + 1 + at)
    } else {
        specifier.find('/')
    };
    Some(match name_end {
        Some(end) => (&specifier[..end], Some(&specifier[end + 1..])),
        None => (specifier, None),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::testing::TempProject;

    /// Resolve cada especificador a partir de `from` e confere o caminho relativo do alvo, vazio
    /// para o que está fora do projeto.
    #[track_caller]
    fn check(files: &[(&str, &str)], from: &str, expected: &[(&str, &str)]) {
        let temp = TempProject::new(files);
        check_project(temp.path(), &Config::default(), from, expected);
    }

    #[track_caller]
    fn check_project(root: &Path, config: &Config, from: &str, expected: &[(&str, &str)]) {
        let project = Project::discover(root, config).unwrap();
        let resolver = ModuleResolver::new(&project);
        let from = project.find_relative(from).unwrap();
        for (specifier, target) in expected {
            let found = resolver.resolve(from, specifier);
            let found = found.map_or("", |id| project.file(id).relative.as_str());
            assert_eq!(found, *target, "{specifier}");
        }
    }

    #[test]
    fn resolves_relative_paths_extensions_and_indexes() {
        let files = [
            ("src/a.ts", ""),
            ("src/b.ts", ""),
            ("src/c.tsx", ""),
            ("src/d/index.js", ""),
            ("src/e.mjs", ""),
            ("src/estilo.css", ""),
            ("src/index.ts", ""),
            ("src.ts", ""),
            ("lib/f.js", ""),
        ];
        let expected = [
            ("./b", "src/b.ts"),
            ("./b.js", "src/b.ts"),
            ("./b?worker", "src/b.ts"),
            ("./c", "src/c.tsx"),
            ("./d", "src/d/index.js"),
            ("./e.mjs", "src/e.mjs"),
            ("../lib/f", "lib/f.js"),
            (".", "src/index.ts"),
            ("../src/", "src/index.ts"),
            ("../src", "src.ts"),
            ("./estilo.css", ""),
            ("./nada", ""),
            ("../../fora", ""),
        ];
        check(&files, "src/a.ts", &expected);
    }

    #[test]
    fn a_directory_may_name_its_main_file() {
        let files = [
            ("a.js", ""),
            ("lib/package.json", r#"{"main": "./interno/principal.js"}"#),
            ("lib/interno/principal.ts", ""),
            ("lib/index.js", ""),
            ("tema/package.json", r#"{"main": "ausente.js"}"#),
            ("tema/index.js", ""),
        ];
        let expected = [("./lib", "lib/interno/principal.ts"), ("./tema", "tema/index.js")];
        check(&files, "a.js", &expected);
    }

    #[test]
    fn external_packages_are_not_project_modules() {
        let files = [
            ("src/a.js", ""),
            ("node_modules/react/package.json", r#"{"name": "react", "main": "index.js"}"#),
            ("node_modules/react/index.js", ""),
        ];
        let expected = [("react", ""), ("react/jsx-runtime", ""), ("fs", ""), ("node:path", "")];
        check(&files, "src/a.js", &expected);

        // A menos que o usuário mande analisar node_modules.
        let temp = TempProject::new(&files);
        let config = Config::parse("[files]\nignore_dirs = []").unwrap();
        let expected = [("react", "node_modules/react/index.js"), ("fs", "")];
        check_project(temp.path(), &config, "src/a.js", &expected);
    }

    #[test]
    fn follows_tsconfig_paths() {
        let tsconfig =
            r#"{"compilerOptions": {"baseUrl": ".", "paths": {"@app/*": ["src/app/*"]}}}"#;
        let files = [
            ("tsconfig.json", tsconfig),
            ("web/src/a.ts", ""),
            ("src/a.ts", ""),
            ("src/app/loja.ts", ""),
        ];
        let expected = [("@app/loja", "src/app/loja.ts"), ("react", "")];
        check(&files, "src/a.ts", &expected);

        // O tsconfig.json pode estar acima do diretório analisado.
        let temp = TempProject::new(&[
            ("tsconfig.json", r#"{"compilerOptions": {"paths": {"@web/*": ["./web/src/*"]}}}"#),
            ("web/src/a.ts", ""),
            ("web/src/b.ts", ""),
        ]);
        let expected = [("@web/b", "src/b.ts")];
        check_project(&temp.path().join("web"), &Config::default(), "src/a.ts", &expected);
    }

    #[test]
    fn a_broken_tsconfig_does_not_hide_the_rest() {
        let files = [
            ("tsconfig.json", r#"{"extends": "@empresa/tsconfig-ausente/base.json"}"#),
            ("package.json", r##"{"imports": {"#c": "./src/c.ts"}}"##),
            ("src/a.ts", ""),
            ("src/b.ts", ""),
            ("src/c.ts", ""),
        ];
        check(&files, "src/a.ts", &[("./b", "src/b.ts"), ("#c", "src/c.ts")]);
    }

    #[test]
    fn resolves_monorepo_packages_without_an_install() {
        let files = [
            ("package.json", r#"{"workspaces": ["packages/*"]}"#),
            ("packages/web/package.json", r#"{"name": "@loja/web"}"#),
            ("packages/web/src/main.ts", ""),
            ("packages/core/package.json", r#"{"name": "@loja/core", "main": "dist/index.js"}"#),
            ("packages/core/src/index.ts", ""),
            ("packages/core/src/preco.ts", ""),
            ("packages/ui/package.json", r#"{"name": "ui"}"#),
            ("packages/ui/index.tsx", ""),
            (
                "packages/api/package.json",
                r#"{"name": "api", "exports": {".": "./dist/index.js", "./cliente": "./src/interno/http.ts"}}"#,
            ),
            ("packages/api/src/index.ts", ""),
            ("packages/api/src/interno/http.ts", ""),
        ];
        let expected = [
            ("@loja/core", "packages/core/src/index.ts"),
            ("@loja/core/preco", "packages/core/src/preco.ts"),
            ("ui", "packages/ui/index.tsx"),
            ("api", "packages/api/src/index.ts"),
            ("api/cliente", "packages/api/src/interno/http.ts"),
            ("@loja/ausente", ""),
        ];
        check(&files, "packages/web/src/main.ts", &expected);
    }

    #[test]
    fn understands_the_root_alias_convention() {
        let files = [
            ("apps/web/package.json", "{}"),
            ("apps/web/src/pages/a.jsx", ""),
            ("apps/web/src/lib/api.js", ""),
            ("apps/web/config.js", ""),
        ];
        let expected = [
            ("@/lib/api", "apps/web/src/lib/api.js"),
            ("~/config", "apps/web/config.js"),
            ("@/nada", ""),
        ];
        check(&files, "apps/web/src/pages/a.jsx", &expected);
    }

    #[cfg(unix)]
    #[test]
    fn follows_symbolic_links_to_files_of_the_project() {
        let temp = TempProject::new(&[("web/a.ts", ""), ("comum/b.ts", "")]);
        std::os::unix::fs::symlink("../comum", temp.path().join("web/comum")).unwrap();
        let expected = [("./comum/b", "comum/b.ts")];
        check_project(temp.path(), &Config::default(), "web/a.ts", &expected);
    }

    #[test]
    fn splits_package_names() {
        assert_eq!(split_package("react"), Some(("react", None)));
        assert_eq!(split_package("lodash/fp/map"), Some(("lodash", Some("fp/map"))));
        assert_eq!(split_package("@a/b"), Some(("@a/b", None)));
        assert_eq!(split_package("@a/b/c"), Some(("@a/b", Some("c"))));
        assert_eq!(split_package("./a"), None);
    }
}
