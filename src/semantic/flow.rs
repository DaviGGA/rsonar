//! Por onde a execução pode sair de um comando.
//!
//! É a noção de "completar normalmente" da especificação do ECMAScript, decidida só pela sintaxe:
//! nenhuma condição é avaliada, exceto laços infinitos escritos como tal. Na dúvida, a execução
//! continua, para nunca acusar código alcançável.

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::ast_visit::{Visit, walk};
use oxc::syntax::operator::UnaryOperator;
use oxc::syntax::scope::ScopeFlags;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Exit<'a> {
    /// A execução pode seguir para o comando seguinte.
    pub falls_through: bool,
    /// Há um `break` sem rótulo que sai do laço ou `switch` ao redor.
    pub breaks: bool,
    /// Há um `continue` sem rótulo para o laço ao redor.
    pub continues: bool,
    /// Rótulos externos alvo de `break` ou `continue`.
    pub labels: Vec<&'a str>,
}

impl<'a> Exit<'a> {
    fn next() -> Self {
        Self { falls_through: true, ..Self::default() }
    }

    /// Une as saídas de dois caminhos alternativos.
    fn or(mut self, other: Self) -> Self {
        self.falls_through |= other.falls_through;
        self.with_jumps_of(other)
    }

    fn with_jumps_of(mut self, other: Self) -> Self {
        self.breaks |= other.breaks;
        self.continues |= other.continues;
        self.labels.extend(other.labels);
        self
    }

    /// Consome os saltos que têm como alvo o próprio laço.
    fn leaving_loop(self, falls_through: bool) -> Self {
        Self { falls_through, breaks: false, continues: false, labels: self.labels }
    }
}

pub fn exit_of_list<'a>(statements: &[Statement<'a>]) -> Exit<'a> {
    let mut exit = Exit::next();
    for statement in statements {
        let next = exit_of(statement);
        exit.falls_through = next.falls_through;
        exit = exit.with_jumps_of(next);
        if !exit.falls_through {
            break;
        }
    }
    exit
}

pub fn exit_of<'a>(statement: &Statement<'a>) -> Exit<'a> {
    match statement {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => Exit::default(),
        Statement::BreakStatement(it) => match &it.label {
            Some(label) => Exit { labels: vec![label.name.as_str()], ..Exit::default() },
            None => Exit { breaks: true, ..Exit::default() },
        },
        Statement::ContinueStatement(it) => match &it.label {
            Some(label) => Exit { labels: vec![label.name.as_str()], ..Exit::default() },
            None => Exit { continues: true, ..Exit::default() },
        },
        Statement::BlockStatement(it) => exit_of_list(&it.body),
        Statement::IfStatement(it) => {
            let consequent = exit_of(&it.consequent);
            consequent.or(it.alternate.as_ref().map_or_else(Exit::next, exit_of))
        }
        Statement::WhileStatement(it) => {
            let body = exit_of(&it.body);
            let falls_through = body.breaks || !is_always_true(&it.test);
            body.leaving_loop(falls_through)
        }
        Statement::DoWhileStatement(it) => {
            let body = exit_of(&it.body);
            let reaches_test = body.falls_through || body.continues;
            let falls_through = body.breaks || (reaches_test && !is_always_true(&it.test));
            body.leaving_loop(falls_through)
        }
        Statement::ForStatement(it) => {
            let body = exit_of(&it.body);
            let is_infinite = it.test.as_ref().is_none_or(is_always_true);
            let falls_through = body.breaks || !is_infinite;
            body.leaving_loop(falls_through)
        }
        Statement::ForInStatement(it) => exit_of(&it.body).leaving_loop(true),
        Statement::ForOfStatement(it) => exit_of(&it.body).leaving_loop(true),
        Statement::SwitchStatement(it) => {
            let has_default = it.cases.iter().any(|case| case.test.is_none());
            let mut exit = Exit { falls_through: !has_default, ..Exit::default() };
            for (index, case) in it.cases.iter().enumerate() {
                let case_exit = exit_of_list(&case.consequent);
                let leaves_at_the_end = index + 1 == it.cases.len() && case_exit.falls_through;
                exit.falls_through |= case_exit.breaks || leaves_at_the_end;
                exit.continues |= case_exit.continues;
                exit.labels.extend(case_exit.labels);
            }
            exit
        }
        Statement::TryStatement(it) => {
            let mut exit = exit_of_list(&it.block.body);
            if let Some(handler) = &it.handler {
                exit = exit.or(exit_of_list(&handler.body.body));
            }
            match it.finalizer.as_ref().map(|finalizer| exit_of_list(&finalizer.body)) {
                // Um desvio em `finally` substitui qualquer outro.
                Some(finalizer) if !finalizer.falls_through => finalizer,
                Some(finalizer) => exit.with_jumps_of(finalizer),
                None => exit,
            }
        }
        Statement::LabeledStatement(it) => {
            let mut exit = exit_of(&it.body);
            let label = it.label.name.as_str();
            let total = exit.labels.len();
            exit.labels.retain(|&target| target != label);
            exit.falls_through |= exit.labels.len() < total;
            exit
        }
        Statement::WithStatement(it) => exit_of(&it.body),
        _ => Exit::next(),
    }
}

