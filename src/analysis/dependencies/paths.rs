//! Caminhos de arquivo montados em tempo de execução.
//!
//! `require(path.join(__dirname, 'comandos', nome))` não diz qual módulo é carregado, mas diz de onde:
//! `./comandos/*`. Os caminhos são relativos ao diretório do arquivo, e `*` marca cada parte que só se
//! conhece em execução.

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::semantic::Semantic;

/// Expressões examinadas por caminho. Evita voltas infinitas entre constantes e somas enormes.
const MAX_STEPS: u32 = 64;

/// O que um `import()` ou `require()` carrega.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Load {
    /// O módulo com este especificador.
    Module(Box<str>),
    /// Algum dos arquivos que casam com este glob.
    AnyOf(Box<str>),
}

/// O que é carregado a partir de `source`, ou `None` se ele não diz nem onde procurar.
pub fn load<'a>(source: &Expression<'a>, semantic: &Semantic<'a>) -> Option<Load> {
    let mut builder = Builder::new(semantic);
    builder.expression(source);
    let path = builder.path.trim_start_matches("file://");
    if !path.contains('*') {
        return Some(Load::Module(path.into()));
    }

    let (directory, name) = path.rsplit_once('/')?;
    let is_named = |segment: &str| !matches!(segment, "" | "." | "..");
    let mut fixed = directory.split('/').take_while(|segment| !segment.contains('*'));
    // `./*/*` alcançaria quase tudo.
    let is_bounded = !directory.contains('*') || fixed.any(is_named);
    if !path.starts_with('.') || !is_bounded {
        return None;
    }
    // `./rotas/*/index` omite a extensão.
    let has_extension = name.ends_with('*') || name.contains('.');
    Some(Load::AnyOf(if has_extension { path.into() } else { format!("{path}.*").into() }))
}

/// O caminho fixo que o nó monta a partir do diretório do arquivo, como em
/// `path.join(__dirname, 'cli', 'main.js')`.
pub fn fixed_path<'a>(node: AstKind<'a>, semantic: &Semantic<'a>) -> Option<Box<str>> {
    let mut builder = Builder::new(semantic);
    match node {
        AstKind::CallExpression(it) if is_join(it) => builder.join(it),
        AstKind::TemplateLiteral(it) if it.expressions.first().is_some_and(is_dirname) => {
            builder.template(it);
        }
        AstKind::BinaryExpression(it) if is_dirname(&it.left) => builder.sum(it),
        _ => return None,
    }
    let path = builder.path;
    // Terminar em ponto é apontar para um diretório que contém o arquivo.
    let is_known = path.starts_with("./") && !path.contains('*') && !path.ends_with('.');
    is_known.then(|| path.into())
}

struct Builder<'s, 'a> {
    semantic: &'s Semantic<'a>,
    path: String,
    steps: u32,
}

impl<'s, 'a> Builder<'s, 'a> {
    fn new(semantic: &'s Semantic<'a>) -> Self {
        Self { semantic, path: String::new(), steps: MAX_STEPS }
    }

    fn expression(&mut self, expression: &Expression<'a>) {
        if self.steps == 0 {
            return self.unknown();
        }
        self.steps -= 1;
        match expression.get_inner_expression() {
            it if is_dirname(it) => self.path.push('.'),
            Expression::StringLiteral(it) => self.path.push_str(&it.value),
            Expression::TemplateLiteral(it) => self.template(it),
            Expression::BinaryExpression(it) => self.sum(it),
            Expression::CallExpression(it) if is_join(it) => self.join(it),
            Expression::Identifier(it) => match self.constant(it) {
                Some(value) => self.expression(value),
                None => self.unknown(),
            },
            _ => self.unknown(),
        }
    }

    /// Dois asteriscos seguidos atravessariam diretórios.
    fn unknown(&mut self) {
        if !self.path.ends_with('*') {
            self.path.push('*');
        }
    }

    fn template(&mut self, it: &TemplateLiteral<'a>) {
        for (index, quasi) in it.quasis.iter().enumerate() {
            self.path.push_str(&quasi.value.raw);
            if let Some(expression) = it.expressions.get(index) {
                self.expression(expression);
            }
        }
    }

    fn sum(&mut self, it: &BinaryExpression<'a>) {
        if it.operator == BinaryOperator::Addition {
            self.expression(&it.left);
            self.expression(&it.right);
        } else {
            self.unknown();
        }
    }

    fn join(&mut self, call: &CallExpression<'a>) {
        for (index, argument) in call.arguments.iter().enumerate() {
            if index > 0 {
                self.path.push('/');
            }
            match argument.as_expression() {
                Some(part) => self.expression(part),
                None => self.unknown(),
            }
        }
    }

