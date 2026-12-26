//! Métricas 4.6 e 4.7: o que cada módulo importa e exporta.
//!
//! [`extract`] roda com a AST em mãos e produz [`ModuleFacts`], que não a referencia. O grafo é
//! montado depois, quando os fatos de todos os arquivos estão disponíveis.

pub mod hosts;
mod paths;
mod resolver;

pub use resolver::ModuleResolver;

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::semantic::{NodeId, SymbolId};
use oxc::span::{GetSpan, Span};

use self::paths::Load;
use crate::diagnostics::{FileId, Location};
use crate::graph::EdgeKind;
use crate::semantic::flow::{self, AsyncFunction};
use crate::semantic::{FileContext, usage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModuleSyntax {
    #[default]
    Esm,
    CommonJs,
    /// Sem nenhuma sintaxe de módulo: o que está no nível superior é global.
    Script,
}

/// Nomes de um módulo usados por quem o importa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Names {
    /// Uso que não dá para acompanhar nome a nome.
    All,
    Only(Vec<Box<str>>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    pub specifier: Box<str>,
    pub kind: EdgeKind,
    pub line: u32,
    pub names: Names,
    /// Preenchido pelo resolvedor; `None` para o que está fora do projeto.
    pub target: Option<FileId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    pub name: Box<str>,
    pub location: Location,
    pub origin: ExportOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportOrigin {
    Local(LocalExport),
    /// `export { nome } from './m'`. O índice é o da dependência.
    Named {
        dependency: usize,
        name: Box<str>,
    },
    /// `export * as ns from './m'`.
    Namespace {
        dependency: usize,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalExport {
    /// O próprio módulo também usa o que exporta.
    pub is_used_locally: bool,
    /// Decorators costumam registrar a classe em um framework.
    pub is_decorated: bool,
    /// Preenchido se o que se exporta é uma função async.
    pub async_function: Option<AsyncFunction>,
}

#[derive(Debug, Default)]
pub struct ModuleFacts {
    pub syntax: ModuleSyntax,
    pub dependencies: Vec<Dependency>,
    pub exports: Vec<Export>,
    /// Índices das dependências repassadas por `export * from`.
    pub star_exports: Vec<usize>,
    /// Padrões de arquivos carregados em execução, relativos ao arquivo.
    pub globs: Vec<Box<str>>,
    /// Outras strings que parecem caminhos relativos, como em `path.join(__dirname, './w.js')`. Não
    /// são dependências, mas impedem que o arquivo mencionado seja dado como sem uso.
    pub mentions: Vec<Box<str>>,
}

pub fn extract(ctx: &FileContext<'_>) -> ModuleFacts {
    let mut extractor = Extractor { ctx, facts: ModuleFacts::default() };
    for statement in &ctx.program.body {
        extractor.statement(statement);
    }
    extractor.requires();
    extractor.other_references();
    extractor.facts.syntax = module_syntax(ctx);
    extractor.facts
}

fn module_syntax(ctx: &FileContext<'_>) -> ModuleSyntax {
    let source_type = ctx.program.source_type;
    if ctx.record.has_module_syntax || source_type.is_module() {
        return ModuleSyntax::Esm;
    }
    let globals = ctx.semantic().scoping().root_unresolved_references();
    let uses_commonjs =
        ["require", "module", "exports"].iter().any(|&name| globals.contains_key(name));
    if uses_commonjs || source_type.is_commonjs() {
        ModuleSyntax::CommonJs
    } else {
        ModuleSyntax::Script
    }
}

struct Extractor<'c, 'a> {
    ctx: &'c FileContext<'a>,
    facts: ModuleFacts,
}

impl<'a> Extractor<'_, 'a> {
    fn depend(&mut self, specifier: &str, kind: EdgeKind, at: Span, names: Names) -> usize {
        self.facts.dependencies.push(Dependency {
            specifier: specifier.into(),
            kind,
            line: self.ctx.lines.line(at.start),
            names,
            target: None,
        });
        self.facts.dependencies.len() - 1
    }

    fn export(&mut self, name: &str, at: Span, origin: ExportOrigin) {
        self.facts.exports.push(Export {
            name: name.into(),
            location: self.ctx.location(at),
            origin,
        });
    }

    fn statement(&mut self, statement: &Statement<'a>) {
        match statement {
            Statement::ImportDeclaration(it) => self.import(it),
            Statement::ExportNamedDeclaration(it) => self.export_named(it),
            Statement::ExportAllDeclaration(it) => {
                let kind = kind_of(it.export_kind);
                let nothing = Names::Only(Vec::new());
                let dependency = self.depend(&it.source.value, kind, it.span, nothing);
                match &it.exported {
                    Some(name) => self.export(
                        &name.name(),
                        name.span(),
                        ExportOrigin::Namespace { dependency },
                    ),
                    None => self.facts.star_exports.push(dependency),
                }
            }
            Statement::ExportDefaultDeclaration(it) => {
                let local = self.default_export(&it.declaration);
                self.export("default", it.span, ExportOrigin::Local(local));
            }
            Statement::TSImportEqualsDeclaration(it) => {
                if let TSModuleReference::ExternalModuleReference(reference) = &it.module_reference
                {
                    let kind = kind_of(it.import_kind);
                    let names = self.namespace_names(it.id.symbol_id.get());
                    self.depend(&reference.expression.value, kind, it.span, names);
                }
            }
            _ => {}
        }
    }

    fn import(&mut self, it: &ImportDeclaration<'a>) {
        let kind = if self.is_erased(it) { EdgeKind::Type } else { EdgeKind::Runtime };
        let mut names = Names::Only(Vec::new());
        for specifier in it.specifiers.iter().flatten() {
            let used = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    Names::Only(vec![specifier.imported.name().as_str().into()])
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                    Names::Only(vec!["default".into()])
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => {
                    self.namespace_names(specifier.local.symbol_id.get())
                }
            };
            names = match (names, used) {
                (Names::Only(mut names), Names::Only(used)) => {
                    names.extend(used);
                    Names::Only(names)
                }
                _ => Names::All,
            };
        }
        self.depend(&it.source.value, kind, it.span, names);
    }

    /// Se o compilador TypeScript elimina o import: ele é `import type`, ou nenhum dos nomes é
    /// usado como valor.
    fn is_erased(&self, it: &ImportDeclaration<'a>) -> bool {
        if it.import_kind.is_type() {
            return true;
        }
        let Some(specifiers) = &it.specifiers else { return false };
        if specifiers.is_empty() || !self.ctx.program.source_type.is_typescript() {
            return false;
        }
        let scoping = self.ctx.semantic().scoping();
        specifiers.iter().all(|specifier| {
            specifier.local().symbol_id.get().is_some_and(|symbol| {
                !scoping.get_resolved_references(symbol).any(|reference| reference.is_value())
            })
        })
    }

    fn export_named(&mut self, it: &ExportNamedDeclaration<'a>) {
        if let Some(source) = &it.source {
            let all_types = !it.specifiers.is_empty()
                && it.specifiers.iter().all(|specifier| specifier.export_kind.is_type());
            let kind = if all_types { EdgeKind::Type } else { kind_of(it.export_kind) };
            // Reexportar não é usar: o nome só conta quando alguém o importa deste módulo.
            let dependency = self.depend(&source.value, kind, it.span, Names::Only(Vec::new()));
            for specifier in &it.specifiers {
                let name = specifier.local.name().as_str().into();
                self.export(
                    &specifier.exported.name(),
                    specifier.span,
                    ExportOrigin::Named { dependency, name },
                );
            }
            return;
        }
        for specifier in &it.specifiers {
            let symbol = match &specifier.local {
                ModuleExportName::IdentifierReference(id) => self.symbol_of(id),
                _ => None,
            };
            let local = self.local_export(symbol);
            self.export(&specifier.exported.name(), specifier.span, ExportOrigin::Local(local));
        }
        let ids = match &it.declaration {
            Some(Declaration::VariableDeclaration(declaration)) => declaration
                .declarations
                .iter()
                .flat_map(|declarator| declarator.id.get_binding_identifiers())
                .collect(),
            Some(declaration) => declaration.id().into_iter().collect(),
            None => Vec::new(),
        };
        for id in ids {
            let local = self.local_export(id.symbol_id.get());
            self.export(&id.name, id.span, ExportOrigin::Local(local));
        }
    }

    fn default_export(&self, declaration: &ExportDefaultDeclarationKind<'a>) -> LocalExport {
        match declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => LocalExport {
                async_function: flow::async_body(function),
                ..self.local_export(function.id.as_ref().and_then(|id| id.symbol_id.get()))
            },
            ExportDefaultDeclarationKind::ClassDeclaration(class) => LocalExport {
                is_decorated: !class.decorators.is_empty(),
                ..self.local_export(class.id.as_ref().and_then(|id| id.symbol_id.get()))
            },
            ExportDefaultDeclarationKind::Identifier(id) => self.local_export(self.symbol_of(id)),
            other => LocalExport {
                async_function: other.as_expression().and_then(flow::async_value),
                ..LocalExport::default()
            },
        }
    }

    fn local_export(&self, symbol: Option<SymbolId>) -> LocalExport {
        let Some(symbol) = symbol else { return LocalExport::default() };
        let semantic = self.ctx.semantic();
        let declaration = semantic.nodes().kind(semantic.scoping().symbol_declaration(symbol));
        LocalExport {
            is_used_locally: usage::is_used(semantic, symbol),
            is_decorated: matches!(declaration, AstKind::Class(it) if !it.decorators.is_empty()),
            async_function: flow::declared_async(declaration),
        }
    }

    fn symbol_of(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        let scoping = self.ctx.semantic().scoping();
        scoping.get_reference(id.reference_id.get()?).symbol_id()
    }

    /// Membros acessados em um namespace: `ns.a`, `<ns.B/>`, `const { c } = ns`.
    fn namespace_names(&self, symbol: Option<SymbolId>) -> Names {
        let Some(symbol) = symbol else { return Names::All };
        let semantic = self.ctx.semantic();
        let nodes = semantic.nodes();
        let mut names = Vec::new();
        for reference in semantic.scoping().get_resolved_references(symbol) {
            let node = reference.node_id();
            let span = nodes.kind(node).span();
            match nodes.parent_kind(node) {
                AstKind::StaticMemberExpression(member) if member.object.span() == span => {
                    names.push(member.property.name.as_str().into());
                }
                AstKind::TSQualifiedName(name) => names.push(name.right.name.as_str().into()),
                AstKind::JSXMemberExpression(member) => {
                    names.push(member.property.name.as_str().into());
                }
                AstKind::VariableDeclarator(declarator) => match pattern_names(&declarator.id) {
                    Some(found) => names.extend(found),
                    None => return Names::All,
                },
                _ => return Names::All,
            }
        }
        Names::Only(names)
    }

    fn requires(&mut self) {
        let semantic = self.ctx.semantic();
        let nodes = semantic.nodes();
        let scoping = semantic.scoping();
        let Some(references) = scoping.root_unresolved_references().get("require") else { return };
        for &reference in references {
            let identifier = scoping.get_reference(reference).node_id();
            let parent = nodes.parent_id(identifier);
            match nodes.kind(parent) {
                AstKind::CallExpression(call) if call.callee.is_specific_id("require") => {
                    let argument = call.arguments.first().and_then(Argument::as_expression);
                    let Some(argument) = argument else { continue };
                    let kind =
                        if self.is_deferred(parent) { EdgeKind::Lazy } else { EdgeKind::Runtime };
                    let names = self.require_names(parent);
                    self.load(argument, kind, call.span, names);
                }
                // `require.resolve('./worker')`
                AstKind::StaticMemberExpression(member) if member.property.name == "resolve" => {
                    if let AstKind::CallExpression(call) = nodes.parent_kind(parent)
                        && let Some(Argument::StringLiteral(literal)) = call.arguments.first()
                    {
                        self.depend(&literal.value, EdgeKind::Lazy, call.span, Names::All);
                    }
                }
                _ => {}
            }
        }
    }

    /// Registra o que um `import()` ou `require()` carrega, na medida em que dá para saber.
    fn load(&mut self, source: &Expression<'a>, kind: EdgeKind, at: Span, names: Names) {
        match paths::load(source, self.ctx.semantic()) {
            Some(Load::Module(specifier)) => {
                self.depend(&specifier, kind, at, names);
            }
            Some(Load::AnyOf(glob)) => self.facts.globs.push(glob),
            None => {}
        }
    }

    fn require_names(&self, call: NodeId) -> Names {
        match self.ctx.semantic().nodes().parent_kind(call) {
            AstKind::StaticMemberExpression(member) => {
                Names::Only(vec![member.property.name.as_str().into()])
            }
            AstKind::VariableDeclarator(declarator) => match &declarator.id {
                BindingPattern::BindingIdentifier(id) => self.namespace_names(id.symbol_id.get()),
                pattern => pattern_names(pattern).map_or(Names::All, Names::Only),
            },
            AstKind::ExpressionStatement(_) => Names::Only(Vec::new()),
            _ => Names::All,
        }
    }

    /// Se o nó só executa quando alguma função for chamada. Uma IIFE executa imediatamente.
    fn is_deferred(&self, node: NodeId) -> bool {
        let nodes = self.ctx.semantic().nodes();
        nodes.ancestors(node).any(|ancestor| {
            let span = match ancestor.kind() {
                AstKind::Function(function) => function.span,
                AstKind::ArrowFunctionExpression(function) => function.span,
                _ => return false,
            };
            !matches!(
                nodes.parent_kind(ancestor.id()),
                AstKind::CallExpression(call) if call.callee.span() == span
            )
        })
    }

    /// `import('./m')`, `import('./m').Tipo`, `new URL('./w.js', import.meta.url)`,
    /// `import.meta.glob('./*.js')` e textos que parecem caminhos.
    fn other_references(&mut self) {
        let nodes = self.ctx.semantic().nodes();
        for node in nodes.iter() {
            self.facts.mentions.extend(paths::fixed_path(node.kind(), self.ctx.semantic()));
            match node.kind() {
                AstKind::StringLiteral(it)
                    if it.value.starts_with("./") || it.value.starts_with("../") =>
                {
                    let is_module = matches!(
                        nodes.parent_kind(node.id()),
                        AstKind::ImportDeclaration(_)
                            | AstKind::ExportNamedDeclaration(_)
                            | AstKind::ExportAllDeclaration(_)
                    );
                    if !is_module {
                        self.facts.mentions.push(it.value.as_str().into());
                    }
                }
                AstKind::ImportExpression(it) => {
                    self.load(&it.source, EdgeKind::Lazy, it.span, Names::All);
                }
                AstKind::TSImportType(it) => {
                    self.depend(&it.source.value, EdgeKind::Type, it.span, Names::All);
                }
                AstKind::NewExpression(it) if it.callee.is_specific_id("URL") => {
                    if let [Argument::StringLiteral(path), base] = it.arguments.as_slice()
                        && self.ctx.text(base.span()) == "import.meta.url"
                    {
                        self.depend(&path.value, EdgeKind::Lazy, it.span, Names::All);
                    }
                }
                AstKind::CallExpression(it) => {
                    if let Expression::StaticMemberExpression(callee) = &it.callee
                        && matches!(callee.object, Expression::MetaProperty(_))
                        && callee.property.name.starts_with("glob")
                        && let Some(argument) = it.arguments.first()
                    {
                        self.globs(argument);
                    }
                }
                _ => {}
            }
        }
    }

    fn globs(&mut self, argument: &Argument<'a>) {
        match argument {
            Argument::StringLiteral(pattern) => {
                self.facts.globs.push(pattern.value.as_str().into());
            }
            Argument::ArrayExpression(patterns) => {
                for element in &patterns.elements {
                    if let ArrayExpressionElement::StringLiteral(pattern) = element {
                        self.facts.globs.push(pattern.value.as_str().into());
                    }
                }
            }
            _ => {}
        }
    }
}

fn kind_of(kind: ImportOrExportKind) -> EdgeKind {
    if kind.is_type() { EdgeKind::Type } else { EdgeKind::Runtime }
}

/// Chaves de `{ a, b: c }`, ou `None` se o padrão puder pegar qualquer membro.
fn pattern_names(pattern: &BindingPattern<'_>) -> Option<Vec<Box<str>>> {
    let BindingPattern::ObjectPattern(pattern) = pattern else { return None };
    if pattern.rest.is_some() {
        return None;
    }
    pattern.properties.iter().map(|it| it.key.static_name().map(|name| name.into())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    fn facts(name: &str, source: &str) -> ModuleFacts {
        with_context(name, source, extract)
    }

    fn only(names: &[&str]) -> Names {
        Names::Only(names.iter().map(|&name| name.into()).collect())
    }

    /// (especificador, tipo, nomes) de cada dependência.
    fn dependencies(name: &str, source: &str) -> Vec<(String, EdgeKind, Names)> {
        facts(name, source)
            .dependencies
            .into_iter()
            .map(|it| (it.specifier.into_string(), it.kind, it.names))
            .collect()
    }

    #[track_caller]
    fn check(name: &str, source: &str, kind: EdgeKind, names: Names) {
        assert_eq!(dependencies(name, source), [("./m".to_owned(), kind, names)], "{source}");
    }

    #[test]
    fn static_imports() {
        use EdgeKind::*;
        check("a.js", "import './m';", Runtime, only(&[]));
        check("a.js", "import d, { a, b as c } from './m';", Runtime, only(&["default", "a", "b"]));
        check("a.js", "import * as ns from './m'; ns.a(); ns.b;", Runtime, only(&["a", "b"]));
        check("a.js", "import * as ns from './m'; f(ns);", Runtime, Names::All);
        check("a.jsx", "import * as ns from './m'; <ns.A/>;", Runtime, only(&["A"]));
        check("a.js", "export { a as b } from './m';", Runtime, only(&[]));
        check("a.js", "export * from './m';", Runtime, only(&[]));
    }

    #[test]
    fn type_imports_are_erased() {
        use EdgeKind::*;
        check("a.ts", "import type { A } from './m';", Type, only(&["A"]));
        check("a.ts", "import { type A } from './m'; let x: A;", Type, only(&["A"]));
        check("a.ts", "export type { A } from './m';", Type, only(&[]));
        check("a.ts", "type A = import('./m').B;", Type, Names::All);
        // Sem `type`, mas usado só como tipo: o compilador elimina.
        check("a.ts", "import { A } from './m'; let x: A;", Type, only(&["A"]));
        check("a.ts", "import { A } from './m'; let x: A = new A();", Runtime, only(&["A"]));
        // Em JavaScript nada é eliminado.
        check("a.js", "import { A } from './m';", Runtime, only(&["A"]));
    }

    #[test]
    fn commonjs() {
        use EdgeKind::*;
        check("a.js", "const { a, b: c } = require('./m');", Runtime, only(&["a", "b"]));
        check("a.js", "const m = require('./m'); m.a();", Runtime, only(&["a"]));
        check("a.js", "const a = require('./m').a;", Runtime, only(&["a"]));
        check("a.js", "module.exports = require('./m');", Runtime, Names::All);
        check("a.js", "require('./m');", Runtime, only(&[]));
        check("a.js", "function f() { return require('./m'); }", Lazy, Names::All);
        check("a.js", "(function () { require('./m'); })();", Runtime, only(&[]));
        check("a.ts", "import m = require('./m'); m.a();", Runtime, only(&["a"]));
        // O caminho pode estar em uma constante.
        check("a.js", "const p = './m'; const f = () => require(p).a;", Lazy, only(&["a"]));
        assert_eq!(dependencies("a.js", "function f(require) { require('./m'); }"), []);
        assert_eq!(dependencies("a.js", "proxy('./m', require);"), []);
        assert_eq!(dependencies("a.js", "require('./' + nome);"), []);
    }

    #[test]
    fn dynamic_references() {
        use EdgeKind::*;
        check("a.js", "import('./m');", Lazy, Names::All);
        check("a.js", "import(`./m`);", Lazy, Names::All);
        check("a.mjs", "new Worker(new URL('./m', import.meta.url));", Lazy, Names::All);
        check("a.js", "require.resolve('./m');", Lazy, Names::All);
        assert_eq!(dependencies("a.js", "import(`./${nome}`);"), []);
    }

    #[test]
    fn paths_built_at_runtime_become_globs() {
        let globs = |source: &str| {
            facts("a.js", source).globs.into_iter().map(String::from).collect::<Vec<_>>()
        };
        assert_eq!(globs("import.meta.glob(['./a/*.js', './b.js']);"), ["./a/*.js", "./b.js"]);
        assert_eq!(globs("import(`./idiomas/${nome}.js`);"), ["./idiomas/*.js"]);
        assert_eq!(globs("require('../plugins/' + nome);"), ["../plugins/*"]);
        assert_eq!(globs("import(nome); require(nome); import('./fixo.js');"), [""; 0]);
    }

    #[test]
    fn other_relative_paths_are_mentions() {
        let source =
            "import a from './a'; new Worker(path.join(__dirname, 'w.js')); f('../x', 'y/z');";
        let mentions: Vec<_> =
            facts("a.js", source).mentions.into_iter().map(String::from).collect();
        assert_eq!(mentions, ["./w.js", "../x"]);
    }

    #[test]
    fn exports_know_how_they_are_used() {
        let source = "
            export const a = 1, { b } = o;
            export function c() { return a; }
            export async function d() { await x(); }
            const e = async () => { try { await x(); } catch (error) { log(error); } };
            export { e as f };
            @Injetavel() export class G {}
            export default e;
            export { h as i } from './m';
            export * as j from './m';
        ";
        let facts = facts("a.ts", source);
        let found: Vec<_> = facts
            .exports
            .iter()
            .map(|export| {
                let origin = match &export.origin {
                    ExportOrigin::Local(local) => format!(
                        "{}{}{}",
                        if local.is_used_locally { "usado " } else { "" },
                        if local.is_decorated { "decorado " } else { "" },
                        match local.async_function {
                            Some(AsyncFunction::MayReject) => "rejeita",
                            Some(AsyncFunction::HandlesErrors) => "trata",
                            None => "",
                        }
                    ),
                    ExportOrigin::Named { dependency, name } => format!("{dependency}:{name}"),
                    ExportOrigin::Namespace { dependency } => format!("{dependency}:*"),
                };
                (export.name.as_ref(), origin.trim().to_owned())
            })
            .collect();
        let expected = [
            ("a", "usado"),
            ("b", ""),
            ("c", ""),
            ("d", "rejeita"),
            ("f", "trata"),
            ("G", "decorado"),
            ("default", "trata"),
            ("i", "0:h"),
            ("j", "1:*"),
        ];
        assert_eq!(found, expected.map(|(name, origin)| (name, origin.to_owned())));
    }

    #[test]
    fn tells_module_systems_apart() {
        assert_eq!(facts("a.js", "export {};").syntax, ModuleSyntax::Esm);
        assert_eq!(facts("a.mjs", "f();").syntax, ModuleSyntax::Esm);
        assert_eq!(facts("a.js", "module.exports = 1;").syntax, ModuleSyntax::CommonJs);
        assert_eq!(facts("a.cjs", "f();").syntax, ModuleSyntax::CommonJs);
        assert_eq!(facts("a.js", "function f() {}").syntax, ModuleSyntax::Script);
    }
}