/// O que se sabe sobre a Promise de uma função async.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsyncFunction {
    /// Uma rejeição pode chegar a quem chama.
    MayReject,
    /// Tudo o que pode falhar está em um `try` com `catch`.
    HandlesErrors,
}

/// A função async declarada por um nó, se for uma. Geradores não contam: não devolvem Promise.
pub fn declared_async(declaration: AstKind<'_>) -> Option<AsyncFunction> {
    match declaration {
        AstKind::Function(function) => async_body(function),
        AstKind::VariableDeclarator(declarator) if declarator.id.is_binding_identifier() => {
            async_value(declarator.init.as_ref()?)
        }
        _ => None,
    }
}

/// Como [`declared_async`], para uma função usada como valor.
pub fn async_value(expression: &Expression<'_>) -> Option<AsyncFunction> {
    match expression.get_inner_expression() {
        Expression::FunctionExpression(function) => async_body(function),
        Expression::ArrowFunctionExpression(arrow) if arrow.r#async => {
            let returns_call =
                arrow.get_expression().is_some_and(Expression::is_call_like_expression);
            Some(outcome(returns_call || may_reject(&arrow.body)))
        }
        _ => None,
    }
}

pub fn async_body(function: &Function<'_>) -> Option<AsyncFunction> {
    let body = function.body.as_ref()?;
    (function.r#async && !function.generator).then(|| outcome(may_reject(body)))
}

fn outcome(may_reject: bool) -> AsyncFunction {
    if may_reject { AsyncFunction::MayReject } else { AsyncFunction::HandlesErrors }
}

/// Se o corpo de uma função async deixa uma rejeição chegar a quem a chama: há `await`, `throw` ou a
/// devolução de outra chamada fora de um `try` com `catch`.
fn may_reject(body: &FunctionBody<'_>) -> bool {
    let mut visitor = Rejection { found: false };
    visitor.visit_function_body(body);
    visitor.found
}

struct Rejection {
    found: bool,
}

impl<'a> Visit<'a> for Rejection {
    // Uma função aninhada rejeita a própria Promise, não a da externa.
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        match &it.handler {
            Some(handler) => self.visit_catch_clause(handler),
            None => self.visit_block_statement(&it.block),
        }
        if let Some(finalizer) = &it.finalizer {
            self.visit_block_statement(finalizer);
        }
    }

    fn visit_await_expression(&mut self, _: &AwaitExpression<'a>) {
        self.found = true;
    }

    fn visit_throw_statement(&mut self, _: &ThrowStatement<'a>) {
        self.found = true;
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.found |= it.r#await;
        walk::walk_for_of_statement(self, it);
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.found |= it.argument.as_ref().is_some_and(Expression::is_call_like_expression);
        walk::walk_return_statement(self, it);
    }
}