    /// Valor de uma variável que nunca muda.
    fn constant(&self, id: &IdentifierReference<'a>) -> Option<&'a Expression<'a>> {
        let scoping = self.semantic.scoping();
        let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
        if scoping.symbol_is_mutated(symbol) {
            return None;
        }
        match self.semantic.nodes().kind(scoping.symbol_declaration(symbol)) {
            AstKind::VariableDeclarator(it) if it.id.is_binding_identifier() => it.init.as_ref(),
            _ => None,
        }
    }
}

/// `__dirname` ou `import.meta.dirname`.
fn is_dirname(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::Identifier(it) => it.name == "__dirname",
        Expression::StaticMemberExpression(it) => {
            it.property.name == "dirname" && matches!(it.object, Expression::MetaProperty(_))
        }
        _ => false,
    }
}

/// `path.join(...)`, `path.resolve(...)` ou os mesmos nomes importados diretamente.
fn is_join(call: &CallExpression<'_>) -> bool {
    let name = match &call.callee {
        Expression::Identifier(it) => it.name.as_str(),
        Expression::StaticMemberExpression(it) => it.property.name.as_str(),
        _ => return false,
    };
    matches!(name, "join" | "resolve")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    /// O que o último `import()` do código carrega.
    fn loaded(source: &str) -> Option<Load> {
        with_context("a.mjs", source, |ctx| {
            let semantic = ctx.semantic();
            let mut found = None;
            for node in semantic.nodes().iter() {
                if let AstKind::ImportExpression(it) = node.kind() {
                    found = load(&it.source, semantic);
                }
            }
            found
        })
    }

    #[track_caller]
    fn check(source: &str, expected: &str) {
        let expected = match expected {
            "" => None,
            glob if glob.contains('*') => Some(Load::AnyOf(glob.into())),
            path => Some(Load::Module(path.into())),
        };
        assert_eq!(loaded(source), expected, "{source}");
    }

    #[test]
    fn known_paths() {
        check("import('./m');", "./m");
        check("import(`./m`);", "./m");
        check("import('pacote/sub');", "pacote/sub");
        check("import('./a/' + 'b.js');", "./a/b.js");
        check("import(path.join(__dirname, 'cli', 'main.js'));", "./cli/main.js");
        check("import(resolve(import.meta.dirname, '../x.js'));", "./../x.js");
        check("const file = path.join(__dirname, 'x.js'); import(`file://${file}`);", "./x.js");
    }

    #[test]
    fn partially_known_paths_become_globs() {
        check("import(`./idiomas/${nome}.js`);", "./idiomas/*.js");
        check("import('../plugins/' + a + b);", "../plugins/*");
        check("import(path.join(__dirname, nome));", "./*");
        check("import(`${__dirname}/rotas/${nome}`);", "./rotas/*");
        check("import(`./rotas/${nome}/index`);", "./rotas/*/index.*");
        check("import(path.join(__dirname, 'cmd', ...partes));", "./cmd/*");
    }

    #[test]
    fn constants_are_followed() {
        check(
            "const dir = path.join(__dirname, 'comandos');
             for (const pasta of readdirSync(dir)) {
                 const interna = path.join(dir, pasta);
                 for (const nome of readdirSync(interna)) {
                     const arquivo = path.join(interna, nome);
                     import(arquivo);
                 }
             }",
            "./comandos/*/*",
        );
        check("let dir = './a'; dir = './b'; import(`${dir}/x.js`);", "");
        check("const { dir } = opcoes; import(`${dir}/x.js`);", "");
    }

    #[test]
    fn paths_that_could_be_anything_are_ignored() {
        check("import(nome);", "");
        check("import(`${dir}/${nome}`);", "");
        check("import(`./${a}/${b}`);", "");
        check("import(a - b);", "");
    }

    #[test]
    fn the_effort_is_bounded() {
        check("const a = b, b = a; import('./x/' + a);", "./x/*");
        let sum = vec!["a"; 500].join(" + ");
        check(&format!("import('./x/' + {sum});"), "");
    }

    #[test]
    fn fixed_paths_from_the_directory_of_the_file() {
        let paths = |source: &str| {
            with_context("a.js", source, |ctx| {
                let semantic = ctx.semantic();
                let nodes = semantic.nodes().iter();
                nodes.filter_map(|node| fixed_path(node.kind(), semantic)).collect::<Vec<_>>()
            })
        };
        assert_eq!(paths("f(path.resolve(__dirname, 'cli/entry.js'));"), ["./cli/entry.js".into()]);
        assert_eq!(paths("fork(`${__dirname}/filho.js`);"), ["./filho.js".into()]);
        assert_eq!(paths("fork(__dirname + '/filho.js');"), ["./filho.js".into()]);
        for other in [
            "path.join(__dirname, '..');",
            "path.join(__dirname, nome);",
            "path.join(raiz, 'x.js');",
            "['a', 'b'].join('/');",
            "`${a}/b`;",
            "a + '/b';",
        ] {
            assert_eq!(paths(other), [], "{other}");
        }
    }
}
