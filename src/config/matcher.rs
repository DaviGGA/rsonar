//! Padrões de caminho usados em toda a configuração.

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use crate::Error;

/// Casa caminhos relativos à raiz do projeto, sempre com `/` como separador.
///
/// - Sem barra, o padrão vale em qualquer nível: `dist` ou `*.min.js`.
/// - Com barra, ele parte da raiz: `src/legado`.
/// - Casar com um diretório casa também com tudo o que há dentro dele.
#[derive(Debug, Clone)]
pub struct PathMatcher(GlobSet);

impl PathMatcher {
    pub fn new<S: AsRef<str>>(patterns: impl IntoIterator<Item = S>) -> Result<Self, Error> {
        let mut builder = GlobSetBuilder::new();
        for pattern in patterns {
            let original = pattern.as_ref();
            let pattern = original.trim_start_matches("./").trim_matches('/');
            let anchored = if pattern.contains('/') || original.starts_with('/') {
                pattern.to_owned()
            } else {
                format!("**/{pattern}")
            };
            let glob =
                GlobBuilder::new(&anchored).literal_separator(true).build().map_err(|error| {
                    Error::new(format!("padrão inválido \"{original}\": {}", error.kind()))
                })?;
            builder.add(glob);
        }
        builder.build().map(Self).map_err(|error| Error::new(error.to_string()))
    }

    pub fn is_match(&self, path: &str) -> bool {
        // Testar cada diretório do caminho sai mais barato do que compilar um `padrão/**` para cada
        // padrão, porque nomes simples dispensam expressões regulares.
        !self.0.is_empty()
            && (self.0.is_match(path)
                || path.match_indices('/').any(|(end, _)| self.0.is_match(&path[..end])))
    }

    /// Se o próprio caminho casa, e não só um diretório que o contém.
    pub fn is_exact_match(&self, path: &str) -> bool {
        self.0.is_match(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, path: &str) -> bool {
        PathMatcher::new([pattern]).unwrap().is_match(path)
    }

    #[test]
    fn bare_names_match_at_any_depth() {
        assert!(matches("dist", "dist"));
        assert!(matches("dist", "packages/a/dist"));
        assert!(matches("dist", "dist/index.js"));
        assert!(!matches("dist", "src/distance.js"));
        assert!(matches("*.min.js", "public/js/app.min.js"));
        assert!(matches(".*", ".git"));
        assert!(!matches(".*", "src/a.js"));
    }

    #[test]
    fn patterns_with_a_slash_are_anchored_at_the_root() {
        assert!(matches("src/legado", "src/legado/a.js"));
        assert!(matches("src/legado/", "src/legado/a.js"));
        assert!(!matches("src/legado", "packages/a/src/legado/a.js"));
        assert!(matches("/scripts", "scripts/a.js"));
        assert!(!matches("/scripts", "src/scripts/a.js"));
        assert!(matches("src/**/*.gen.ts", "src/a/b/c.gen.ts"));
        assert!(!matches("src/*.ts", "src/a/b.ts"));
    }

    #[test]
    fn invalid_patterns_are_reported() {
        let error = PathMatcher::new(["src/[a"]).unwrap_err().to_string();
        assert!(error.contains("src/[a"), "{error}");
    }
}
