//! Pontos de entrada: arquivos usados por algo que não aparece nos imports do projeto.
//!
//! Só a análise de código morto depende disto. Errar para mais custa uma sugestão perdida; errar
//! para menos acusa código vivo de estar morto. Por isso as convenções abaixo são generosas.

use rustc_hash::FxHashSet;
use serde_json::Value;

use super::{Manifest, Project, Scope, join};
use crate::Error;
use crate::config::{Config, PathMatcher};
use crate::diagnostics::FileId;

/// Diretórios cujos arquivos são executados à mão, por ferramentas ou por um roteador baseado em
/// arquivos.
const ENTRY_DIRS: [&str; 9] = [
    "scripts",
    "bin",
    "examples",
    "benchmarks",
    "migrations",
    "seeds",
    "seeders",
    "pages",
    "routes",
];

/// `nome.*`
const ENTRY_NAMES: [&str; 8] = [
    "setupTests",
    "gulpfile",
    "Gruntfile",
    "webpack",
    "sw",
    "service-worker",
    "middleware",
    "instrumentation",
];

/// `*.qualificador.*`, como em `vite.config.ts` e `Botao.stories.tsx`.
const ENTRY_QUALIFIERS: [&str; 6] = ["config", "conf", "setup", "stories", "story", "worker"];

/// `app/**/nome.*`, os arquivos especiais do Next.js.
const APP_ROUTER_NAMES: [&str; 16] = [
    "page",
    "layout",
    "route",
    "template",
    "loading",
    "error",
    "global-error",
    "not-found",
    "default",
    "sitemap",
    "robots",
    "manifest",
    "icon",
    "apple-icon",
    "opengraph-image",
    "twitter-image",
];

/// Nomes usuais do arquivo principal de um pacote, na raiz dele ou em `src/`.
const MAIN_NAMES: [&str; 5] = ["index", "main", "server", "app", "cli"];

/// Diretórios de saída de compilação, que costumam espelhar um dos [`SOURCE_DIRS`].
const BUILD_DIRS: [&str; 9] = ["dist", "build", "lib", "out", "esm", "cjs", "es", "umd", "types"];

const SOURCE_DIRS: [&str; 3] = ["src", "lib", "source"];

#[derive(Debug)]
pub struct EntryPoints {
    is_entry: Vec<bool>,
    /// Se algum ponto de entrada de produção foi encontrado. Sem nenhum, um módulo sem
    /// importadores pode muito bem ser o principal.
    pub known: bool,
}

impl EntryPoints {
    pub fn detect(project: &Project, config: &Config) -> Result<Self, Error> {
        let configured = PathMatcher::new(&config.project.entry_points)?;
        let packages: FxHashSet<&str> =
            project.manifests.iter().map(|manifest| manifest.dir.as_str()).chain([""]).collect();
        let mut declared: FxHashSet<FileId> = FxHashSet::default();
        let mut wildcards = Vec::new();
        for manifest in &project.manifests {
            for path in manifest_paths(&manifest.json, &config.files.extensions) {
                for stem in source_stems(path) {
                    let stem = join(&manifest.dir, &stem);
                    if stem.contains('*') {
                        // Em `exports`, um `*` pode representar vários níveis de diretório.
                        wildcards
                            .push(format!("/{}.*", globset::escape(&stem).replace("[*]", "**/*")));
                    } else {
                        declared.extend(project.find_source(&stem));
                    }
                }
            }
        }
        let wildcards = PathMatcher::new(wildcards)?;

        let mut known = false;
        let is_entry = project
            .files
            .iter()
            .enumerate()
            .map(|(id, file)| {
                let path = file.relative.as_str();
                let is_main = is_main_file(path, &packages)
                    || declared.contains(&(id as FileId))
                    || configured.is_match(path)
                    || wildcards.is_match(path);
                known |= is_main && file.scope == Scope::Production;
                is_main || file.scope == Scope::Test || is_conventional(path)
            })
            .collect();
        Ok(Self { is_entry, known })
    }

