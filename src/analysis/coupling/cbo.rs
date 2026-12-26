//! Métrica 4.3: CBO, acoplamento entre objetos (Chidamber e Kemerer, 1994).
//!
//! `CBO(C) = |T(C)| + |M(C)|`, contando só o que `C` usa (acoplamento de saída):
//!
//! - `T(C)`: classes e tipos distintos, diferentes de `C`, que `C` referencia. São classes e
//!   interfaces do próprio arquivo e nomes importados usados como classe ou tipo: `new X`,
//!   `extends X`, `implements X`, `instanceof X` ou uma anotação de tipo.
//! - `M(C)`: módulos de onde `C` só usa outras coisas, como funções e constantes. Cada módulo conta
//!   uma vez, e apenas se nenhum tipo dele já está em `T(C)`.
//!
//! Globais da linguagem e do ambiente (`Map`, `Promise`, `HTMLElement`) não contam. O que está em
//! uma classe aninhada pertence a ela, não à classe externa.

use oxc::ast::AstKind;
use oxc::semantic::{AstNodes, NodeId, SymbolId};
use oxc::span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::semantic::{ClassInfo, FileContext, ImportedName, Imports};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Dependency<'a> {
    Local(SymbolId, &'a str),
    /// Classe ou tipo de outro módulo: (módulo, nome exportado, nome exibido).
    Imported(&'a str, &'a str, &'a str),
}

/// Dependências de cada classe, em ordem alfabética. O CBO é a quantidade delas.
pub fn measure<'a>(
    ctx: &FileContext<'a>,
    classes: &[ClassInfo<'a>],
    imports: &Imports<'a>,
) -> Vec<Vec<String>> {
    if classes.is_empty() {
        return Vec::new();
    }
    let semantic = ctx.semantic();
    let scoping = semantic.scoping();
    let nodes = semantic.nodes();
    let class_index: FxHashMap<NodeId, usize> =
        classes.iter().enumerate().map(|(index, class)| (class.node, index)).collect();

    let mut types: Vec<FxHashSet<Dependency<'a>>> = vec![FxHashSet::default(); classes.len()];
    let mut modules: Vec<FxHashSet<&'a str>> = vec![FxHashSet::default(); classes.len()];

    for symbol in scoping.symbol_ids() {
        let flags = scoping.symbol_flags(symbol);
        let import = imports.get(symbol);
        if import.is_none() && !flags.is_class() && !flags.is_interface() {
            continue;
        }
        for reference in scoping.get_resolved_references(symbol) {
            let node = reference.node_id();
            let enclosing = nodes.ancestor_ids(node).find_map(|id| class_index.get(&id));
            let Some(&index) = enclosing else { continue };
            let owner = classes[index].class.id.as_ref().and_then(|id| id.symbol_id.get());
            if owner == Some(symbol) {
                continue;
            }
            // `AstNodes` guarda referências para a arena, então o nome vive tanto quanto a AST.
            let local_name = nodes.kind(node).span().source_text(ctx.source);
            let Some(import) = import else {
                types[index].insert(Dependency::Local(symbol, local_name));
                continue;
            };
            match type_usage(nodes, node, import.name) {
                Some(Usage::Whole) => {
                    let exported = match import.name {
                        ImportedName::Named(name) => name,
                        ImportedName::Default | ImportedName::Namespace => "default",
                    };
                    types[index].insert(Dependency::Imported(
                        import.specifier,
                        exported,
                        local_name,
                    ));
                }
                Some(Usage::Member(member)) => {
                    types[index].insert(Dependency::Imported(import.specifier, member, member));
                }
                None => {
                    modules[index].insert(import.specifier);
                }
            }
        }
    }

    types
        .into_iter()
        .zip(modules)
        .map(|(types, mut modules)| {
            let mut names = Vec::with_capacity(types.len() + modules.len());
            for dependency in types {
                match dependency {
                    Dependency::Local(_, name) => names.push(name.to_owned()),
                    Dependency::Imported(module, _, name) => {
                        modules.remove(module);
                        names.push(name.to_owned());
                    }
                }
            }
            names.extend(modules.into_iter().map(str::to_owned));
            names.sort_unstable();
            names
        })
        .collect()
}

enum Usage<'a> {
    /// O próprio nome é a classe ou o tipo.
    Whole,
    /// A classe ou o tipo é um membro do namespace: `ns.Classe`.
    Member(&'a str),
}

/// Se a referência aparece onde só cabe uma classe ou um tipo.
fn type_usage<'a>(
    nodes: &AstNodes<'a>,
    reference: NodeId,
    imported: ImportedName<'a>,
) -> Option<Usage<'a>> {
    if imported == ImportedName::Namespace {
        let member_id = nodes.parent_id(reference);
        match nodes.kind(member_id) {
            AstKind::StaticMemberExpression(member) if is_type_position(nodes, member_id) => {
                return Some(Usage::Member(member.property.name.as_str()));
            }
            AstKind::TSQualifiedName(name) => {
                return Some(Usage::Member(name.right.name.as_str()));
            }
            _ => {}
        }
    }
    is_type_position(nodes, reference).then_some(Usage::Whole)
}

