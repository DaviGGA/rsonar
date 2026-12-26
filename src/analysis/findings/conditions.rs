//! Condições constantes e comparações suspeitas.

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::semantic::NodeId;
use oxc::span::{GetSpan, Span};
use oxc::syntax::operator::{AssignmentOperator, LogicalOperator, UnaryOperator};

use super::Checker;
use super::expressions::{is_global_name, same_value, truthiness};
use crate::diagnostics::RuleId;
use crate::semantic::flow;

const TYPEOF_RESULTS: [&str; 8] =
    ["undefined", "object", "boolean", "number", "string", "function", "symbol", "bigint"];

impl<'a> Checker<'_, 'a> {
    /// Condição de `if` ou `?:` com resultado conhecido.
    pub(super) fn constant_test(&mut self, test: &Expression<'a>) {
        let Some(value) = truthiness(test, self.semantic().scoping()) else { return };
        // `if (a === 'x' || 'y')`: falta repetir a comparação.
        if let Expression::LogicalExpression(logical) = test
            && logical.operator.is_or()
            && logical.right.is_literal()
            && let Expression::BinaryExpression(comparison) = &logical.left
            && comparison.operator.is_equality()
        {
            let subject = self.snippet(comparison.left.span());
            let literal = self.snippet(logical.right.span());
            let operator = comparison.operator.as_str();
            self.report(
                RuleId::ConstantCondition,
                test.span(),
                format!(
                    "A condição é sempre verdadeira: `{literal}` sozinho não é comparado com nada."
                ),
                &format!("Repita a comparação: `|| {subject} {operator} {literal}`."),
            );
            return;
        }
        let value = if value { "verdadeira" } else { "falsa" };
        self.report(
            RuleId::ConstantCondition,
            test.span(),
            format!("A condição `{}` é sempre {value}.", self.snippet(test.span())),
            "Remova a condição ou corrija a expressão.",
        );
    }

    /// Condição de laço. `while (true)` e `do {} while (false)` são idiomas, não enganos.
    pub(super) fn constant_loop_test(&mut self, test: &Expression<'a>) {
        if !flow::is_always_true(test) && !matches!(test, Expression::BooleanLiteral(_)) {
            self.constant_test(test);
        }
    }

    pub(super) fn assignment_in_condition(&mut self, it: &IfStatement<'a>) {
        let Expression::AssignmentExpression(assignment) = &it.test else { return };
        if assignment.operator != AssignmentOperator::Assign {
            return;
        }
        // Parênteses duplos, `if ((a = b))`, dizem que a atribuição é intencional.
        let before = self.ctx.text(Span::new(it.span.start, it.test.span().start));
        if before.matches('(').count() > 1 {
            return;
        }
        let target = self.snippet(assignment.left.span());
        self.report(
            RuleId::AssignmentInCondition,
            assignment.span,
            format!("A condição atribui um valor a `{target}` em vez de comparar."),
            "Use `===` para comparar, ou parênteses duplos se a atribuição for intencional.",
        );
    }

    pub(super) fn comparison_as_statement(&mut self, it: &ExpressionStatement<'a>) {
        let Expression::BinaryExpression(comparison) = &it.expression else { return };
        if comparison.operator.is_equality() || comparison.operator.is_compare() {
            self.report(
                RuleId::ComparisonAsStatement,
                it.span,
                format!("O resultado de `{}` não é usado.", self.snippet(comparison.span)),
                "Se a intenção era atribuir, use `=`.",
            );
        }
    }

    pub(super) fn binary_expression(&mut self, it: &BinaryExpression<'a>) {
        if it.operator.is_equality() || it.operator.is_compare() {
            self.comparison(it);
        } else if it.operator.is_in() || it.operator.is_instance_of() {
            self.unsafe_negation(it);
        } else if matches!(
            it.operator,
            BinaryOperator::Subtraction | BinaryOperator::Division | BinaryOperator::Remainder
        ) && !it.left.is_literal()
            && same_value(&it.left, &it.right)
        {
            self.identical_operands(
                it.span,
                &it.left,
                it.operator.as_str(),
                "Revise os operandos.",
            );
        }
    }

    /// Uma comparação recebe no máximo uma ocorrência, a mais específica.
    fn comparison(&mut self, it: &BinaryExpression<'a>) {
        let sides = [(&it.left, &it.right), (&it.right, &it.left)];
        let negated =
            matches!(it.operator, BinaryOperator::Inequality | BinaryOperator::StrictInequality);
        let outcome = if negated { "verdadeira" } else { "falsa" };

        if sides.iter().any(|(side, _)| self.is_nan(side)) {
            self.report(
                RuleId::NanComparison,
                it.span,
                format!("A comparação é sempre {outcome}: NaN é diferente de qualquer valor."),
                "Use `Number.isNaN(valor)`.",
            );
            return;
        }
        if it.operator.is_equality() {
            for (side, other) in sides {
                if is_typeof(side)
                    && let Some(problem) = self.typeof_problem(other)
                {
                    self.report(
                        RuleId::InvalidTypeof,
                        it.span,
                        format!("A comparação é sempre {outcome}: {problem}."),
                        "Compare com um dos resultados de `typeof`, como \"undefined\" ou \"object\".",
                    );
                    return;
                }
            }
            if sides.iter().any(|(side, _)| creates_object(side)) {
                self.report(
                    RuleId::NewObjectComparison,
                    it.span,
                    "A comparação é feita por referência com um objeto que acabou de ser criado."
                        .to_owned(),
                    "Compare o conteúdo, por exemplo pelo `length` ou por uma chave.",
                );
                return;
            }
        }
        if !it.left.is_literal() && same_value(&it.left, &it.right) {
            // `x !== x` só é verdadeiro para NaN e é a forma clássica de testá-lo.
            let tests_nan = negated && it.left.is_identifier_reference();
            if !tests_nan {
                let suggestion = "Corrija um dos lados da comparação.";
                self.identical_operands(it.span, &it.left, it.operator.as_str(), suggestion);
            }
            return;
        }
        if matches!(it.operator, BinaryOperator::Equality | BinaryOperator::Inequality) {
            self.loose_equality(it);
        }
    }

    fn loose_equality(&mut self, it: &BinaryExpression<'a>) {
        // `== null` é a forma curta de testar null e undefined; com typeof ou dois literais, os
        // tipos já são conhecidos.
        let is_safe = |side: &Expression<'a>| side.is_null_or_undefined() || is_typeof(side);
        if is_safe(&it.left)
            || is_safe(&it.right)
            || (it.left.is_literal() && it.right.is_literal())
        {
            return;
        }
        let strict = if it.operator == BinaryOperator::Equality { "===" } else { "!==" };
        self.report(
            RuleId::LooseEquality,
            it.span,
            format!("`{}` compara com conversão de tipos.", it.operator.as_str()),
            &format!("Use `{strict}`."),
        );
    }

    fn is_nan(&self, expression: &Expression<'a>) -> bool {
        let scoping = self.semantic().scoping();
        match expression {
            Expression::StaticMemberExpression(member) => {
                member.property.name == "NaN" && is_global_name(&member.object, "Number", scoping)
            }
            _ => is_global_name(expression, "NaN", scoping),
        }
    }

    fn typeof_problem(&self, compared: &Expression<'a>) -> Option<String> {
        match compared {
            Expression::StringLiteral(it) if !TYPEOF_RESULTS.contains(&it.value.as_str()) => {
                Some(format!("`typeof` nunca devolve \"{}\"", it.value))
            }
            Expression::NullLiteral(_) => Some("`typeof` sempre devolve uma string".to_owned()),
            _ if is_global_name(compared, "undefined", self.semantic().scoping()) => {
                Some("`typeof` devolve a string \"undefined\", não o valor".to_owned())
            }
            _ => None,
        }
    }

    fn unsafe_negation(&mut self, it: &BinaryExpression<'a>) {
        let Expression::UnaryExpression(left) = &it.left else { return };
        // Com parênteses, `(!a) in b`, a expressão começa antes do operando.
        if left.operator != UnaryOperator::LogicalNot || it.span.start != left.span.start {
            return;
        }
        let operator = it.operator.as_str();
        let operand = self.snippet(left.argument.span());
        let right = self.snippet(it.right.span());
        self.report(
            RuleId::UnsafeNegation,
            it.span,
            format!("A negação vale só para `{operand}`, não para o resultado de `{operator}`."),
            &format!("Use `!({operand} {operator} {right})`."),
        );
    }

    fn identical_operands(
        &mut self,
        span: Span,
        operand: &Expression<'a>,
        operator: &str,
        suggestion: &str,
    ) {
        let operand = self.snippet(operand.span());
        self.report(
            RuleId::IdenticalOperands,
            span,
            format!("Os dois lados de `{operator}` são iguais: `{operand}`."),
            suggestion,
        );
    }

    pub(super) fn logical_expression(&mut self, node: NodeId, it: &LogicalExpression<'a>) {
        let previous = chain_operands(&it.left, it.operator);
        // Em `a && a.b && a`, o último `a` é o valor devolvido, não uma repetição. Já uma comparação
        // repetida não acrescenta nada em nenhuma posição da cadeia.
        let candidates = match &it.right {
            Expression::BinaryExpression(_) => previous.as_slice(),
            _ => &previous[previous.len() - 1..],
        };
        if !it.right.is_literal() && candidates.iter().any(|operand| same_value(operand, &it.right))
        {
            self.identical_operands(
                it.span,
                &it.right,
                it.operator.as_str(),
                "Remova a repetição ou corrija um dos operandos.",
            );
        }
        // `a < b ?? c` é lido como `(a < b) ?? c`, e uma comparação nunca é nula.
        if it.operator.is_coalesce() && is_never_nullish(&it.left) {
            let left = self.snippet(it.left.span());
            let right = self.snippet(it.right.span());
            self.report(
                RuleId::ConstantCondition,
                it.span,
                format!("`{left}` nunca é nulo, então `{right}` nunca é usado."),
                "Remova o `??`, ou use parênteses para aplicá-lo ao operando certo.",
            );
        }
        // As contradições são procuradas uma vez por cadeia, a partir do operador mais externo.
        let is_chain_end = !matches!(
            self.semantic().nodes().parent_kind(node),
            AstKind::LogicalExpression(parent) if parent.operator == it.operator
        );
        if is_chain_end && !it.operator.is_coalesce() {
            let mut operands = previous;
            operands.push(&it.right);
            self.contradiction(it.operator, &operands);
        }
    }

    fn contradiction(&mut self, operator: LogicalOperator, operands: &[&Expression<'a>]) {
        // Cadeias longas são listas de valores aceitos; o custo é quadrático e não há o que achar.
        const MAX_OPERANDS: usize = 12;
        let comparisons: Vec<_> = operands
            .iter()
            .take(MAX_OPERANDS)
            .filter_map(|operand| Comparison::new(operand))
            .collect();
        for (index, a) in comparisons.iter().enumerate() {
            for b in &comparisons[index + 1..] {
                if !same_value(a.subject, b.subject) || !a.contradicts(b, operator) {
                    continue;
                }
                let span = a.span.merge(b.span);
                let (result, alternative) =
                    if operator.is_and() { ("falsa", "`||`") } else { ("verdadeira", "`&&`") };
                self.report(
                    RuleId::ContradictoryComparison,
                    span,
                    format!(
                        "`{}` {} `{}` é sempre {result}.",
                        self.snippet(a.span),
                        operator.as_str(),
                        self.snippet(b.span)
                    ),
                    &format!("Provavelmente o operador deveria ser {alternative}."),
                );
                return;
            }
        }
    }
}

