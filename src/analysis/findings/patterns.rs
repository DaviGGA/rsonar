//! Construções válidas que quase sempre são um engano.

use std::borrow::Cow;

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::ast_visit::{Visit, walk};
use oxc::semantic::NodeId;
use oxc::span::{ContentEq, GetSpan, Span};
use oxc::syntax::scope::ScopeFlags;
use rustc_hash::FxHashMap;

use super::Checker;
use super::expressions::same_value;
use crate::diagnostics::RuleId;
use crate::semantic::flow;

/// Métodos de array que usam o que o callback devolve.
const CALLBACK_METHODS: [&str; 13] = [
    "map",
    "filter",
    "reduce",
    "reduceRight",
    "some",
    "every",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flatMap",
    "sort",
    "toSorted",
];

impl<'a> Checker<'_, 'a> {
    /// Condições repetidas e ramos iguais em uma cadeia `if / else if / else`.
    pub(super) fn if_chain(&mut self, node: NodeId, head: &IfStatement<'a>) {
        let is_else_if = matches!(
            self.semantic().nodes().parent_kind(node),
            AstKind::IfStatement(parent)
                if parent.alternate.as_ref().is_some_and(|it| it.span() == head.span)
        );
        if is_else_if {
            return;
        }

        let mut tests = vec![&head.test];
        let mut bodies = vec![&head.consequent];
        let mut alternate = head.alternate.as_ref();
        while let Some(Statement::IfStatement(next)) = alternate {
            tests.push(&next.test);
            bodies.push(&next.consequent);
            alternate = next.alternate.as_ref();
        }

        for (index, test) in tests.iter().enumerate() {
            if let Some(first) = tests[..index].iter().find(|earlier| same_value(earlier, test)) {
                self.repeated_condition(test.span(), first.span(), "este ramo nunca executa");
            }
        }
        // Só há certeza de que a condição é inútil quando todos os casos estão cobertos.
        let Some(last) = alternate else { return };
        if !is_empty_block(last) && bodies.iter().all(|body| body.content_eq(last)) {
            self.report(
                RuleId::IdenticalBranches,
                head.span,
                "Todos os ramos deste `if` fazem a mesma coisa.",
                "Remova a condição ou corrija um dos ramos.",
            );
        }
    }

    pub(super) fn identical_ternary(&mut self, it: &ConditionalExpression<'a>) {
        if it.consequent.content_eq(&it.alternate) {
            let value = self.snippet(it.consequent.span());
            self.report(
                RuleId::IdenticalBranches,
                it.span,
                format!("Os dois lados do ternário são `{value}`."),
                "Remova a condição ou corrija um dos lados.",
            );
        }
    }

    pub(super) fn switch_statement(&mut self, it: &SwitchStatement<'a>) {
        for (index, case) in it.cases.iter().enumerate() {
            let earlier = it.cases[..index].iter().filter_map(|case| case.test.as_ref());
            if let Some(test) = &case.test
                && let Some(first) = earlier.into_iter().find(|first| same_value(first, test))
            {
                self.repeated_condition(test.span(), first.span(), "este `case` nunca executa");
            }
            if let Some(next) = it.cases.get(index + 1) {
                self.fallthrough(case, next);
            }
        }
    }

    fn repeated_condition(&mut self, span: Span, first: Span, consequence: &str) {
        let line = self.ctx.lines.line(first.start);
        self.report(
            RuleId::DuplicateCondition,
            span,
            format!(
                "`{}` já foi testado na linha {line}, então {consequence}.",
                self.snippet(span)
            ),
            "Remova o ramo repetido ou corrija a condição.",
        );
    }

    fn fallthrough(&mut self, case: &SwitchCase<'a>, next: &SwitchCase<'a>) {
        // Um case vazio que divide o corpo com o seguinte é intencional.
        let Some(last) = case.consequent.last() else { return };
        if !flow::exit_of_list(&case.consequent).falls_through {
            return;
        }
        let is_documented =
            self.semantic().comments_range(case.span.start..next.span.start).any(|it| {
                let text = self.ctx.text(it.content_span()).to_lowercase();
                [
                    "fallthrough",
                    "fall through",
                    "falls through",
                    "fall-through",
                    "no break",
                    "sem break",
                ]
                .iter()
                .any(|marker| text.contains(marker))
            });
        if !is_documented {
            self.report(
                RuleId::SwitchFallthrough,
                last.span(),
                "A execução continua no próximo `case` depois deste comando.",
                "Termine o `case` com `break`, ou comente `// falls through` se for intencional.",
            );
        }
    }

    pub(super) fn duplicate_object_keys(&mut self, it: &ObjectExpression<'a>) {
        let mut seen = Members::default();
        for property in &it.properties {
            match property {
                // Redefinir uma chave depois de um spread é a forma comum de sobrescrever valores.
                ObjectPropertyKind::SpreadProperty(_) => seen.clear(),
                ObjectPropertyKind::ObjectProperty(property) => {
                    let Some(name) = property.key.static_name() else { continue };
                    // `__proto__: x` define o protótipo, não uma chave.
                    if name == "__proto__" {
                        continue;
                    }
                    let kind = match property.kind {
                        PropertyKind::Init => MemberKind::Value,
                        PropertyKind::Get => MemberKind::Getter,
                        PropertyKind::Set => MemberKind::Setter,
                    };
                    self.member(&mut seen, name, kind, property.key.span());
                }
            }
        }
    }

    pub(super) fn duplicate_attributes(&mut self, it: &JSXOpeningElement<'a>) {
        let mut seen = Members::default();
        for attribute in &it.attributes {
            match attribute {
                JSXAttributeItem::SpreadAttribute(_) => seen.clear(),
                JSXAttributeItem::Attribute(attribute) => {
                    let span = attribute.name.span();
                    self.member(&mut seen, self.ctx.text(span).into(), MemberKind::Value, span);
                }
            }
        }
    }

    pub(super) fn duplicate_class_members(&mut self, it: &Class<'a>) {
        let mut instance = Members::default();
        let mut statics = Members::default();
        for element in &it.body.body {
            let (key, kind, is_static) = match element {
                // Assinaturas de sobrecarga repetem o nome de propósito.
                ClassElement::MethodDefinition(it) if it.value.body.is_some() => {
                    let kind = match it.kind {
                        MethodDefinitionKind::Get => MemberKind::Getter,
                        MethodDefinitionKind::Set => MemberKind::Setter,
                        _ => MemberKind::Value,
                    };
                    (&it.key, kind, it.r#static)
                }
                ClassElement::PropertyDefinition(it) if !it.declare => {
                    (&it.key, MemberKind::Value, it.r#static)
                }
                _ => continue,
            };
            // Membros privados repetidos já são erro de sintaxe.
            let Some(name) = key.static_name() else { continue };
            let seen = if is_static { &mut statics } else { &mut instance };
            self.member(seen, name, kind, key.span());
        }
    }

    fn member(&mut self, seen: &mut Members<'a>, name: Cow<'a, str>, kind: MemberKind, span: Span) {
        let earlier = seen.entry(name.clone()).or_default();
        let conflict = earlier.iter().find(|(other, _)| !kind.is_pair_of(*other)).map(|it| it.1);
        earlier.push((kind, span));
        if let Some(first) = conflict {
            let line = self.ctx.lines.line(first.start);
            self.report(
                RuleId::DuplicateKey,
                span,
                format!("`{name}` já foi definido na linha {line}; esta definição o substitui."),
                "Remova ou renomeie uma das definições.",
            );
        }
    }

    pub(super) fn missing_callback_return(&mut self, it: &CallExpression<'a>) {
        let Expression::StaticMemberExpression(callee) = &it.callee else { return };
        let method = callee.property.name.as_str();
        if !CALLBACK_METHODS.contains(&method) {
            return;
        }
        let body = match it.arguments.first() {
            Some(Argument::ArrowFunctionExpression(it)) if !it.expression && !it.r#async => {
                &it.body
            }
            Some(Argument::FunctionExpression(it)) if !it.r#async && !it.generator => {
                let Some(body) = &it.body else { return };
                body
            }
            _ => return,
        };
        if body.statements.is_empty()
            || !flow::exit_of_list(&body.statements).falls_through
            || returns_value(body)
        {
            return;
        }
        let suggestion = if method == "map" {
            "Devolva um valor, ou use `forEach` se o resultado não importa."
        } else {
            "Devolva um valor em todos os caminhos."
        };
        self.report(
            RuleId::MissingCallbackReturn,
            body.span,
            format!("`{method}` usa o retorno do callback, mas este não devolve nada."),
            suggestion,
        );
    }

    /// `test` é a condição do laço, ausente em `for (;;)`.
    pub(super) fn loop_runs_once(
        &mut self,
        span: Span,
        test: Option<&Expression<'a>>,
        body: &Statement<'a>,
    ) {
        // Um laço infinito com `break` ou `return` no fim é um bloco com saída antecipada.
        if test.is_none_or(flow::is_always_true)
            || matches!(test, Some(Expression::BooleanLiteral(_)))
        {
            return;
        }
        let exit = flow::exit_of(body);
        if exit.falls_through || exit.continues || !exit.labels.is_empty() || ends_in_a_loop(body) {
            return;
        }
        let head = Span::new(span.start, span.end.min(body.span().start.max(span.start + 1)));
        self.report(
            RuleId::LoopRunsOnce,
            head,
            "O corpo deste laço sempre termina antes de uma segunda iteração.",
            "Use um `if`, ou corrija a condição do `break`, `return` ou `throw`.",
        );
    }

    pub(super) fn const_reassignment(&mut self) {
        let semantic = self.semantic();
        let scoping = semantic.scoping();
        for symbol in scoping.symbol_ids() {
            let flags = scoping.symbol_flags(symbol);
            if !flags.is_const_variable() && !flags.is_import() {
                continue;
            }
            for reference in scoping.get_resolved_references(symbol).filter(|it| it.is_write()) {
                let name = scoping.symbol_name(symbol);
                let kind = if flags.is_import() { "um import" } else { "uma constante" };
                self.report(
                    RuleId::ConstReassignment,
                    semantic.reference_span(reference),
                    format!("`{name}` é {kind} e não pode receber outro valor."),
                    "Declare com `let`, ou use outra variável.",
                );
            }
        }
    }

    pub(super) fn unsafe_finally(&mut self, it: &TryStatement<'a>) {
        let Some(finalizer) = &it.finalizer else { return };
        let mut jumps = OutwardJumps::default();
        jumps.visit_block_statement(finalizer);
        for (span, name) in jumps.found {
            self.report(
                RuleId::UnsafeFinally,
                span,
                format!("Este `{name}` descarta o retorno ou a exceção do bloco `try`."),
                "Mova o desvio para fora do `finally`.",
            );
        }
    }

    pub(super) fn empty_catch(&mut self, it: &CatchClause<'a>) {
        if !it.body.body.is_empty() || self.semantic().has_comments_between(it.body.span) {
            return;
        }
        // `catch (_)` e `catch (ignorado)` já dizem que o descarte é deliberado.
        let is_deliberate = it.param.as_ref().is_some_and(|param| {
            param
                .pattern
                .get_binding_identifier()
                .is_some_and(|id| id.name.starts_with('_') || id.name.contains("ignor"))
        });
        if !is_deliberate {
            self.report(
                RuleId::EmptyCatch,
                it.span,
                "O erro é capturado e descartado sem deixar rastro.",
                "Trate ou registre o erro, ou explique em um comentário por que ele pode ser ignorado.",
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberKind {
    Value,
    Getter,
    Setter,
}

impl MemberKind {
    /// Um getter e um setter de mesmo nome formam uma propriedade só.
    fn is_pair_of(self, other: Self) -> bool {
        matches!((self, other), (Self::Getter, Self::Setter) | (Self::Setter, Self::Getter))
    }
}

type Members<'a> = FxHashMap<Cow<'a, str>, Vec<(MemberKind, Span)>>;

fn is_empty_block(statement: &Statement<'_>) -> bool {
    matches!(statement, Statement::BlockStatement(block) if block.body.is_empty())
}

/// Se a execução fica presa em um laço interno, e não em um desvio do próprio corpo.
fn ends_in_a_loop(body: &Statement<'_>) -> bool {
    match body {
        Statement::BlockStatement(block) => block
            .body
            .iter()
            .find(|statement| !flow::exit_of(statement).falls_through)
            .is_some_and(ends_in_a_loop),
        _ => body.is_iteration_statement(),
    }
}

/// Se há algum `return valor` que pertence a esta função.
fn returns_value(body: &FunctionBody<'_>) -> bool {
    struct Returns(bool);
    impl<'a> Visit<'a> for Returns {
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
        fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
            self.0 |= it.argument.is_some();
        }
    }
    let mut returns = Returns(false);
    returns.visit_function_body(body);
    returns.0
}

/// Desvios que saem do bloco visitado.
#[derive(Default)]
struct OutwardJumps<'a> {
    loops: u32,
    switches: u32,
    labels: Vec<&'a str>,
    found: Vec<(Span, &'static str)>,
}

impl<'a> OutwardJumps<'a> {
    fn in_loop(&mut self, visit: impl FnOnce(&mut Self)) {
        self.loops += 1;
        visit(self);
        self.loops -= 1;
    }
}

impl<'a> Visit<'a> for OutwardJumps<'a> {
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_class(&mut self, _: &Class<'a>) {}

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.found.push((it.span, "return"));
    }

    fn visit_throw_statement(&mut self, it: &ThrowStatement<'a>) {
        self.found.push((it.span, "throw"));
    }

    fn visit_break_statement(&mut self, it: &BreakStatement<'a>) {
        let stays = match &it.label {
            Some(label) => self.labels.contains(&label.name.as_str()),
            None => self.loops + self.switches > 0,
        };
        if !stays {
            self.found.push((it.span, "break"));
        }
    }

    fn visit_continue_statement(&mut self, it: &ContinueStatement<'a>) {
        let stays = match &it.label {
            Some(label) => self.labels.contains(&label.name.as_str()),
            None => self.loops > 0,
        };
        if !stays {
            self.found.push((it.span, "continue"));
        }
    }

    fn visit_labeled_statement(&mut self, it: &LabeledStatement<'a>) {
        self.labels.push(it.label.name.as_str());
        walk::walk_labeled_statement(self, it);
        self.labels.pop();
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        self.switches += 1;
        walk::walk_switch_statement(self, it);
        self.switches -= 1;
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        self.in_loop(|visitor| walk::walk_for_statement(visitor, it));
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.in_loop(|visitor| walk::walk_for_in_statement(visitor, it));
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.in_loop(|visitor| walk::walk_for_of_statement(visitor, it));
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.in_loop(|visitor| walk::walk_while_statement(visitor, it));
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.in_loop(|visitor| walk::walk_do_while_statement(visitor, it));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{accepts, flags};

    #[test]
    fn repeated_conditions() {
        flags(
            "duplicate-condition",
            &[
                "if (a) f(); else if (b) g(); else if (a) h();",
                "if (a.b === 1) f(); else if (a.b === 1) g();",
                "switch (a) { case 1: f(); break; case 1: g(); }",
                "switch (a) { case B.C: f(); break; case B.C: g(); }",
            ],
        );
        accepts(&[
            "if (a) f(); else if (b) g();",
            "if (a()) f(); else if (a()) g();",
            "if (a) f(); if (a) g();",
            "switch (a) { case 1: f(); break; case '1': g(); }",
        ]);
    }

    #[test]
    fn identical_branches() {
        flags(
            "identical-branches",
            &[
                "if (a) { f(); } else { f(); }",
                "if (a) { f(1); } else if (b) { f(1); } else { f(1); }",
                "f(a ? b : b);",
            ],
        );
        accepts(&[
            "if (a) { f(); } else { g(); }",
            "if (a) { f(); } else if (b) { f(); }",
            "if (a) { f(); } else if (b) { g(); } else { f(); }",
            "if (a) {} else {}",
            "f(a ? 'b' : 'c');",
        ]);
    }

    #[test]
    fn switch_fallthrough() {
        flags(
            "switch-fallthrough",
            &[
                "switch (a) { case 1: f(); case 2: g(); }",
                "switch (a) { case 1: if (b) break; default: g(); }",
            ],
        );
        accepts(&[
            "switch (a) { case 1: case 2: f(); break; default: g(); }",
            "switch (a) { case 1: f(); // falls through\n case 2: g(); }",
            "switch (a) { case 1: { f(); /* fallthrough */ } case 2: g(); }",
            "for (;;) { switch (a) { case 1: continue; case 2: g(); } }",
            "switch (a) { case 1: if (b) break; else throw c; default: g(); }",
            "switch (a) { case 1: f(); }",
        ]);
    }

    #[test]
    fn duplicate_keys() {
        flags(
            "duplicate-key",
            &[
                "f({ a: 1, b: 2, a: 3 });",
                "f({ a: 1, 'a': 2 });",
                "f({ a() {}, get a() { return 1; } });",
                "f(<b c={1} c={2}/>);",
                "f(class { m() {} m() {} });",
                "f(class { m() {} m = 1; });",
            ],
        );
        accepts(&[
            "f({ a: 1, b: 2 });",
            "f({ a: 1, ...x, a: 2 });",
            "f({ get a() { return 1; }, set a(v) {} });",
            "f({ [a]: 1, [a]: 2 });",
            "f(<b c={1} {...x} c={2}/>);",
            "f(class { m() {} static m() {} });",
            "f(class { m(a: string): void; m(a: any) {} });",
            "f(class { get a() { return 1; } set a(v) {} });",
        ]);
    }

    #[test]
    fn callbacks_without_a_return() {
        flags(
            "missing-callback-return",
            &[
                "f(xs.map(x => { g(x); }));",
                "f(xs.filter(function (x) { x.ok; }));",
                "f(xs.reduce((a, b) => { if (b) return; g(a); }));",
            ],
        );
        accepts(&[
            "f(xs.map(x => { return g(x); }));",
            "f(xs.map(x => g(x)));",
            "f(xs.forEach(x => { g(x); }));",
            "f(xs.map(() => {}));",
            "f(xs.map(async x => { g(x); }));",
            "f(xs.find(x => { if (x.a) { return true; } }));",
            "f(xs.map(() => { throw new E(); }));",
            "f(xs.map(callback));",
        ]);
    }

    #[test]
    fn loops_that_run_once() {
        flags(
            "loop-runs-once",
            &[
                "while (a) { f(); break; }",
                "function g() { for (let i = 0; i < 9; i++) { return i; } } g();",
                "do { throw a; } while (b);",
            ],
        );
        accepts(&[
            "while (a) { if (b) break; f(); }",
            "while (a) { if (b) continue; break; }",
            "while (true) { f(); break; }",
            "function g() { for (const x of xs) { return x; } } g();",
            "do { f(); break; } while (false);",
            "while (a) { for (;;) { f(); } }",
        ]);
    }

    #[test]
    fn writes_to_constants() {
        flags(
            "const-reassignment",
            &[
                "const a = 1; a = 2;",
                "const a = 1; a++;",
                "import a from 'a'; a = 1;",
                "for (const i = 0; i < 9; i++) f(i);",
            ],
        );
        accepts(&[
            "let a = 1; a = 2; f(a);",
            "const a = {}; a.b = 1;",
            "for (const x of xs) f(x);",
        ]);
    }

    #[test]
    fn jumps_inside_finally() {
        flags(
            "unsafe-finally",
            &[
                "function g() { try { f(); } finally { return 1; } } g();",
                "try { f(); } finally { if (a) throw b; }",
                "for (const x of xs) { try { f(); } finally { continue; } }",
                "x: for (const x of xs) { try { f(); } finally { for (;;) { break x; } } }",
            ],
        );
        accepts(&[
            "try { f(); } finally { g(); }",
            "try { f(); } finally { xs.forEach(x => { return x; }); }",
            "try { f(); } finally { for (const x of xs) { if (x) break; } }",
            "try { f(); } finally { switch (a) { case 1: break; } }",
            "function g() { try { return 1; } catch (e) { throw e; } finally { f(); } } g();",
        ]);
    }

    #[test]
    fn empty_catches() {
        flags("empty-catch", &["try { f(); } catch (e) {}", "try { f(); } catch {}"]);
        accepts(&[
            "try { f(); } catch (e) { g(e); }",
            "try { f(); } catch { /* arquivo opcional */ }",
            "try { f(); } catch (_) {}",
            "try { f(); } catch (ignored) {}",
        ]);
    }
}
