//! Se um símbolo é realmente usado, e não apenas mencionado.

use oxc::ast::AstKind;
use oxc::ast::ast::VariableDeclarator;
use oxc::semantic::{AstNodes, NodeId, Reference, Semantic, SymbolId};
use oxc::span::{GetSpan, Span};

/// Se algum código do arquivo depende do símbolo.
///
/// Não contam como uso: exportá-lo, mencioná-lo dentro da própria declaração (recursão) e escrever
/// nele sem nunca ler o valor.
pub fn is_used(semantic: &Semantic<'_>, symbol: SymbolId) -> bool {
    let nodes = semantic.nodes();
    let scoping = semantic.scoping();
    let own_span = own_span(nodes.kind(scoping.symbol_declaration(symbol)));
    scoping.get_resolved_references(symbol).any(|reference| {
        let node = reference.node_id();
        is_observed(nodes, reference)
            && !is_export(nodes.parent_kind(node))
            && !own_span.is_some_and(|own| own.contains_inclusive(nodes.kind(node).span()))
    })
}

/// Se o símbolo é exportado pelo módulo ou por um namespace TypeScript.
pub fn is_exported(semantic: &Semantic<'_>, symbol: SymbolId) -> bool {
    let nodes = semantic.nodes();
    let scoping = semantic.scoping();
    let is_exported_declaration = |declaration: NodeId| {
        let parent = nodes.parent_id(declaration);
        match nodes.kind(parent) {
            AstKind::VariableDeclaration(_) => is_export(nodes.parent_kind(parent)),
            kind => is_export(kind),
        }
    };
    scoping.symbol_declarations(symbol).any(is_exported_declaration)
        || scoping
            .get_resolved_references(symbol)
            .any(|reference| is_export(nodes.parent_kind(reference.node_id())))
}

fn is_export(kind: AstKind<'_>) -> bool {
    matches!(
        kind,
        AstKind::ExportNamedDeclaration(_)
            | AstKind::ExportDefaultDeclaration(_)
            | AstKind::ExportSpecifier(_)
            | AstKind::TSExportAssignment(_)
    )
}

/// Trecho em que uma menção ao símbolo é recursão.
fn own_span(declaration: AstKind<'_>) -> Option<Span> {
    match declaration {
        AstKind::Function(function) => Some(function.span),
        AstKind::Class(class) => Some(class.span),
        AstKind::VariableDeclarator(VariableDeclarator { init: Some(init), .. })
            if init.get_inner_expression().is_function() =>
        {
            Some(init.span())
        }
        _ => None,
    }
}

/// Se o valor lido chega a algum lugar. Em `x++;` e `x += 1;` ele só volta para `x`.
fn is_observed(nodes: &AstNodes<'_>, reference: &Reference) -> bool {
    let flags = reference.flags();
    if !flags.is_write() {
        return true;
    }
    if !flags.is_read() {
        return false;
    }
    let operation = nodes.parent_id(reference.node_id());
    !is_discarded(nodes, operation)
}

/// Se o valor da expressão se perde, por ela ser um comando inteiro.
///
/// O corpo de `x => x > 1` também é um `ExpressionStatement` na AST do Oxc, mas o valor dele é
/// devolvido.
pub fn is_discarded(nodes: &AstNodes<'_>, expression: NodeId) -> bool {
    let statement = nodes.parent_id(expression);
    if !matches!(nodes.kind(statement), AstKind::ExpressionStatement(_)) {
        return false;
    }
    let body = nodes.parent_id(statement);
    let is_returned = matches!(nodes.kind(body), AstKind::FunctionBody(_))
        && matches!(
            nodes.parent_kind(body),
            AstKind::ArrowFunctionExpression(arrow) if arrow.expression
        );
    !is_returned
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    /// (usado, exportado) para o símbolo `a` do nível superior.
    fn usage_of_a(source: &str) -> (bool, bool) {
        with_context("a.ts", source, |ctx| {
            let semantic = ctx.semantic();
            let symbol = semantic.scoping().get_root_binding("a".into()).expect("sem símbolo a");
            (is_used(semantic, symbol), is_exported(semantic, symbol))
        })
    }

    #[test]
    fn reads_and_types_are_uses() {
        for source in [
            "const a = 1; f(a);",
            "const a = 1; type T = typeof a;",
            "interface a {} let x: a; x;",
            "let a = 1; f(a++);",
            "let a = 1; const b = (a += 1);",
            "let a; const f = () => (a ??= g());",
            "const a = {}; a.b = 1;",
            "import a from 'x'; <T>a();",
        ] {
            assert_eq!(usage_of_a(source), (true, false), "{source}");
        }
    }

    #[test]
    fn writes_and_recursion_are_not_uses() {
        for source in [
            "let a; a = 1;",
            "let a = 1; a++;",
            "let a = 1; a += 1;",
            "let a = 1; const f = () => { a += 1; };",
            "let a; [a] = f();",
            "function a() { a(); }",
            "const a = () => a();",
            "class a { m() { return new a(); } }",
        ] {
            assert_eq!(usage_of_a(source), (false, false), "{source}");
        }
    }

    #[test]
    fn recognizes_every_export_form() {
        for source in [
            "export const a = 1;",
            "export function a() {}",
            "export default class a {}",
            "const a = 1; export { a };",
            "const a = 1; export { a as b };",
            "const a = 1; export default a;",
            "const a = 1; export = a;",
            "export interface a {}",
        ] {
            assert_eq!(usage_of_a(source), (false, true), "{source}");
        }
    }
}
