//! Comandos que vêm depois de um desvio incondicional.

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::span::{GetSpan, Span};

use crate::diagnostics::{Issue, RuleId};
use crate::semantic::{FileContext, flow};

pub fn check(ctx: &FileContext<'_>) -> Vec<Issue> {
    let mut issues = Vec::new();
    for node in ctx.semantic().nodes().iter() {
        let (statements, is_case) = match node.kind() {
            AstKind::Program(it) => (it.body.as_slice(), false),
            AstKind::FunctionBody(it) => (it.statements.as_slice(), false),
            AstKind::BlockStatement(it) => (it.body.as_slice(), false),
            AstKind::StaticBlock(it) => (it.body.as_slice(), false),
            AstKind::TSModuleBlock(it) => (it.body.as_slice(), false),
            AstKind::SwitchCase(it) => (it.consequent.as_slice(), true),
            _ => continue,
        };
        issues.extend(check_list(ctx, statements, is_case));
    }
    issues
}

fn check_list(ctx: &FileContext<'_>, statements: &[Statement<'_>], is_case: bool) -> Option<Issue> {
    let last_reached =
        statements.iter().position(|statement| !flow::exit_of(statement).falls_through)?;
    let mut dead = statements[last_reached + 1..].iter().filter(|it| is_executable(it)).peekable();
    let first = dead.peek()?.span();
    let mut last = first;
    let mut only_breaks = true;
    for statement in dead {
        last = statement.span();
        only_breaks &= matches!(statement, Statement::BreakStatement(_));
    }
    // `return x; break;` é um hábito inofensivo em switch.
    if is_case && only_breaks {
        return None;
    }

    let cause = &statements[last_reached];
    let line = ctx.lines.line(cause.span().start);
    let reason = match cause {
        Statement::ReturnStatement(_) => format!("o `return` da linha {line}"),
        Statement::ThrowStatement(_) => format!("o `throw` da linha {line}"),
        Statement::BreakStatement(_) => format!("o `break` da linha {line}"),
        Statement::ContinueStatement(_) => format!("o `continue` da linha {line}"),
        _ => format!("todo caminho do comando da linha {line}"),
    };
    Some(
        ctx.issue(
            RuleId::UnreachableCode,
            Span::new(first.start, last.end),
            format!("Este trecho nunca é executado: {reason} encerra o fluxo antes."),
        )
        .suggest("Remova o trecho ou corrija a condição do desvio."),
    )
}

/// Declarações de função são içadas e tipos não existem em execução, então a posição não importa.
fn is_executable(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::FunctionDeclaration(_)
        | Statement::EmptyStatement(_)
        | Statement::TSTypeAliasDeclaration(_)
        | Statement::TSInterfaceDeclaration(_) => false,
        // `var x;` é içada; com valor inicial, a atribuição é que se perde.
        Statement::VariableDeclaration(it) => !it.kind.is_var() || it.has_init(),
        Statement::ExportNamedDeclaration(_)
        | Statement::ExportDefaultDeclaration(_)
        | Statement::ExportAllDeclaration(_)
        | Statement::ImportDeclaration(_) => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    /// Trechos inacessíveis, como texto.
    fn unreachable(body: &str) -> Vec<String> {
        let source = format!("function f(a, b) {{ {body} }}");
        with_context("a.ts", &source, |ctx| {
            check(ctx)
                .iter()
                .map(|issue| {
                    let line = ctx.source.lines().nth(issue.location.line as usize - 1).unwrap();
                    line[issue.location.column as usize - 1..issue.location.end_column as usize - 1]
                        .to_owned()
                })
                .collect()
        })
    }

    #[test]
    fn finds_code_after_unconditional_jumps() {
        assert_eq!(unreachable("return a; b(); a();"), ["b(); a();"]);
        assert_eq!(unreachable("throw a; b();"), ["b();"]);
        assert_eq!(unreachable("for (;;) { break; b(); }"), ["b();"]);
        assert_eq!(unreachable("while (a) { continue; b(); }"), ["b();"]);
        assert_eq!(unreachable("if (a) { return 1; } else { return 2; } b();"), ["b();"]);
        assert_eq!(unreachable("while (true) { a(); } b();"), ["b();"]);
        assert_eq!(unreachable("return; let x = 1;"), ["let x = 1;"]);
    }

    #[test]
    fn accepts_reachable_code() {
        for body in [
            "if (a) return; b();",
            "for (const x of a) { if (x) continue; b(); }",
            "try { return a; } finally { b(); }",
            "try { return a(); } catch {} b();",
            "while (true) { if (a) break; } b();",
        ] {
            assert_eq!(unreachable(body), Vec::<String>::new(), "{body}");
        }
    }

    #[test]
    fn hoisted_declarations_can_come_after_a_return() {
        assert_eq!(unreachable("return g(); function g() {}"), Vec::<String>::new());
        assert_eq!(unreachable("return a; var x;"), Vec::<String>::new());
        assert_eq!(unreachable("return a; type T = 1; interface I {}"), Vec::<String>::new());
        assert_eq!(unreachable("return g(); function g() {} b();"), ["b();"]);
    }

    #[test]
    fn a_break_after_return_is_accepted_in_a_case() {
        assert_eq!(unreachable("switch (a) { case 1: return 1; break; }"), Vec::<String>::new());
        assert_eq!(unreachable("switch (a) { case 1: return 1; b(); break; }"), ["b(); break;"]);
    }

    #[test]
    fn explains_the_cause() {
        with_context("a.js", "function f() {\n  throw 1;\n  g();\n}", |ctx| {
            assert!(check(ctx)[0].message.contains("o `throw` da linha 2"));
        });
    }
}
