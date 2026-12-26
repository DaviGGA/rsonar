//! Métrica 4.8: profundidade de aninhamento estrutural.
//!
//! `ND(f)` é o maior número de estruturas abertas ao mesmo tempo dentro de `f`. Cada uma destas
//! soma um nível para o que está no corpo dela:
//!
//! - `if`, incluindo o `else`. Um `else if` fica no nível do `if` original, pois é uma alternativa
//!   e não um aninhamento.
//! - `for`, `for-in`, `for-of`, `while` e `do-while`.
//! - `switch`.
//! - `try`. Os blocos `try`, `catch` e `finally` ficam todos um nível abaixo.
//! - Função aninhada. O que ela contém continua contando para a função externa, e ela também recebe
//!   a própria medida, a partir de zero.
//!
//! O código solto do módulo conta só as próprias estruturas, sem as funções declaradas nele.

use oxc::ast::ast::*;
use oxc::ast_visit::{Visit, walk};
use oxc::span::Span;
use oxc::syntax::scope::ScopeFlags;

use crate::semantic::PerFunction;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Nesting {
    pub depth: u32,
    /// A estrutura mais profunda; a primeira, em caso de empate. Vazio se `depth` é zero.
    pub deepest: Span,
}

/// Aninhamento de cada função, indexado como em [`crate::semantic::collect_functions`].
pub fn measure(program: &Program<'_>) -> Vec<Nesting> {
    let mut visitor = Visitor { functions: PerFunction::new(Frame::default()), level: 0 };
    visitor.visit_program(program);
    visitor.functions.into_values().into_iter().map(|frame| frame.max).collect()
}

#[derive(Default)]
struct Frame {
    /// Nível absoluto em que a função começa.
    base: u32,
    max: Nesting,
}

impl Frame {
    fn reach(&mut self, depth: u32, at: Span) {
        if depth > self.max.depth {
            self.max = Nesting { depth, deepest: at };
        }
    }
}

struct Visitor {
    functions: PerFunction<Frame>,
    /// Estruturas abertas desde o início do arquivo.
    level: u32,
}

impl<'a> Visitor {
    /// Visita o corpo de uma estrutura, um nível abaixo.
    fn structure(&mut self, span: Span, body: impl FnOnce(&mut Self)) {
        self.level += 1;
        let level = self.level;
        let frame = self.functions.current();
        frame.reach(level - frame.base, span);
        body(self);
        self.level -= 1;
    }

    fn function(&mut self, span: Span, walk: impl FnOnce(&mut Self)) {
        let is_nested = self.functions.open().len() > 1;
        if is_nested {
            self.level += 1;
        }
        let base = self.level;
        self.functions.enter(Frame { base, max: Nesting::default() });
        walk(self);
        let index = self.functions.leave();
        if is_nested {
            let inner = self.functions.get_mut(index).max;
            let outer = self.functions.current();
            let own_depth = base - outer.base;
            outer.reach(own_depth, span);
            if inner.depth > 0 {
                outer.reach(own_depth + inner.depth, inner.deepest);
            }
            self.level -= 1;
        }
    }

    fn if_chain(&mut self, it: &IfStatement<'a>) {
        self.visit_expression(&it.test);
        self.structure(it.span, |visitor| visitor.visit_statement(&it.consequent));
        match &it.alternate {
            Some(Statement::IfStatement(next)) => self.if_chain(next),
            Some(alternate) => {
                self.structure(it.span, |visitor| visitor.visit_statement(alternate));
            }
            None => {}
        }
    }
}

impl<'a> Visit<'a> for Visitor {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if it.body.is_some() {
            self.function(it.span, |visitor| walk::walk_function(visitor, it, flags));
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.function(it.span, |visitor| walk::walk_arrow_function_expression(visitor, it));
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.if_chain(it);
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        if let Some(init) = &it.init {
            self.visit_for_statement_init(init);
        }
        if let Some(test) = &it.test {
            self.visit_expression(test);
        }
        if let Some(update) = &it.update {
            self.visit_expression(update);
        }
        self.structure(it.span, |visitor| visitor.visit_statement(&it.body));
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.visit_for_statement_left(&it.left);
        self.visit_expression(&it.right);
        self.structure(it.span, |visitor| visitor.visit_statement(&it.body));
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.visit_for_statement_left(&it.left);
        self.visit_expression(&it.right);
        self.structure(it.span, |visitor| visitor.visit_statement(&it.body));
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.visit_expression(&it.test);
        self.structure(it.span, |visitor| visitor.visit_statement(&it.body));
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.structure(it.span, |visitor| visitor.visit_statement(&it.body));
        self.visit_expression(&it.test);
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        self.visit_expression(&it.discriminant);
        self.structure(it.span, |visitor| {
            for case in &it.cases {
                visitor.visit_switch_case(case);
            }
        });
    }

    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        self.structure(it.span, |visitor| walk::walk_try_statement(visitor, it));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    fn depths(source: &str) -> Vec<u32> {
        with_context("a.tsx", source, |ctx| {
            measure(ctx.program).iter().skip(1).map(|nesting| nesting.depth).collect()
        })
    }

