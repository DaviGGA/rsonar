//! Símbolos declarados e nunca usados no arquivo.

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::semantic::{NodeId, SymbolId};
use oxc::span::GetSpan;

use crate::analysis::dependencies::ModuleSyntax;
use crate::diagnostics::{Confidence, Issue, RuleId};
use crate::semantic::{FileContext, usage};

/// Nomes que o JSX clássico usa sem mencionar: `<a/>` vira `React.createElement('a')`.
const JSX_FACTORIES: [&str; 5] = ["React", "Preact", "h", "jsx", "Fragment"];

pub fn check(ctx: &FileContext<'_>, syntax: ModuleSyntax) -> Vec<Issue> {
    let semantic = ctx.semantic();
    let scoping = semantic.scoping();
    // `eval` enxerga qualquer variável do escopo em que é chamado.
    let has_eval = scoping.root_unresolved_references().contains_key("eval");

    let mut issues = Vec::new();
    for symbol in scoping.symbol_ids() {
        let name = scoping.symbol_name(symbol);
        // O sublinhado é a convenção para "sei que não uso".
        if name.starts_with('_') || (JSX_FACTORIES.contains(&name) && has_jsx(ctx)) {
            continue;
        }
        let scope = scoping.symbol_scope_id(symbol);
        if scoping.symbol_flags(symbol).is_ambient()
            || scoping.scope_ancestors(scope).any(|it| scoping.scope_flags(it).is_ts_module_block())
        {
            continue;
        }
        let Some(kind) = kind_of(ctx, symbol) else { continue };
        let is_global = syntax == ModuleSyntax::Script && scope == scoping.root_scope_id();
        if is_global && kind == Kind::Type {
            continue;
        }
        if usage::is_used(semantic, symbol) || usage::is_exported(semantic, symbol) {
            continue;
        }

        let has_references = !scoping.get_resolved_reference_ids(symbol).is_empty();
        let (rule, message, suggestion) = describe(kind, name, has_references);
        let confidence =
            if is_global || has_eval { Confidence::Suspect } else { Confidence::Certain };
        let suggestion = if is_global {
            "O arquivo é um script, então o nome é global e pode ser usado por outro script ou pelo HTML."
        } else {
            suggestion
        };
        issues.push(
            ctx.issue(rule, scoping.symbol_span(symbol), message)
                .suggest(suggestion)
                .confidence(confidence),
        );
    }
    issues
}

