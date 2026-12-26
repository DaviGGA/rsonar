//! Módulos usados por arquivos que o rsonar não analisa: `.vue`, `.svelte`, `.astro`, `.mdx` e
//! `.html`.
//!
//! Sem isto, o que só é importado por um componente Vue pareceria código morto. Basta saber *quais*
//! módulos são mencionados, então uma busca textual pelos especificadores resolve.

use std::path::PathBuf;

use rayon::prelude::*;

use super::ModuleResolver;
use crate::diagnostics::FileId;
use crate::project::Project;

/// Módulos do projeto mencionados por algum arquivo hospedeiro, em ordem e sem repetição.
pub fn referenced_modules(project: &Project, resolver: &ModuleResolver<'_>) -> Vec<FileId> {
    mentioned_modules(project, resolver, &project.hosts)
}

/// Como [`referenced_modules`], para uma lista qualquer de arquivos.
pub fn mentioned_modules(
    project: &Project,
    resolver: &ModuleResolver<'_>,
    paths: &[PathBuf],
) -> Vec<FileId> {
    let mut found: Vec<FileId> = paths
        .par_iter()
        .flat_map_iter(|path| {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            let dir = path.parent().unwrap_or(&project.root);
            let is_html = path.extension().is_some_and(|extension| extension == "html");
            specifiers(&text)
                .into_iter()
                .filter_map(|specifier| {
                    if let Some(from_root) = specifier.strip_prefix('/') {
                        // Em HTML, `/src/main.ts` parte do diretório servido, o do próprio arquivo.
                        project
                            .find(&dir.join(from_root))
                            .or_else(|| project.find_relative(from_root))
                    } else if is_html {
                        project.find(&dir.join(specifier.trim_start_matches("./")))
                    } else {
                        resolver.resolve_from(path, &project.relative(path), specifier)
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// Strings que aparecem onde se espera um módulo.
fn specifiers(text: &str) -> Vec<&str> {
    const BEFORE: [&str; 5] = ["from", "import", "import(", "require(", "src="];
    text.char_indices()
        .filter(|&(_, c)| c == '"' || c == '\'')
        .filter_map(|(at, quote)| {
            let before = text[..at].trim_end();
            if !BEFORE.iter().any(|token| before.ends_with(token)) {
                return None;
            }
            let content = &text[at + 1..];
            let end = content.find([quote, '\n'])?;
            content[end..].starts_with(quote).then(|| &content[..end])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::testing::TempProject;

    #[test]
    fn finds_specifiers_in_text() {
        let text = r#"
            <script type="module" src="/src/main.ts"></script>
            <script setup>
            // don't "confundir" com texto
            import A from './a'
            import "./b.css"
            const c = () => import('./c');
            const d = require("./d");
            </script>
            <img alt="x">
        "#;
        assert_eq!(specifiers(text), ["/src/main.ts", "./a", "./b.css", "./c", "./d"]);
    }

    #[test]
    fn resolves_modules_used_by_components_and_pages() {
        let temp = TempProject::new(&[
            (
                "index.html",
                r#"<script src="/src/main.ts"></script><script src="js/x.js"></script>"#,
            ),
            ("js/x.js", ""),
            ("src/main.ts", ""),
            ("src/App.vue", "<script>import { f } from './util'; import vue from 'vue'</script>"),
            ("src/util.ts", ""),
            ("src/telas/Loja.vue", "<script setup>import { preco } from '@/preco'</script>"),
            ("src/preco.ts", ""),
            ("src/solto.ts", ""),
        ]);
        let project = Project::discover(temp.path(), &Config::default()).unwrap();
        let resolver = ModuleResolver::new(&project);
        let found: Vec<_> = referenced_modules(&project, &resolver)
            .into_iter()
            .map(|id| project.file(id).relative.as_str())
            .collect();
        assert_eq!(found, ["js/x.js", "src/main.ts", "src/preco.ts", "src/util.ts"]);
    }
}
