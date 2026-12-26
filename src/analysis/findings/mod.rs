//! Métrica 4.10: um conjunto pequeno de regras de análise estática, escolhidas pela precisão.
//!
//! Todas partem de uma única passagem pelos nós do arquivo. Uma regra só acusa o que dá para
//! demonstrar no código; na dúvida, ela se cala.

mod conditions;
mod expressions;
mod patterns;
mod promises;
mod security;

use oxc::ast::AstKind;
use oxc::semantic::Semantic;
use oxc::span::Span;

use crate::diagnostics::{Issue, RuleId};
use crate::semantic::usage::is_discarded;
use crate::semantic::{FileContext, Imports};

/// Ocorrência que depende de uma função de outro módulo ser async. Ela é confirmada ou descartada
/// quando todos os arquivos já foram lidos.
#[derive(Debug)]
pub struct PendingCall {
    pub specifier: Box<str>,
    pub name: Box<str>,
    /// Exige que a Promise possa ser rejeitada, e não só que a função seja async.
    pub must_reject: bool,
    pub issue: Issue,
}

#[derive(Debug, Default)]
pub struct Findings {
    pub issues: Vec<Issue>,
    pub pending: Vec<PendingCall>,
}

struct Checker<'c, 'a> {
    ctx: &'c FileContext<'a>,
    imports: &'c Imports<'a>,
    found: Findings,
}

impl<'c, 'a> Checker<'c, 'a> {
    fn semantic(&self) -> &'c Semantic<'a> {
        self.ctx.semantic()
    }

    fn report(&mut self, rule: RuleId, span: Span, message: impl Into<String>, suggestion: &str) {
        let issue = self.ctx.issue(rule, span, message).suggest(suggestion);
        self.found.issues.push(issue);
    }

    /// O código do trecho, encurtado para caber em uma mensagem.
    fn snippet(&self, span: Span) -> String {
        const MAX_CHARS: usize = 40;
        let text = self.ctx.text(span).split_whitespace().collect::<Vec<_>>().join(" ");
        if text.chars().count() <= MAX_CHARS {
            return text;
        }
        text.chars().take(MAX_CHARS - 1).chain(['…']).collect()
    }
}

pub fn check<'a>(ctx: &FileContext<'a>, imports: &Imports<'a>) -> Findings {
    let mut checker = Checker { ctx, imports, found: Findings::default() };
    for node in ctx.semantic().nodes().iter() {
        let id = node.id();
        match node.kind() {
            AstKind::IfStatement(it) => {
                checker.constant_test(&it.test);
                checker.promise_in_condition(&it.test);
                checker.assignment_in_condition(it);
                checker.if_chain(id, it);
            }
            AstKind::ConditionalExpression(it) => {
                checker.constant_test(&it.test);
                checker.promise_in_condition(&it.test);
                checker.identical_ternary(it);
            }
            AstKind::WhileStatement(it) => {
                checker.constant_loop_test(&it.test);
                checker.promise_in_condition(&it.test);
                checker.loop_runs_once(it.span, Some(&it.test), &it.body);
            }
            AstKind::DoWhileStatement(it) => {
                checker.constant_loop_test(&it.test);
                checker.promise_in_condition(&it.test);
                checker.loop_runs_once(it.span, Some(&it.test), &it.body);
            }
            AstKind::ForStatement(it) => {
                if let Some(test) = &it.test {
                    checker.constant_loop_test(test);
                    checker.promise_in_condition(test);
                }
                checker.loop_runs_once(it.span, it.test.as_ref(), &it.body);
            }
            AstKind::BinaryExpression(it) => checker.binary_expression(it),
            AstKind::LogicalExpression(it) => checker.logical_expression(id, it),
            AstKind::ExpressionStatement(it) => {
                if is_discarded(checker.semantic().nodes(), it.expression.node_id()) {
                    checker.comparison_as_statement(it);
                    checker.floating_promise(id, it);
                }
            }
            AstKind::SwitchStatement(it) => checker.switch_statement(it),
            AstKind::ObjectExpression(it) => checker.duplicate_object_keys(it),
            AstKind::JSXOpeningElement(it) => checker.duplicate_attributes(it),
            AstKind::Class(it) => checker.duplicate_class_members(it),
            AstKind::TryStatement(it) => checker.unsafe_finally(it),
            AstKind::CatchClause(it) => checker.empty_catch(it),
            AstKind::CallExpression(it) => {
                checker.missing_callback_return(it);
                checker.dangerous_call(it);
            }
            AstKind::NewExpression(it) => {
                checker.async_promise_executor(it);
                checker.dangerous_constructor(it);
            }
            AstKind::AssignmentExpression(it) => checker.html_assignment(it),
            AstKind::JSXAttribute(it) => checker.html_attribute(it),
            _ => {}
        }
    }
    checker.const_reassignment();
    checker.found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    /// Identificadores das regras acusadas em `source`, com as pendências marcadas por `~`.
    pub fn rules(source: &str) -> Vec<String> {
        with_context("a.tsx", source, |ctx| {
            let found = check(ctx, &Imports::collect(ctx.semantic()));
            let certain = found.issues.iter().map(|issue| issue.rule.id().to_owned());
            let pending = found.pending.iter().map(|it| format!("~{}", it.issue.rule.id()));
            certain.chain(pending).collect()
        })
    }

    #[track_caller]
    pub fn flags(rule: &str, sources: &[&str]) {
        for source in sources {
            assert_eq!(rules(source), [rule], "deveria acusar: {source}");
        }
    }

    #[track_caller]
    pub fn accepts(sources: &[&str]) {
        for source in sources {
            assert_eq!(rules(source), Vec::<String>::new(), "não deveria acusar: {source}");
        }
    }

    #[test]
    fn the_expression_body_of_an_arrow_is_a_return_value() {
        accepts(&[
            "f(x => x === 1);",
            "f(() => fetch('/x'));",
            "f(() => g().then(h));",
            "async function g() { await h(); } f(() => g());",
        ]);
        flags("comparison-as-statement", &["f(x => { x === 1; });"]);
        flags("floating-promise", &["f(() => { fetch('/x'); });"]);
    }

    #[test]
    fn every_finding_explains_itself() {
        with_context("a.js", "if (a = 1) {}\nif (b === b) {}", |ctx| {
            for issue in check(ctx, &Imports::default()).issues {
                assert!(!issue.message.is_empty() && issue.suggestion.is_some(), "{issue:?}");
                assert!(issue.location.line > 0 && issue.location.column > 0);
            }
        });
    }

    #[test]
    fn long_snippets_are_shortened() {
        let source = format!("if ({0} === {0}) {{}}", "nome.muito.longo.".repeat(4) + "x");
        with_context("a.js", &source, |ctx| {
            let message = &check(ctx, &Imports::default()).issues[0].message;
            assert!(message.contains('…'), "{message}");
        });
    }
}
