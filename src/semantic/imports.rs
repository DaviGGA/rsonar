//! De qual módulo vem cada nome importado, seja por `import` ou por `require`.

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::semantic::{Semantic, SymbolId};
use rustc_hash::FxHashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportedName<'a> {
    Named(&'a str),
    Default,
    /// `import * as ns` ou `const ns = require(...)`: o módulo inteiro.
    Namespace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Import<'a> {
    pub specifier: &'a str,
    pub name: ImportedName<'a>,
}

/// Símbolos do arquivo que foram importados de outro módulo.
#[derive(Debug, Default)]
pub struct Imports<'a>(FxHashMap<SymbolId, Import<'a>>);

impl<'a> Imports<'a> {
    pub fn collect(semantic: &Semantic<'a>) -> Self {
        let mut imports = Self::default();
        for statement in &semantic.nodes().program().body {
            match statement {
                Statement::ImportDeclaration(declaration) => imports.add_declaration(declaration),
                Statement::TSImportEqualsDeclaration(declaration) => {
                    if let TSModuleReference::ExternalModuleReference(reference) =
                        &declaration.module_reference
                    {
                        let specifier = reference.expression.value.as_str();
                        imports.add(&declaration.id, specifier, ImportedName::Namespace);
                    }
                }
                _ => {}
            }
        }
        imports.add_requires(semantic);
        imports
    }

    pub fn get(&self, symbol: SymbolId) -> Option<Import<'a>> {
        self.0.get(&symbol).copied()
    }

    /// O import a que um identificador se refere.
    pub fn resolve(
        &self,
        semantic: &Semantic<'a>,
        identifier: &IdentifierReference<'a>,
    ) -> Option<Import<'a>> {
        let reference = semantic.scoping().get_reference(identifier.reference_id.get()?);
        self.get(reference.symbol_id()?)
    }

    fn add(&mut self, local: &BindingIdentifier<'a>, specifier: &'a str, name: ImportedName<'a>) {
        if let Some(symbol) = local.symbol_id.get() {
            self.0.insert(symbol, Import { specifier, name });
        }
    }

    fn add_declaration(&mut self, declaration: &ImportDeclaration<'a>) {
        let source = declaration.source.value.as_str();
        for specifier in declaration.specifiers.iter().flatten() {
            let name = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    match specifier.imported.name().as_str() {
                        "default" => ImportedName::Default,
                        name => ImportedName::Named(name),
                    }
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => ImportedName::Default,
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => ImportedName::Namespace,
            };
            self.add(specifier.local(), source, name);
        }
    }

    /// `const a = require('m')`, `const { a } = require('m')` e `const a = require('m').a`.
    fn add_requires(&mut self, semantic: &Semantic<'a>) {
        let scoping = semantic.scoping();
        let nodes = semantic.nodes();
        let Some(references) = scoping.root_unresolved_references().get("require") else {
            return;
        };
        for &reference in references {
            let identifier = scoping.get_reference(reference).node_id();
            let call_id = nodes.parent_id(identifier);
            let AstKind::CallExpression(call) = nodes.kind(call_id) else { continue };
            let Some(specifier) = require_specifier(call) else { continue };

            let mut parent = nodes.parent_kind(call_id);
            let mut member = None;
            if let AstKind::StaticMemberExpression(access) = parent {
                member = Some(access.property.name.as_str());
                parent = nodes.parent_kind(nodes.parent_id(call_id));
            }
            let AstKind::VariableDeclarator(declarator) = parent else { continue };
            match (&declarator.id, member) {
                (BindingPattern::BindingIdentifier(id), None) => {
                    self.add(id, specifier, ImportedName::Namespace);
                }
                (BindingPattern::BindingIdentifier(id), Some(name)) => {
                    self.add(id, specifier, ImportedName::Named(name));
                }
                (BindingPattern::ObjectPattern(pattern), None) => {
                    for property in &pattern.properties {
                        if let PropertyKey::StaticIdentifier(key) = &property.key
                            && let Some(id) = property.value.get_binding_identifier()
                        {
                            self.add(id, specifier, ImportedName::Named(key.name.as_str()));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// O módulo pedido por `require('literal')`. Quem chama garante que `require` é o global.
pub fn require_specifier<'a>(call: &CallExpression<'a>) -> Option<&'a str> {
    let [argument] = call.arguments.as_slice() else { return None };
    match (&call.callee, argument) {
        (Expression::Identifier(callee), Argument::StringLiteral(literal))
            if callee.name == "require" =>
        {
            Some(literal.value.as_str())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    #[test]
    fn maps_every_import_form_to_its_module() {
        let source = "
            import d, { a, b as c, default as e } from './m';
            import * as ns from './n';
            import type { T } from './t';
            import eq = require('./eq');
            const whole = require('./r');
            const { x, y: z } = require('./s');
            const one = require('./u').one;
            let local = 1;
            function f(require: any) { const fake = require('./nao'); return fake; }
        ";
        with_context("a.ts", source, |ctx| {
            let semantic = ctx.semantic();
            let imports = Imports::collect(semantic);
            let scoping = semantic.scoping();
            let mut found: Vec<_> = scoping
                .symbol_ids()
                .filter_map(|symbol| {
                    let import = imports.get(symbol)?;
                    Some((scoping.symbol_name(symbol), import.specifier, import.name))
                })
                .collect();
            found.sort_by_key(|entry| entry.0);
            use ImportedName::*;
            assert_eq!(
                found,
                [
                    ("T", "./t", Named("T")),
                    ("a", "./m", Named("a")),
                    ("c", "./m", Named("b")),
                    ("d", "./m", Default),
                    ("e", "./m", Default),
                    ("eq", "./eq", Namespace),
                    ("ns", "./n", Namespace),
                    ("one", "./u", Named("one")),
                    ("whole", "./r", Namespace),
                    ("x", "./s", Named("x")),
                    ("z", "./s", Named("y")),
                ]
            );
        });
    }
}