/// Condições escritas para serem sempre verdadeiras: `true`, `1`, `!0`.
pub fn is_always_true(test: &Expression<'_>) -> bool {
    match test {
        Expression::BooleanLiteral(literal) => literal.value,
        Expression::NumericLiteral(literal) => literal.value != 0.0,
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
            match &unary.argument {
                Expression::BooleanLiteral(literal) => !literal.value,
                Expression::NumericLiteral(literal) => literal.value == 0.0,
                _ => false,
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    fn falls_through(body: &str) -> bool {
        with_context("a.js", &format!("function f(a, b) {{ {body} }}"), |ctx| {
            let Statement::FunctionDeclaration(function) = &ctx.program.body[0] else {
                unreachable!()
            };
            exit_of_list(&function.body.as_ref().unwrap().statements).falls_through
        })
    }

    #[test]
    fn jumps_end_the_flow() {
        assert!(falls_through("a();"));
        assert!(!falls_through("return a;"));
        assert!(!falls_through("throw a;"));
        assert!(!falls_through("{ { return a; } }"));
    }

    #[test]
    fn an_if_needs_both_branches_to_leave() {
        assert!(falls_through("if (a) return;"));
        assert!(!falls_through("if (a) return; else throw b;"));
        assert!(!falls_through("if (a) return; else if (b) return; else return;"));
        assert!(falls_through("if (a) return; else if (b) return;"));
    }

    #[test]
    fn infinite_loops_only_end_with_a_break() {
        assert!(!falls_through("while (true) { a(); }"));
        assert!(!falls_through("for (;;) { if (a) continue; }"));
        assert!(!falls_through("while (!0) {}"));
        assert!(falls_through("while (true) { if (a) break; }"));
        assert!(falls_through("while (a) { return; }"));
        assert!(falls_through("for (const x of a) { return x; }"));
        // O break pertence ao laço interno.
        assert!(!falls_through("while (true) { for (;;) { break; } }"));
        assert!(falls_through("x: while (true) { for (;;) { break x; } }"));
    }

    #[test]
    fn a_do_while_runs_at_least_once() {
        assert!(!falls_through("do { return; } while (a);"));
        assert!(falls_through("do { if (b) continue; return; } while (a);"));
        assert!(falls_through("do { break; } while (true);"));
        assert!(falls_through("x: do { for (;;) { continue x; } } while (a);"));
    }

    #[test]
    fn a_switch_needs_a_default() {
        assert!(!falls_through("switch (a) { case 1: return; default: throw b; }"));
        assert!(falls_through("switch (a) { case 1: return; }"));
        assert!(falls_through("switch (a) { case 1: break; default: return; }"));
        assert!(!falls_through("switch (a) { case 1: a(); default: return; }"));
        assert!(falls_through("switch (a) { default: return; case 1: a(); }"));
    }

    #[test]
    fn async_functions_reject_unless_they_handle_their_errors() {
        let check = |source: &str, expected: Option<AsyncFunction>| {
            with_context("a.js", source, |ctx| {
                let Statement::ExpressionStatement(statement) = &ctx.program.body[0] else {
                    unreachable!()
                };
                assert_eq!(async_value(&statement.expression), expected, "{source}");
            });
        };
        for source in [
            "(async () => { await a(); });",
            "(async () => a());",
            "(async function () { throw a; });",
            "(async () => { return a(); });",
            "(async () => { try { b(); } catch { await a(); } });",
            "(async () => { try { await a(); } finally { b(); } });",
            "(async () => { for await (const x of a) {} });",
        ] {
            check(source, Some(AsyncFunction::MayReject));
        }
        for source in [
            "(async () => { b(1); try { await a(); } catch (e) { log(e); } });",
            "(async () => { on(async () => { await a(); }); });",
            "(async () => {});",
        ] {
            check(source, Some(AsyncFunction::HandlesErrors));
        }
        for source in ["(() => a());", "(async function* () { throw a; });", "(a());"] {
            check(source, None);
        }
    }

    #[test]
    fn try_considers_the_handler_and_the_finalizer() {
        assert!(!falls_through("try { return a; } catch { throw b; }"));
        assert!(falls_through("try { return a; } catch { b(); }"));
        assert!(!falls_through("try { a(); } finally { return b; }"));
        assert!(!falls_through("try { return a; } finally { b(); }"));
    }
}
