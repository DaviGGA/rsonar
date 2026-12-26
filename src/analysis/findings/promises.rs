//! Promises esquecidas.
//!
//! Sem um verificador de tipos, só há certeza sobre o que uma chamada devolve quando a declaração da
//! função está à vista: no próprio arquivo, na mesma classe ou em outro módulo do projeto.

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::semantic::NodeId;
use oxc::span::{GetSpan, Span};

use super::expressions::is_global_name;
use super::{Checker, PendingCall};
use crate::diagnostics::{Issue, RuleId};
use crate::semantic::ImportedName;
use crate::semantic::flow::{self, AsyncFunction};

/// O que se sabe sobre a função chamada.
enum Called<'a> {
    Unknown,
    Async(AsyncFunction),
    /// Declarada em outro módulo.
    Imported {
        specifier: &'a str,
        name: &'a str,
    },
}

impl From<Option<AsyncFunction>> for Called<'_> {
    fn from(function: Option<AsyncFunction>) -> Self {
        function.map_or(Called::Unknown, Called::Async)
    }
}

impl<'a> Checker<'_, 'a> {
    /// Uma Promise usada como comando, sem `await`, `.catch()` ou `void`.
    pub(super) fn floating_promise(&mut self, node: NodeId, it: &ExpressionStatement<'a>) {
        let scoping = self.semantic().scoping();
        match it.expression.get_inner_expression() {
            Expression::NewExpression(new) if is_global_name(&new.callee, "Promise", scoping) => {
                // Um executor que não recebe `reject` não tem como rejeitar.
                if new.arguments.first().is_some_and(receives_reject) {
                    self.report_floating(
                        it.span,
                        "A Promise criada aqui não é aguardada nem tratada.",
                    );
                }
            }
            Expression::CallExpression(call) => {
                if let Some(is_handled) = self.promise_chain(call) {
                    if !is_handled {
                        self.report(
                            RuleId::FloatingPromise,
                            it.span,
                            "A cadeia de `.then()` não trata uma rejeição.",
                            "Termine a cadeia com `.catch(...)` ou use `await` dentro de um `try`.",
                        );
                    }
                    return;
                }
                let message = if call.callee.get_inner_expression().is_function() {
                    "A Promise desta função async não é aguardada nem tratada.".to_owned()
                } else {
                    let callee = self.snippet(call.callee.span());
                    format!("A Promise de `{callee}()` não é aguardada nem tratada.")
                };
                match self.called(node, &call.callee) {
                    Called::Async(AsyncFunction::MayReject) => {
                        self.report_floating(it.span, &message);
                    }
                    Called::Imported { specifier, name } => {
                        let issue = self.floating_issue(it.span, &message);
                        self.found.pending.push(PendingCall {
                            specifier: specifier.into(),
                            name: name.into(),
                            must_reject: true,
                            issue,
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn report_floating(&mut self, span: Span, message: &str) {
        let issue = self.floating_issue(span, message);
        self.found.issues.push(issue);
    }

    fn floating_issue(&self, span: Span, message: &str) -> Issue {
        self.ctx.issue(RuleId::FloatingPromise, span, message).suggest(
            "Use `await`, trate com `.catch(...)` ou marque com `void` se for intencional.",
        )
    }

    /// Para `x.then(...)` e `x.finally(...)`, se alguma parte da cadeia trata rejeições.
    fn promise_chain(&self, call: &CallExpression<'a>) -> Option<bool> {
        let mut method = chained_method(call)?;
        if !matches!(method.0, "then" | "catch" | "finally") {
            return None;
        }
        let mut arguments = call.arguments.len();
        loop {
            let (name, receiver) = method;
            // `then` com um argumento e `finally` só repassam a rejeição.
            if (name == "catch" && arguments > 0) || (name == "then" && arguments > 1) {
                return Some(true);
            }
            let Expression::CallExpression(previous) = receiver.get_inner_expression() else {
                // Comandos do Cypress têm `.then()`, mas não são Promises.
                return Some(receiver.is_specific_id("cy"));
            };
            if previous.callee.is_specific_id("cy") {
                return Some(true);
            }
            match chained_method(previous) {
                Some(next) => {
                    method = next;
                    arguments = previous.arguments.len();
                }
                None => return Some(false),
            }
        }
    }

    /// Uma Promise testada sem `await`: `if (temPermissao())`.
    pub(super) fn promise_in_condition(&mut self, test: &Expression<'a>) {
        match test.get_inner_expression() {
            Expression::UnaryExpression(it) if it.operator.is_not() => {
                self.promise_in_condition(&it.argument);
            }
            Expression::LogicalExpression(it) => {
                self.promise_in_condition(&it.left);
                self.promise_in_condition(&it.right);
            }
            Expression::CallExpression(call) => {
                let issue = self
                    .ctx
                    .issue(
                        RuleId::PromiseInCondition,
                        call.span,
                        format!(
                            "`{}()` devolve uma Promise, que é sempre verdadeira.",
                            self.snippet(call.callee.span())
                        ),
                    )
                    .suggest("Use `await` para testar o resultado.");
                let node = call.node_id.get();
                match self.called(node, &call.callee) {
                    Called::Async(_) => self.found.issues.push(issue),
                    Called::Imported { specifier, name } => self.found.pending.push(PendingCall {
                        specifier: specifier.into(),
                        name: name.into(),
                        must_reject: false,
                        issue,
                    }),
                    Called::Unknown => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn async_promise_executor(&mut self, it: &NewExpression<'a>) {
        if !is_global_name(&it.callee, "Promise", self.semantic().scoping()) {
            return;
        }
        let is_async = match it.arguments.first() {
            Some(Argument::ArrowFunctionExpression(it)) => it.r#async,
            Some(Argument::FunctionExpression(it)) => it.r#async,
            _ => false,
        };
        if is_async {
            self.report(
                RuleId::AsyncPromiseExecutor,
                it.span,
                "Um erro lançado neste executor async se perde: a Promise nunca é rejeitada.",
                "Faça o trabalho assíncrono fora do `new Promise`, ou chame `reject` em um `catch`.",
            );
        }
    }

    fn called(&self, node: NodeId, callee: &Expression<'a>) -> Called<'a> {
        let semantic = self.semantic();
        let scoping = semantic.scoping();
        match callee.get_inner_expression() {
            Expression::Identifier(id) => {
                let reference = id.reference_id.get().map(|id| scoping.get_reference(id));
                let Some(symbol) = reference.and_then(|reference| reference.symbol_id()) else {
                    return (id.name == "fetch").then_some(AsyncFunction::MayReject).into();
                };
                if let Some(import) = self.imports.get(symbol) {
                    return imported(import.specifier, import.name);
                }
                // Uma variável reatribuída pode guardar qualquer função.
                if scoping.symbol_is_mutated(symbol) {
                    return Called::Unknown;
                }
                flow::declared_async(semantic.nodes().kind(scoping.symbol_declaration(symbol)))
                    .into()
            }
            Expression::StaticMemberExpression(member) => match &member.object {
                Expression::ThisExpression(_) => {
                    self.own_method(node, member.property.name.as_str())
                }
                object if is_global_name(object, "Promise", scoping) => {
                    // `allSettled` nunca rejeita, e `resolve` só em casos incomuns.
                    matches!(member.property.name.as_str(), "all" | "race" | "any" | "reject")
                        .then_some(AsyncFunction::MayReject)
                        .into()
                }
                Expression::Identifier(id) => match self.imports.resolve(semantic, id) {
                    Some(import) if import.name == ImportedName::Namespace => Called::Imported {
                        specifier: import.specifier,
                        name: member.property.name.as_str(),
                    },
                    _ => Called::Unknown,
                },
                _ => Called::Unknown,
            },
            // Uma função chamada onde é declarada: `(async () => { ... })()`.
            _ => flow::async_value(callee).into(),
        }
    }

    /// Método `name` da classe em que o nó está, se `this` for a instância dela.
    fn own_method(&self, node: NodeId, name: &str) -> Called<'a> {
        let nodes = self.semantic().nodes();
        // Só arrow functions preservam o `this`, então a primeira função comum tem que ser o método.
        let member = nodes.ancestors(node).find_map(|it| match it.kind() {
            AstKind::Function(_) => Some(nodes.parent_id(it.id())),
            AstKind::PropertyDefinition(_) => Some(it.id()),
            _ => None,
        });
        let Some(member) = member else { return Called::Unknown };
        let is_instance = match nodes.kind(member) {
            AstKind::MethodDefinition(it) => !it.r#static,
            AstKind::PropertyDefinition(it) => !it.r#static,
            _ => false,
        };
        let AstKind::ClassBody(class) = nodes.parent_kind(member) else { return Called::Unknown };
        if !is_instance {
            return Called::Unknown;
        }
        for element in &class.body {
            if element.r#static() || element.static_name().is_none_or(|it| it != name) {
                continue;
            }
            return match element {
                ClassElement::MethodDefinition(it) => flow::async_body(&it.value).into(),
                ClassElement::PropertyDefinition(it) => {
                    it.value.as_ref().and_then(flow::async_value).into()
                }
                _ => Called::Unknown,
            };
        }
        Called::Unknown
    }
}

fn imported<'a>(specifier: &'a str, name: ImportedName<'a>) -> Called<'a> {
    match name {
        ImportedName::Named(name) => Called::Imported { specifier, name },
        ImportedName::Default => Called::Imported { specifier, name: "default" },
        ImportedName::Namespace => Called::Unknown,
    }
}

/// `(método, objeto)` de uma chamada como `objeto.metodo(...)`.
fn chained_method<'e, 'a>(call: &'e CallExpression<'a>) -> Option<(&'a str, &'e Expression<'a>)> {
    match call.callee.get_inner_expression() {
        Expression::StaticMemberExpression(member) => {
            Some((member.property.name.as_str(), &member.object))
        }
        _ => None,
    }
}

fn receives_reject(executor: &Argument<'_>) -> bool {
    let parameters = match executor {
        Argument::ArrowFunctionExpression(it) => &it.params,
        Argument::FunctionExpression(it) => &it.params,
        _ => return true,
    };
    parameters.items.len() > 1
}

#[cfg(test)]
mod tests {
    use super::super::tests::{accepts, flags};

    #[test]
    fn calls_to_local_async_functions() {
        flags(
            "floating-promise",
            &[
                "async function f() { await g(); } f();",
                "const f = async () => { await g(); }; f();",
                "(async () => { await g(); })();",
                "class A { async m() { await g(); } n() { this.m(); [1].forEach(() => this.x); } } new A();",
                "class A { m = async () => { await g(); }; n() { this.m(); } } new A();",
                "fetch('/x');",
                "Promise.all([a, b]);",
                "new Promise((resolve, reject) => { g(resolve, reject); });",
            ],
        );
        accepts(&[
            "async function f() { await g(); } await f();",
            "async function f() { await g(); } void f();",
            "async function f() { await g(); } f().catch(h);",
            "async function f() { await g(); } const p = f(); h(p);",
            "async function f() { try { await g(); } catch (e) { h(e); } } f();",
            "function f() { return g(); } f();",
            "let f = async () => { await g(); }; f = h; f();",
            "class A { async m() { await g(); } n() { h(function () { this.m(); }); } } new A();",
            "function fetch() {} fetch();",
            "Promise.allSettled([a, b]);",
            "new Promise(resolve => { setTimeout(resolve, 1); });",
            "desconhecida();",
        ]);
    }

    #[test]
    fn then_chains_need_a_handler() {
        flags(
            "floating-promise",
            &["f().then(g);", "f().then(g).then(h);", "f().then(g).finally(h);", "f().finally(h);"],
        );
        accepts(&[
            "f().then(g).catch(h);",
            "f().then(g, h);",
            "f().catch(h).then(g);",
            "f().then(g).catch(h).finally(i);",
            "cy.get('a').then(g);",
            "f().outra(g);",
        ]);
    }

    #[test]
    fn imported_functions_wait_for_the_other_module() {
        flags(
            "~floating-promise",
            &[
                "import { salvar } from './api'; salvar();",
                "import salvar from './api'; salvar();",
                "import * as api from './api'; api.salvar();",
            ],
        );
        accepts(&["import { salvar } from './api'; await salvar();"]);
    }

    #[test]
    fn promises_used_as_conditions() {
        flags(
            "promise-in-condition",
            &[
                "async function ok() { return true; } if (ok()) f();",
                "async function ok() { return true; } if (!ok()) f();",
                "async function ok() { return true; } if (a && ok()) f();",
                "async function ok() { return true; } f(ok() ? 1 : 2);",
                "async function ok() { return true; } while (ok()) f();",
            ],
        );
        flags("~promise-in-condition", &["import { ok } from './a'; if (ok()) f();"]);
        accepts(&[
            "async function ok() { return true; } if (await ok()) f();",
            "function ok() { return true; } if (ok()) f();",
        ]);
    }

    #[test]
    fn async_executors() {
        flags(
            "async-promise-executor",
            &[
                "f(new Promise(async resolve => { resolve(await g()); }));",
                "f(new Promise(async function (resolve) { resolve(1); }));",
            ],
        );
        accepts(&["f(new Promise(resolve => { resolve(1); }));", "f(new Fila(async () => {}));"]);
    }
}