    #[track_caller]
    fn check(body: &str, expected: u32) {
        assert_eq!(depths(&format!("function f(a, b, c) {{ {body} }}")), [expected], "{body}");
    }

    #[test]
    fn counts_open_structures() {
        check("return a;", 0);
        check("if (a) {}", 1);
        check("if (a) { for (;;) { while (b) {} } }", 3);
        check("if (a) {} for (;;) {} while (b) {}", 1);
        check("switch (a) { case 1: if (b) {} }", 2);
        check("do { for (const x in a) { for (const y of b) {} } } while (c)", 3);
    }

    #[test]
    fn else_if_is_an_alternative_not_a_level() {
        check("if (a) {} else if (b) {} else if (c) {} else {}", 1);
        check("if (a) {} else { if (b) {} }", 2);
        check("if (a) {} else if (b) { if (c) {} }", 2);
    }

    #[test]
    fn all_blocks_of_a_try_are_one_level_down() {
        check("try { if (a) {} } catch {} finally {}", 2);
        check("try {} catch { if (a) {} } finally {}", 2);
        check("try {} catch {} finally { if (a) {} }", 2);
        check("try {} catch {} finally {}", 1);
    }

    #[test]
    fn nested_functions_add_a_level_and_get_their_own_measure() {
        // Externa: if > callback > if. Callback: só o if dele.
        assert_eq!(depths("function f(xs) { if (xs) { xs.map(x => { if (x) {} }); } }"), [3, 1]);
        assert_eq!(depths("function f(xs) { return xs.map(x => x); }"), [1, 0]);
        assert_eq!(depths("function f() { return () => () => () => 1; }"), [3, 2, 1, 0]);
    }

    #[test]
    fn module_code_ignores_the_functions_it_declares() {
        with_context("a.js", "if (a) { function f() { if (b) { if (c) {} } } }", |ctx| {
            let found: Vec<_> = measure(ctx.program).iter().map(|nesting| nesting.depth).collect();
            assert_eq!(found, [1, 2]);
        });
    }

    #[test]
    fn points_to_the_deepest_structure() {
        let source = "function f(a) {\n  if (a) {}\n  for (;;) {\n    while (a) {}\n  }\n}";
        with_context("a.js", source, |ctx| {
            let nesting = measure(ctx.program)[1];
            assert_eq!(nesting.depth, 2);
            assert_eq!(ctx.location(nesting.deepest).line, 4);
        });
    }

    #[test]
    fn follows_the_same_order_as_the_function_table() {
        // Funções em posições incomuns: valores padrão, testes de laços, chaves computadas.
        let source = "function a(b = () => { if (1) {} }) { do {} while ((() => 1)()); }
            class C { [(() => 'k')()]() { try {} catch ({ x = () => 2 }) {} } y = () => 3; }
            for (const f = function named() { for (;;) {} }; ; ) {}";
        with_context("a.tsx", source, |ctx| {
            let functions = crate::semantic::collect_functions(ctx.program, ctx.source);
            let nesting = measure(ctx.program);
            let found: Vec<_> = functions
                .iter()
                .zip(&nesting)
                .map(|(function, nesting)| (function.name.as_ref(), nesting.depth))
                .collect();
            assert_eq!(nesting.len(), functions.len());
            assert_eq!(
                found,
                [
                    ("(módulo)", 1),
                    ("a", 2),
                    ("(anônima)", 1),
                    ("(anônima)", 0),
                    ("(anônima)", 0),
                    ("C[(() => 'k')()]", 2),
                    ("(anônima)", 0),
                    ("C.y", 0),
                    ("named", 1),
                ]
            );
        });
    }
}