    pub fn contains(&self, file: FileId) -> bool {
        self.is_entry[file as usize]
    }
}

fn is_main_file(path: &str, packages: &FxHashSet<&str>) -> bool {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let package = match dir.strip_suffix("src") {
        Some(parent) if parent.is_empty() || parent.ends_with('/') => parent.trim_end_matches('/'),
        _ => dir,
    };
    name.split_once('.').is_some_and(|(stem, _)| MAIN_NAMES.contains(&stem))
        && (packages.contains(dir) || packages.contains(package))
}

/// Se o arquivo costuma ser carregado por ferramentas e frameworks, e não por outros módulos.
fn is_conventional(path: &str) -> bool {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let has_dir = |names: &[&str]| dir.split('/').any(|component| names.contains(&component));
    let mut parts = name.split('.');
    let stem = parts.next().unwrap_or_default();
    let mut qualifiers = parts.rev().skip(1);

    // Ocultos, como `.eslintrc.js`, e as rotas `+page.ts` do SvelteKit.
    name.starts_with(['.', '+'])
        || has_dir(&ENTRY_DIRS)
        || ENTRY_NAMES.contains(&stem)
        || (has_dir(&["app"]) && APP_ROUTER_NAMES.contains(&stem))
        // Remix: `app/root.tsx`, `entry.client.tsx` e `entry.server.tsx`.
        || (stem == "root" && (dir == "app" || dir.ends_with("/app")))
        || qualifiers.any(|it| {
            ENTRY_QUALIFIERS.contains(&it) || (stem == "entry" && ["client", "server"].contains(&it))
        })
}

/// Caminhos citados em um package.json: a API pública e os arquivos executados pelos scripts.
fn manifest_paths<'j>(json: &'j Value, extensions: &[String]) -> Vec<&'j str> {
    let mut paths = Vec::new();
    for field in ["main", "module", "browser", "types", "typings", "bin", "exports", "source"] {
        if let Some(value) = json.get(field) {
            collect_strings(value, &mut paths);
        }
    }
    let mut commands = Vec::new();
    if let Some(scripts) = json.get("scripts") {
        collect_strings(scripts, &mut commands);
    }
    paths.extend(
        commands
            .into_iter()
            .flat_map(|command| command.split([' ', '"', '\'', '=', ';', '&', '|', '(', ')']))
            .filter(|word| {
                word.rsplit_once('.').is_some_and(|(_, ext)| extensions.iter().any(|e| e == ext))
            }),
    );
    paths
}

impl Manifest {
    /// Caminhos que o pacote declara para o próprio módulo principal.
    pub fn main_paths(&self) -> Vec<&str> {
        let fields = ["source", "module", "main", "types", "typings"];
        let mut paths: Vec<_> =
            fields.iter().filter_map(|&field| self.json.get(field)?.as_str()).collect();
        if let Some(exports) = self.json.get("exports") {
            collect_strings(exports.get(".").unwrap_or(exports), &mut paths);
        }
        paths
    }
}

fn collect_strings<'j>(value: &'j Value, into: &mut Vec<&'j str>) {
    match value {
        Value::String(text) => into.push(text),
        Value::Array(items) => items.iter().for_each(|item| collect_strings(item, into)),
        Value::Object(fields) => fields.values().for_each(|item| collect_strings(item, into)),
        _ => {}
    }
}

/// Caminhos, sem extensão, dos arquivos-fonte que podem corresponder a um caminho de package.json.
///
/// O caminho costuma apontar para o código compilado: `dist/cli.js` vem de `src/cli.ts`.
pub fn source_stems(path: &str) -> Vec<String> {
    let path = path.trim_start_matches("./").trim_matches('/');
    if path.is_empty() || path.starts_with("..") || path.contains("node_modules") {
        return Vec::new();
    }
    let stem = strip_extension(path);
    let mut source = stem;
    while let Some((first, rest)) = source.split_once('/')
        && BUILD_DIRS.contains(&first)
    {
        source = rest;
    }
    let mut stems = vec![stem.to_owned()];
    if source != stem {
        stems.extend(SOURCE_DIRS.map(|dir| format!("{dir}/{source}")));
        stems.push(source.to_owned());
    }
    stems
}

