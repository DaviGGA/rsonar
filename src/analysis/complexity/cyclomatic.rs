//! Complexidade ciclomática de McCabe.
//!
//! `V(f) = 1 + D(f)`, em que `D(f)` é o número de pontos de decisão de `f`: `if`, `for`, `for-in`,
//! `for-of`, `while`, `do-while`, cada `case` (sem contar `default`), `catch`, `?:`, os operadores
//! `&&`, `||` e `??` e as atribuições `&&=`, `||=` e `??=`.
//!
//! `else`, `finally`, `?.` e valores padrão de parâmetros não contam. Uma função aninhada tem a
//! própria medida e não aumenta a da função que a contém.

use oxc::ast::AstKind;
use oxc::ast::ast::{ArrowFunctionExpression, Function, Program};
use oxc::ast_visit::{Visit, walk};
use oxc::syntax::scope::ScopeFlags;

use crate::semantic::PerFunction;

/// Complexidade de cada função, indexada como em [`crate::semantic::collect_functions`].
pub fn measure(program: &Program<'_>) -> Vec<u32> {
    let mut visitor = Cyclomatic { functions: PerFunction::new(1) };
    visitor.visit_program(program);
    visitor.functions.into_values()
}

struct Cyclomatic {
    functions: PerFunction<u32>,
}

impl<'a> Visit<'a> for Cyclomatic {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        let is_decision = match kind {
            AstKind::IfStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_)
            | AstKind::CatchClause(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::LogicalExpression(_) => true,
            AstKind::SwitchCase(case) => case.test.is_some(),
            AstKind::AssignmentExpression(assignment) => assignment.operator.is_logical(),
            _ => false,
        };
        if is_decision {
            *self.functions.current() += 1;
        }
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if it.body.is_none() {
            return;
        }
        self.functions.enter(1);
        walk::walk_function(self, it, flags);
        self.functions.leave();
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.functions.enter(1);
        walk::walk_arrow_function_expression(self, it);
        self.functions.leave();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    /// Complexidade das funções do arquivo, sem o código solto do módulo.
    fn functions(source: &str) -> Vec<u32> {
        with_context("a.tsx", source, |ctx| measure(ctx.program)[1..].to_vec())
    }

    #[track_caller]
    fn check(body: &str, expected: u32) {
        assert_eq!(
            functions(&format!("async function f(a, b, c) {{ {body} }}")),
            [expected],
            "{body}"
        );
    }

    #[test]
    fn a_function_without_decisions_is_one() {
        check("", 1);
        check("const x = a + b; return x;", 1);
        check("try { a(); } finally { b(); }", 1);
    }

    #[test]
    fn each_decision_point_adds_one() {
        check("if (a) {}", 2);
        check("if (a) {} else {}", 2);
        check("if (a) {} else if (b) {} else {}", 3);
        check("for (;;) {}", 2);
        check("for (const k in a) {}", 2);
        check("for (const k of a) {}", 2);
        check("while (a) {}", 2);
        check("do {} while (a)", 2);
        check("try {} catch {}", 2);
        check("return a ? b : c;", 2);
        check("return a ? b : c ? 1 : 2;", 3);
    }

    #[test]
    fn every_case_except_default_counts() {
        check("switch (a) { case 1: break; case 2: case 3: break; default: break; }", 4);
        check("switch (a) { default: break; }", 1);
    }

    #[test]
    fn short_circuit_operators_count() {
        check("return a && b;", 2);
        check("return a && b || c;", 3);
        check("return a ?? b;", 2);
        check("a &&= b; a ||= b; a ??= b;", 4);
        check("a += b; a = b;", 1);
    }

    #[test]
    fn optional_chaining_and_defaults_do_not_count() {
        check("return a?.b?.();", 1);
        check("const { x = 1 } = a;", 1);
        assert_eq!(functions("function f(a = 1) {}"), [1]);
    }

    #[test]
    fn nested_functions_are_measured_separately() {
        let source =
            "function f(a) { if (a) {} return a.map(x => x ? 1 : 2).filter(y => y && a); }";
        assert_eq!(functions(source), [2, 2, 2]);
    }

    #[test]
    fn module_level_code_is_measured_at_index_zero() {
        with_context("a.js", "if (a) {} function f() { if (b) {} }", |ctx| {
            assert_eq!(measure(ctx.program), [2, 2]);
        });
    }

    #[test]
    fn known_reference_values() {
        // Exemplo clássico de Euclides, usado por McCabe (1976): V = 2.
        assert_eq!(
            functions(
                "function mdc(m, n) { while (n !== 0) { const r = m % n; m = n; n = r; } return m; }"
            ),
            [2]
        );
        // Bubble sort com parada antecipada: 3 laços/ifs + 1.
        let bubble = "function sort(xs) {
            for (let i = 0; i < xs.length; i++) {
                for (let j = 0; j < xs.length - i - 1; j++) {
                    if (xs[j] > xs[j + 1]) { [xs[j], xs[j + 1]] = [xs[j + 1], xs[j]]; }
                }
            }
            return xs;
        }";
        assert_eq!(functions(bubble), [4]);
    }

    #[test]
    fn jsx_expressions_are_decisions_too() {
        let source = "const A = ({ a, b }) => <div>{a ? <b/> : null}{b && <i/>}</div>;";
        assert_eq!(functions(source), [3]);
    }
}