fn is_typeof(expression: &Expression<'_>) -> bool {
    matches!(expression, Expression::UnaryExpression(it) if it.operator == UnaryOperator::Typeof)
}

fn creates_object(expression: &Expression<'_>) -> bool {
    matches!(
        expression.get_inner_expression(),
        Expression::ArrayExpression(_)
            | Expression::ObjectExpression(_)
            | Expression::FunctionExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::ClassExpression(_)
            | Expression::RegExpLiteral(_)
            | Expression::NewExpression(_)
    )
}

/// Se o valor nunca é `null` nem `undefined`, qualquer que seja a execução.
fn is_never_nullish(expression: &Expression<'_>) -> bool {
    match expression.get_inner_expression() {
        Expression::UnaryExpression(it) => !it.operator.is_void(),
        Expression::BooleanLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::BinaryExpression(_)
        | Expression::UpdateExpression(_) => true,
        other => creates_object(other),
    }
}

/// `[a, b, c]` para `a || b || c`.
fn chain_operands<'e, 'a>(
    expression: &'e Expression<'a>,
    operator: LogicalOperator,
) -> Vec<&'e Expression<'a>> {
    match expression {
        Expression::LogicalExpression(it) if it.operator == operator => {
            let mut operands = chain_operands(&it.left, operator);
            operands.push(&it.right);
            operands
        }
        _ => vec![expression],
    }
}