fn strip_extension(path: &str) -> &str {
    let name_start = path.rfind('/').map_or(0, |at| at + 1);
    let name = &path[name_start..];
    let stem = [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .or_else(|| name.rsplit_once('.').map(|(stem, _)| stem))
        .filter(|stem| !stem.is_empty())
        .unwrap_or(name);
    &path[..name_start + stem.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempProject;

    fn entries(files: &[(&str, &str)], config: &str) -> (Vec<String>, bool) {
        let temp = TempProject::new(files);
        let config = Config::parse(config).unwrap();
        let project = Project::discover(temp.path(), &config).unwrap();
        let entries = EntryPoints::detect(&project, &config).unwrap();
        let found = (0..project.files.len() as FileId)
            .filter(|&id| entries.contains(id))
            .map(|id| project.file(id).relative.clone())
            .collect();
        (found, entries.known)
    }

    #[test]
    fn reads_the_public_api_and_scripts_from_package_json() {
        let manifest = r#"{
            "main": "./dist/api.js",
            "exports": { "./plugins/*": { "import": "./dist/esm/plugins/*.mjs" } },
            "bin": { "x": "dist/run.js" },
            "scripts": { "seed": "NODE_ENV=dev tsx tools/seed.ts && node ./dist/worker.js" }
        }"#;
        let (found, known) = entries(
            &[
                ("package.json", manifest),
                ("src/api.ts", ""),
                ("src/plugins/a.ts", ""),
                ("src/plugins/deep/b.ts", ""),
                ("src/run.ts", ""),
                ("src/worker.ts", ""),
                ("tools/seed.ts", ""),
                ("src/interno.ts", ""),
            ],
            "",
        );
        assert_eq!(
            found,
            [
                "src/api.ts",
                "src/plugins/a.ts",
                "src/plugins/deep/b.ts",
                "src/run.ts",
                "src/worker.ts",
                "tools/seed.ts"
            ]
        );
        assert!(known);
    }

    #[test]
    fn recognizes_main_files_only_at_package_roots() {
        let (found, known) = entries(
            &[
                ("packages/a/package.json", "{}"),
                ("packages/a/src/index.ts", ""),
                ("packages/a/src/util/index.ts", ""),
                ("src/main.tsx", ""),
            ],
            "",
        );
        assert_eq!(found, ["packages/a/src/index.ts", "src/main.tsx"]);
        assert!(known);
    }

    #[test]
    fn recognizes_framework_conventions_and_tests() {
        let (found, known) = entries(
            &[
                ("vite.config.ts", ""),
                ("web/app/loja/page.tsx", ""),
                ("web/app/loja/preco.ts", ""),
                ("web/a.test.ts", ""),
                ("web/Botao.stories.tsx", ""),
            ],
            "",
        );
        assert_eq!(
            found,
            ["vite.config.ts", "web/Botao.stories.tsx", "web/a.test.ts", "web/app/loja/page.tsx"]
        );
        assert!(!known, "convenções não revelam o módulo principal");
    }

    #[test]
    fn configured_entry_points_are_added() {
        let (found, known) =
            entries(&[("jobs/a.ts", ""), ("lib/b.ts", "")], "[project]\nentry_points = [\"jobs\"]");
        assert_eq!(found, ["jobs/a.ts"]);
        assert!(known);
    }

    #[test]
    fn strips_declaration_extensions() {
        assert_eq!(strip_extension("dist/index.d.ts"), "dist/index");
        assert_eq!(strip_extension("a.b/c"), "a.b/c");
        assert_eq!(strip_extension("a/b.test.js"), "a/b.test");
    }
}