fn is_type_position(nodes: &AstNodes<'_>, node: NodeId) -> bool {
    let span = nodes.kind(node).span();
    match nodes.parent_kind(node) {
        AstKind::NewExpression(new) => new.callee.span() == span,
        AstKind::Class(class) => class.super_class.as_ref().is_some_and(|it| it.span() == span),
        AstKind::BinaryExpression(binary) => {
            binary.operator.is_instance_of() && binary.right.span() == span
        }
        AstKind::TSClassImplements(_)
        | AstKind::TSTypeReference(_)
        | AstKind::TSQualifiedName(_)
        | AstKind::TSTypeQuery(_) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::collect_classes;
    use crate::testing::with_context;

    fn dependencies(source: &str) -> Vec<Vec<String>> {
        with_context("a.ts", source, |ctx| {
            let classes = collect_classes(ctx.semantic(), ctx.source);
            measure(ctx, &classes, &Imports::collect(ctx.semantic()))
        })
    }

    #[test]
    fn an_isolated_class_has_no_coupling() {
        let source = "class A { x = new Map<string, Date>(); m() { return Math.max(1, 2); } }";
        assert_eq!(dependencies(source), [Vec::<String>::new()]);
    }

    #[test]
    fn counts_each_kind_of_dependency_once() {
        let source = "
            import { Repo, type User } from './repo';
            import Base from './base';
            import { Logger } from 'logger';
            import { format, parse } from './text';
            interface Options { a: string }
            class Helper {}
            class Service extends Base implements Options {
                a = '';
                constructor(private repo: Repo, options: Options) { super(); new Helper(); new Helper(); }
                find(id: string): User { return parse(format(id)); }
                check(e: unknown) { return e instanceof Logger; }
            }
        ";
        // T = Base, Options, Repo, Helper, User, Logger. M = ./text (duas funções, um módulo).
        assert_eq!(
            dependencies(source)[1],
            ["./text", "Base", "Helper", "Logger", "Options", "Repo", "User"]
        );
    }

    #[test]
    fn a_module_is_not_counted_again_when_one_of_its_types_is() {
        let source = "
            import { Repo, connect } from './repo';
            class A { r = new Repo(); m() { connect(); } }
        ";
        assert_eq!(dependencies(source), [["Repo"]]);
    }

    #[test]
    fn a_class_does_not_depend_on_itself() {
        let source = "class A { static create(): A { return new A(); } }";
        assert_eq!(dependencies(source), [Vec::<String>::new()]);
    }

    #[test]
    fn namespaces_expose_each_class_separately() {
        let source = "
            import * as db from './db';
            class A extends db.Base { t: db.Table = new db.Table(); m() { db.connect(); } }
            class B { m() { db.connect(); db.close(); } }
        ";
        assert_eq!(dependencies(source), [vec!["Base", "Table"], vec!["./db"]]);
    }

    #[test]
    fn commonjs_requires_count_as_imports() {
        let source = "
            const { Repo } = require('./repo');
            const Base = require('./base');
            const util = require('util');
            class A extends Base { m() { return util.inspect(new Repo()); } }
        ";
        assert_eq!(dependencies(source), [["Base", "Repo", "util"]]);
    }

    #[test]
    fn nested_classes_own_what_they_use() {
        let source = "
            import { X } from './x';
            class A { m() { return class B { x = new X(); }; } }
        ";
        assert_eq!(dependencies(source), [vec![], vec!["X"]]);
    }

    #[test]
    fn unused_imports_do_not_couple_the_class() {
        assert_eq!(
            dependencies("import { X } from './x'; new X(); class A {}"),
            [Vec::<String>::new()]
        );
    }
}