/// Comparação de uma expressão com um literal, escrita com a expressão à esquerda.
struct Comparison<'e, 'a> {
    subject: &'e Expression<'a>,
    operator: BinaryOperator,
    literal: Literal<'e>,
    span: Span,
}

#[derive(PartialEq)]
enum Literal<'e> {
    Text(&'e str),
    Number(f64),
    Boolean(bool),
    Null,
}

impl<'e, 'a> Comparison<'e, 'a> {
    fn new(expression: &'e Expression<'a>) -> Option<Self> {
        let Expression::BinaryExpression(it) = expression else { return None };
        if let Some(literal) = Literal::new(&it.right) {
            Some(Self { subject: &it.left, operator: it.operator, literal, span: it.span })
        } else {
            let literal = Literal::new(&it.left)?;
            Some(Self { subject: &it.right, operator: flip(it.operator)?, literal, span: it.span })
        }
    }

    /// Se `self && other` é sempre falso, ou `self || other` é sempre verdadeiro.
    fn contradicts(&self, other: &Self, operator: LogicalOperator) -> bool {
        use BinaryOperator::*;
        // Só a igualdade estrita é transitiva: `x == 0 && x == ''` é possível.
        let (excluding, below, above) = if operator.is_and() {
            (StrictEquality, [LessThan, LessEqualThan], [GreaterThan, GreaterEqualThan])
        } else {
            (StrictInequality, [GreaterThan, GreaterEqualThan], [LessThan, LessEqualThan])
        };
        if self.operator == excluding && other.operator == excluding {
            return self.literal != other.literal;
        }
        // Para `&&`, intervalos sem interseção: x < 1 && x > 5.
        // Para `||`, intervalos que cobrem tudo: x > 1 || x < 5.
        let (&Literal::Number(a), &Literal::Number(b)) = (&self.literal, &other.literal) else {
            return false;
        };
        let gap = if below.contains(&self.operator) && above.contains(&other.operator) {
            b - a
        } else if above.contains(&self.operator) && below.contains(&other.operator) {
            a - b
        } else {
            return false;
        };
        let includes = |it: BinaryOperator| matches!(it, LessEqualThan | GreaterEqualThan);
        let touches = if operator.is_and() {
            // x <= 1 && x >= 1 é possível.
            !(includes(self.operator) && includes(other.operator))
        } else {
            // x > 1 || x < 1 deixa o próprio 1 de fora.
            includes(self.operator) || includes(other.operator)
        };
        gap > 0.0 || (gap == 0.0 && touches)
    }
}

