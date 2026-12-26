//! Classes de um arquivo, na ordem em que aparecem.

use std::borrow::Cow;

use oxc::ast::AstKind;
use oxc::ast::ast::{BindingPattern, Class};
use oxc::semantic::{NodeId, Semantic};
use oxc::span::{GetSpan, Span};

#[derive(Debug)]
pub struct ClassInfo<'a> {
    pub node: NodeId,
    pub class: &'a Class<'a>,
    pub name: Cow<'a, str>,
}

impl ClassInfo<'_> {
    pub fn span(&self) -> Span {
        self.class.span
    }
}

pub fn collect_classes<'a>(semantic: &Semantic<'a>, source: &'a str) -> Vec<ClassInfo<'a>> {
    let nodes = semantic.nodes();
    nodes
        .iter()
        .filter_map(|node| {
            let AstKind::Class(class) = node.kind() else { return None };
            // `declare class` só descreve algo que existe em outro lugar.
            if class.declare {
                return None;
            }
            let name = match (&class.id, nodes.parent_kind(node.id())) {
                (Some(id), _) => Cow::Borrowed(id.name.as_str()),
                (None, AstKind::VariableDeclarator(declarator)) => match &declarator.id {
                    BindingPattern::BindingIdentifier(id) => Cow::Borrowed(id.name.as_str()),
                    _ => Cow::Borrowed("(anônima)"),
                },
                (None, AstKind::AssignmentExpression(assignment)) => {
                    Cow::Borrowed(assignment.left.span().source_text(source))
                }
                (None, AstKind::ExportDefaultDeclaration(_)) => Cow::Borrowed("default"),
                _ => Cow::Borrowed("(anônima)"),
            };
            Some(ClassInfo { node: node.id(), class, name })
        })
        .collect()
}