fn has_jsx(ctx: &FileContext<'_>) -> bool {
    ctx.semantic()
        .nodes()
        .iter()
        .any(|node| matches!(node.kind(), AstKind::JSXElement(_) | AstKind::JSXFragment(_)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Import,
    Variable,
    Function,
    Class,
    Type,
}

fn describe(kind: Kind, name: &str, has_references: bool) -> (RuleId, String, &'static str) {
    match kind {
        Kind::Import => (
            RuleId::UnusedImport,
            format!("`{name}` é importado, mas nunca usado."),
            "Remova o nome do import. Se o módulo precisa ser executado, use `import 'modulo';`.",
        ),
        Kind::Variable if has_references => (
            RuleId::UnusedVariable,
            format!("`{name}` recebe valores, mas nunca é lida."),
            "Remova a variável e as atribuições a ela.",
        ),
        Kind::Variable => (
            RuleId::UnusedVariable,
            format!("`{name}` é declarada, mas nunca usada."),
            "Remova a variável, ou comece o nome com `_` se ela for intencional.",
        ),
        Kind::Function if has_references => (
            RuleId::UnusedFunction,
            format!("A função `{name}` só é mencionada dentro dela mesma."),
            "Remova a função.",
        ),
        Kind::Function => (
            RuleId::UnusedFunction,
            format!("A função `{name}` nunca é chamada nem referenciada."),
            "Remova a função.",
        ),
        Kind::Class => (
            RuleId::UnusedClass,
            format!("A classe `{name}` nunca é usada fora dela mesma."),
            "Remova a classe.",
        ),
        Kind::Type => {
            (RuleId::UnusedType, format!("O tipo `{name}` nunca é usado."), "Remova o tipo.")
        }
    }
}

/// O que o símbolo é, ou `None` se não usá-lo é aceitável: parâmetros, variáveis de `catch` e de
/// laços, assinaturas sem corpo, membros de enum.
fn kind_of(ctx: &FileContext<'_>, symbol: SymbolId) -> Option<Kind> {
    let semantic = ctx.semantic();
    let nodes = semantic.nodes();
    semantic.scoping().symbol_declarations(symbol).find_map(|declaration| {
        match nodes.kind(declaration) {
            AstKind::ImportSpecifier(_)
            | AstKind::ImportDefaultSpecifier(_)
            | AstKind::ImportNamespaceSpecifier(_)
            | AstKind::TSImportEqualsDeclaration(_) => Some(Kind::Import),
            AstKind::Function(function) => (function.is_function_declaration()
                && function.body.is_some())
            .then_some(Kind::Function),
            AstKind::Class(class) => {
                (class.is_declaration() && class.decorators.is_empty()).then_some(Kind::Class)
            }
            AstKind::TSTypeAliasDeclaration(_)
            | AstKind::TSInterfaceDeclaration(_)
            | AstKind::TSEnumDeclaration(_) => Some(Kind::Type),
            AstKind::VariableDeclarator(declarator) => {
                variable_kind(ctx, symbol, declaration, declarator)
            }
            _ => None,
        }
    })
}

fn variable_kind(
    ctx: &FileContext<'_>,
    symbol: SymbolId,
    node: NodeId,
    declarator: &VariableDeclarator<'_>,
) -> Option<Kind> {
    let nodes = ctx.semantic().nodes();
    // `using` existe pelo descarte no fim do escopo; a variável de um laço é obrigatória.
    let declaration = nodes.parent_id(node);
    if declarator.kind.is_using()
        || matches!(
            nodes.parent_kind(declaration),
            AstKind::ForInStatement(_) | AstKind::ForOfStatement(_)
        )
        || is_omitted_from_rest(&declarator.id, symbol)
    {
        return None;
    }
    let Some(init) = declarator.init.as_ref().map(Expression::get_inner_expression) else {
        return Some(Kind::Variable);
    };
    let is_require = match init {
        Expression::CallExpression(call) => call.is_require_call(),
        Expression::StaticMemberExpression(member) => member.object.is_require_call(),
        _ => false,
    };
    // Em `const a = exports.a = ...`, o nome local sobra, mas o valor é exportado.
    if let Expression::AssignmentExpression(assignment) = init {
        let target = ctx.text(assignment.left.span());
        if target.starts_with("exports.") || target.starts_with("module.exports") {
            return None;
        }
    }
    Some(match init {
        _ if is_require => Kind::Import,
        _ if !declarator.id.is_binding_identifier() => Kind::Variable,
        Expression::ClassExpression(_) => Kind::Class,
        init if init.is_function() => Kind::Function,
        _ => Kind::Variable,
    })
}

/// Em `const { senha, ...publico } = usuario`, `senha` existe para ficar de fora de `publico`.
fn is_omitted_from_rest(pattern: &BindingPattern<'_>, symbol: SymbolId) -> bool {
    match pattern {
        BindingPattern::BindingIdentifier(_) => false,
        BindingPattern::AssignmentPattern(it) => is_omitted_from_rest(&it.left, symbol),
        BindingPattern::ArrayPattern(it) => {
            it.elements.iter().flatten().any(|element| is_omitted_from_rest(element, symbol))
        }
        BindingPattern::ObjectPattern(it) => it.properties.iter().any(|property| {
            let is_direct = property
                .value
                .get_binding_identifier()
                .is_some_and(|id| id.symbol_id.get() == Some(symbol));
            (is_direct && it.rest.is_some()) || is_omitted_from_rest(&property.value, symbol)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::dependencies;
    use crate::testing::with_context;

    /// (regra, nome) de cada ocorrência, com `?` nas suspeitas.
    fn unused_in(file: &str, source: &str) -> Vec<String> {
        with_context(file, source, |ctx| {
            check(ctx, dependencies::extract(ctx).syntax)
                .iter()
                .map(|issue| {
                    let suspect = if issue.confidence == Confidence::Suspect { "?" } else { "" };
                    let name = issue.message.split('`').nth(1).unwrap_or_default();
                    format!("{}{suspect} {name}", issue.rule.id())
                })
                .collect()
        })
    }

    fn unused(source: &str) -> Vec<String> {
        unused_in("a.tsx", &format!("{source}\nexport {{}};"))
    }

    #[test]
    fn finds_each_kind_of_unused_symbol() {
        let source = "
            import a, { b, usado } from './m';
            import * as c from './n';
            import type { T } from './t';
            const d = require('./r');
            const e = usado, { f } = usado;
            function g() { g(); }
            const h = () => {};
            class I { x = new I(); }
            interface J {}
            type K = string;
            enum L { M }
        ";
        assert_eq!(
            unused(source),
            [
                "unused-import a",
                "unused-import b",
                "unused-import c",
                "unused-import T",
                "unused-import d",
                "unused-variable e",
                "unused-variable f",
                "unused-function g",
                "unused-function h",
                "unused-class I",
                "unused-type J",
                "unused-type K",
                "unused-type L",
            ]
        );
    }

    #[test]
    fn assigned_but_never_read() {
        assert_eq!(unused("let x = 1; x = 2; x++;"), ["unused-variable x"]);
        assert_eq!(unused("let x = 1; f(x);"), Vec::<String>::new());
        assert_eq!(
            unused("function f() { let y; return () => { y = 1; }; } f();"),
            ["unused-variable y"]
        );
    }

    #[test]
    fn accepts_intentional_patterns() {
        for source in [
            "f(function (a, b) {});",
            "try {} catch (e) {}",
            "for (const _ of xs) {} for (const k in o) n();",
            "const _ignorado = 1;",
            "const { senha, ...publico } = usuario; f(publico);",
            "f(function nomeada() {}); f(class Nomeada {});",
            "class A { constructor(private a: B) {} } new A(1);",
            "declare const x: number; declare function y(): void;",
            "declare global { interface Window { a: 1 } }",
            "function s(a: string): void; function s(a: any) {} s(1);",
            "@Registrar() class Servico {}",
            "export const publico = 1; export class P {} export type Q = 1;",
            "const x = 1; export { x };",
            "function f<T>(a: T) {} f(1);",
            "const a = exports.a = 1; const b = module.exports.b = () => {};",
        ] {
            assert_eq!(unused(source), Vec::<String>::new(), "{source}");
        }
    }

    #[test]
    fn jsx_uses_components_and_the_react_import() {
        let source = "import React from 'react'; import { A, B } from './a'; f(<A.X/>, <B/>);";
        assert_eq!(unused(source), Vec::<String>::new());
        assert_eq!(unused("import React from 'react';"), ["unused-import React"]);
    }

    #[test]
    fn types_count_as_uses() {
        let source = "import { A, B, c } from './a'; f<A>(null as B); type X = typeof c; g<X>();";
        assert_eq!(unused(source), Vec::<String>::new());
    }

    #[test]
    fn top_level_names_of_a_script_are_only_suspects() {
        let source = "function aoClicar() { var x; } var estado; ";
        assert_eq!(
            unused_in("a.js", source),
            ["unused-function? aoClicar", "unused-variable x", "unused-variable? estado"]
        );
        // Em CommonJS, o nível superior é local ao módulo.
        assert_eq!(unused_in("a.js", "function f() {} module.exports = 1;"), ["unused-function f"]);
        assert_eq!(unused_in("tipos.ts", "interface Global {}"), Vec::<String>::new());
    }

    #[test]
    fn eval_makes_everything_uncertain() {
        assert_eq!(unused("function f() { const x = 1; eval('x'); } f();"), ["unused-variable? x"]);
    }

    #[test]
    fn points_to_the_name() {
        with_context("a.js", "export {};\nlet um, dois;", |ctx| {
            let issues = check(ctx, ModuleSyntax::Esm);
            assert_eq!((issues[1].location.line, issues[1].location.column), (2, 9));
        });
    }
}