impl<'e> Literal<'e> {
    fn new(expression: &'e Expression<'_>) -> Option<Self> {
        match expression {
            Expression::StringLiteral(it) => Some(Self::Text(it.value.as_str())),
            Expression::NumericLiteral(it) => Some(Self::Number(it.value)),
            Expression::BooleanLiteral(it) => Some(Self::Boolean(it.value)),
            Expression::NullLiteral(_) => Some(Self::Null),
            Expression::UnaryExpression(it) if it.operator == UnaryOperator::UnaryNegation => {
                match &it.argument {
                    Expression::NumericLiteral(it) => Some(Self::Number(-it.value)),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// O operador equivalente com os lados trocados.
fn flip(operator: BinaryOperator) -> Option<BinaryOperator> {
    use BinaryOperator::*;
    Some(match operator {
        Equality | Inequality | StrictEquality | StrictInequality => operator,
        LessThan => GreaterThan,
        LessEqualThan => GreaterEqualThan,
        GreaterThan => LessThan,
        GreaterEqualThan => LessEqualThan,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{accepts, flags, rules};

    #[test]
    fn constant_conditions() {
        flags(
            "constant-condition",
            &[
                "if (true) f();",
                "if (0) f();",
                "if ([]) f();",
                "if (!{}) f();",
                "if (a || true) f();",
                "if (a && false) f();",
                "if (x === 'a' || 'b') f();",
                "f('texto' ? 1 : 2);",
                "while (a || 1) f();",
                "while (null) f();",
                "if (undefined) f();",
                "if (`a${b}`) f();",
                "f(a <= b ?? c);",
                "f([] ?? a);",
            ],
        );
        accepts(&[
            "f(a ?? b, a.b ?? [], g() ?? 1);",
            "if (a) f();",
            "while (true) { f(); }",
            "for (;;) { f(); }",
            "for (; true; ) { f(); }",
            "do { f(); } while (false);",
            "const DEPURAR = false; if (DEPURAR) f();",
            "if (`${b}`) f();",
            "if (a || b) f();",
            "function g(undefined) { if (undefined) f(); } g(1);",
        ]);
    }

    #[test]
    fn contradictory_comparisons() {
        flags(
            "contradictory-comparison",
            &[
                "f(x !== 1 || x !== 2);",
                "f(x === 'a' && x === 'b');",
                "f(a || x !== 1 || b || x !== 2);",
                "f(x < 1 && x > 5);",
                "f(x > 1 || x < 5);",
                "f(0 > x && x > 10);",
                "f(x < 1 && x >= 1);",
                "f(x >= 1 || x < 1);",
                "f(a.b !== null || a.b !== 1);",
            ],
        );
        accepts(&[
            "f(x === 1 || x === 2);",
            "f(x !== 1 && x !== 2);",
            "f(x > 1 && x < 5);",
            "f(x < 1 || x > 5);",
            "f(x <= 1 && x >= 1);",
            "f(x > 1 || x < 1);",
            "f(x !== 1 || y !== 2);",
            "f(g() !== 1 || g() !== 2);",
        ]);
    }

    #[test]
    fn identical_operands() {
        flags(
            "identical-operands",
            &[
                "f(a === a);",
                "f(a.b !== a.b);",
                "f(a[0] < a[0]);",
                "f(a && a);",
                "f(a.b === 1 || b || a.b === 1);",
                "f(a - a);",
                "f(a / a);",
            ],
        );
        accepts(&[
            "f(a === b);",
            "f(g() === g());",
            "f(a.b === a.c);",
            "f(a !== a);",
            "f(a && a.b && a);",
            "f(a + a, a * a);",
            "f(1 - 1);",
            "f((a && b) || a);",
        ]);
    }

    #[test]
    fn typeof_and_nan() {
        flags(
            "invalid-typeof",
            &[
                "f(typeof a === 'strnig');",
                "f(typeof a === undefined);",
                "f(null !== typeof a);",
                "f('array' == typeof a);",
            ],
        );
        flags("nan-comparison", &["f(a === NaN);", "f(NaN != a);", "f(a < Number.NaN);"]);
        accepts(&[
            "f(typeof a === 'string');",
            "f(typeof a === typeof b);",
            "f(typeof a === b);",
            "f(Number.isNaN(a));",
        ]);
    }

    #[test]
    fn comparisons_by_reference() {
        flags("new-object-comparison", &["f(a === []);", "f({} !== a);", "f(a == []);"]);
    }

    #[test]
    fn loose_equality() {
        flags("loose-equality", &["f(a == b);", "f(a != 1);"]);
        accepts(&[
            "f(a == null);",
            "f(undefined != a);",
            "f(typeof a == 'string');",
            "f(a === b);",
        ]);
    }

    #[test]
    fn suspicious_statements_and_negations() {
        flags("comparison-as-statement", &["a === 1;", "a < b;"]);
        accepts(&["a = 1;", "a + b;", "expect(a).to.be.true;"]);
        flags("unsafe-negation", &["f(!a in b);", "f(!a instanceof B);"]);
        accepts(&["f(!(a in b));", "f((!a) in b);", "f(a in b);"]);
    }

    #[test]
    fn assignments_in_conditions() {
        flags("assignment-in-condition", &["if (a = b) f();"]);
        accepts(&[
            "if ((a = b)) f();",
            "if (a === b) f();",
            "while (a = b()) f();",
            "if ((a = b()) !== c) f();",
        ]);
        // As duas regras se aplicam: a atribuição e o valor constante.
        assert_eq!(rules("if (a = 1) f();"), ["constant-condition", "assignment-in-condition"]);
    }
}
