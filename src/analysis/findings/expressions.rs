//! O que se sabe sobre uma expressão sem executá-la.

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::ast_visit::Visit;
use oxc::semantic::Scoping;
use oxc::span::ContentEq;
use oxc::syntax::operator::{AssignmentOperator, LogicalOperator, UnaryOperator};

/// Se as duas expressões são iguais e sempre produzem o mesmo valor.
pub fn same_value<'a>(a: &Expression<'a>, b: &Expression<'a>) -> bool {
    a.content_eq(b) && is_repeatable(a)
}

/// Se avaliar a expressão duas vezes dá o mesmo resultado, sem efeitos colaterais.
fn is_repeatable<'a>(expression: &Expression<'a>) -> bool {
    struct Effects(bool);
    impl<'a> Visit<'a> for Effects {
        fn enter_node(&mut self, kind: AstKind<'a>) {
            self.0 |= matches!(
                kind,
                AstKind::CallExpression(_)
                    | AstKind::NewExpression(_)
                    | AstKind::TaggedTemplateExpression(_)
                    | AstKind::ImportExpression(_)
                    | AstKind::UpdateExpression(_)
                    | AstKind::AssignmentExpression(_)
                    | AstKind::AwaitExpression(_)
                    | AstKind::YieldExpression(_)
                    // Cada avaliação cria um objeto diferente.
                    | AstKind::ObjectExpression(_)
                    | AstKind::ArrayExpression(_)
                    | AstKind::RegExpLiteral(_)
                    | AstKind::Function(_)
                    | AstKind::ArrowFunctionExpression(_)
                    | AstKind::Class(_)
                    | AstKind::JSXElement(_)
                    | AstKind::JSXFragment(_)
            );
        }
    }
    let mut effects = Effects(false);
    effects.visit_expression(expression);
    !effects.0
}

/// Se a expressão é sempre verdadeira ou sempre falsa em uma condição.
///
/// Variáveis nunca são avaliadas, nem mesmo constantes: `if (DEPURAR)` é uma chave deliberada.
pub fn truthiness(expression: &Expression<'_>, scoping: &Scoping) -> Option<bool> {
    let truth = |expression: &Expression<'_>| truthiness(expression, scoping);
    match expression.get_inner_expression() {
        Expression::BooleanLiteral(it) => Some(it.value),
        Expression::NullLiteral(_) => Some(false),
        Expression::NumericLiteral(it) => Some(it.value != 0.0 && !it.value.is_nan()),
        Expression::BigIntLiteral(it) => Some(it.value != "0"),
        Expression::StringLiteral(it) => Some(!it.value.is_empty()),
        Expression::TemplateLiteral(it) => {
            if it.quasis.iter().any(|quasi| !quasi.value.raw.is_empty()) {
                Some(true)
            } else {
                it.expressions.is_empty().then_some(false)
            }
        }
        Expression::ArrayExpression(_)
        | Expression::ObjectExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::RegExpLiteral(_)
        | Expression::NewExpression(_)
        | Expression::JSXElement(_)
        | Expression::JSXFragment(_) => Some(true),
        Expression::Identifier(it) if is_global(it, scoping) => match it.name.as_str() {
            "undefined" | "NaN" => Some(false),
            "Infinity" => Some(true),
            _ => None,
        },
        Expression::UnaryExpression(it) => match it.operator {
            UnaryOperator::LogicalNot => truth(&it.argument).map(|value| !value),
            UnaryOperator::Void => Some(false),
            // `typeof` nunca devolve uma string vazia.
            UnaryOperator::Typeof => Some(true),
            _ => None,
        },
        Expression::AssignmentExpression(it) if it.operator == AssignmentOperator::Assign => {
            truth(&it.right)
        }
        Expression::SequenceExpression(it) => it.expressions.last().and_then(truth),
        Expression::LogicalExpression(it) => match (it.operator, truth(&it.left), truth(&it.right))
        {
            (LogicalOperator::And, Some(false), _) | (LogicalOperator::And, _, Some(false)) => {
                Some(false)
            }
            (LogicalOperator::And, Some(true), Some(true)) => Some(true),
            (LogicalOperator::Or, Some(true), _) | (LogicalOperator::Or, _, Some(true)) => {
                Some(true)
            }
            (LogicalOperator::Or, Some(false), Some(false)) => Some(false),
            _ => None,
        },
        Expression::ConditionalExpression(it) => {
            let consequent = truth(&it.consequent)?;
            (truth(&it.alternate)? == consequent).then_some(consequent)
        }
        _ => None,
    }
}

/// Se o identificador não foi declarado no arquivo e, portanto, é o nome global.
pub fn is_global(identifier: &IdentifierReference<'_>, scoping: &Scoping) -> bool {
    identifier
        .reference_id
        .get()
        .is_some_and(|reference| scoping.get_reference(reference).symbol_id().is_none())
}

/// Se a expressão é o global de nome `name`.
pub fn is_global_name(expression: &Expression<'_>, name: &str, scoping: &Scoping) -> bool {
    matches!(expression, Expression::Identifier(it) if it.name == name && is_global(it, scoping))
}

/// Texto que não depende de nenhum valor de execução.
pub fn is_constant_text(expression: &Expression<'_>) -> bool {
    match expression.get_inner_expression() {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::NullLiteral(_) => true,
        Expression::TemplateLiteral(it) => it.expressions.iter().all(is_constant_text),
        Expression::BinaryExpression(it) => {
            is_constant_text(&it.left) && is_constant_text(&it.right)
        }
        Expression::ConditionalExpression(it) => {
            is_constant_text(&it.consequent) && is_constant_text(&it.alternate)
        }
        _ => false,
    }
}

/// Se a expressão monta um texto a partir de partes fixas e dinâmicas.
pub fn is_interpolated_text(expression: &Expression<'_>) -> bool {
    match expression.get_inner_expression() {
        Expression::TemplateLiteral(it) => !it.expressions.iter().all(is_constant_text),
        Expression::BinaryExpression(it) => {
            it.operator == BinaryOperator::Addition
                && (has_text(&it.left) || has_text(&it.right))
                && !is_constant_text(expression)
        }
        _ => false,
    }
}

fn has_text(expression: &Expression<'_>) -> bool {
    match expression.get_inner_expression() {
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => true,
        Expression::BinaryExpression(it) => has_text(&it.left) || has_text(&it.right),
        _ => false,
    }
}
