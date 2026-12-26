//! Operações que transformam texto em código, HTML ou comandos.

use oxc::ast::AstKind;
use oxc::ast::ast::*;
use oxc::ast_visit::Visit;
use oxc::span::{GetSpan, Span};

use super::Checker;
use super::expressions::{is_constant_text, is_global_name, is_interpolated_text};
use crate::diagnostics::RuleId;
use crate::semantic::ImportedName;

const HTML_SUGGESTION: &str =
    "Use `textContent`, ou sanitize o conteúdo com uma biblioteca como DOMPurify.";

impl<'a> Checker<'_, 'a> {
    pub(super) fn dangerous_call(&mut self, it: &CallExpression<'a>) {
        let Some(first) = it.arguments.first().and_then(Argument::as_expression) else { return };
        let scoping = self.semantic().scoping();
        let is_global = |name| is_global_name(&it.callee, name, scoping);
        if is_global("eval") {
            self.report_eval(it.span, "`eval` executa qualquer texto com acesso ao escopo atual.");
        } else if is_global("Function") {
            self.report_eval(it.span, "`Function` compila texto como código.");
        } else if is_global("setTimeout") || is_global("setInterval") {
            let is_code =
                matches!(first, Expression::StringLiteral(_)) || is_interpolated_text(first);
            if is_code {
                self.report_eval(
                    it.span,
                    "Um temporizador que recebe texto o executa como `eval`.",
                );
            }
        }
        if self.runs_shell(&it.callee) && is_interpolated_text(first) {
            self.report(
                RuleId::ShellInjection,
                first.span(),
                "O comando é montado com valores dinâmicos e interpretado por um shell.",
                "Use `execFile` ou `spawn`, passando os valores em uma lista de argumentos.",
            );
        }
        self.html_call(it);
    }

    pub(super) fn dangerous_constructor(&mut self, it: &NewExpression<'a>) {
        if !it.arguments.is_empty()
            && is_global_name(&it.callee, "Function", self.semantic().scoping())
        {
            self.report_eval(it.span, "`new Function` compila texto como código.");
        }
    }

    fn report_eval(&mut self, span: Span, message: &str) {
        self.report(
            RuleId::DangerousEval,
            span,
            message,
            "Use uma função, uma tabela de operações ou `JSON.parse`.",
        );
    }

    /// Se a função é `exec` ou `execSync` de `child_process`.
    fn runs_shell(&self, callee: &Expression<'a>) -> bool {
        let semantic = self.semantic();
        let (import, name) = match callee {
            Expression::Identifier(id) => match self.imports.resolve(semantic, id) {
                Some(import) => match import.name {
                    ImportedName::Named(name) => (import, name),
                    _ => return false,
                },
                None => return false,
            },
            Expression::StaticMemberExpression(member) => match &member.object {
                Expression::Identifier(id) => match self.imports.resolve(semantic, id) {
                    Some(import) => (import, member.property.name.as_str()),
                    None => return false,
                },
                _ => return false,
            },
            _ => return false,
        };
        matches!(import.specifier, "child_process" | "node:child_process")
            && matches!(name, "exec" | "execSync")
    }

    /// `document.write(x)` e `elemento.insertAdjacentHTML(posicao, x)`.
    fn html_call(&mut self, it: &CallExpression<'a>) {
        let Expression::StaticMemberExpression(callee) = &it.callee else { return };
        let html = match callee.property.name.as_str() {
            "write" | "writeln"
                if is_global_name(&callee.object, "document", self.semantic().scoping()) =>
            {
                it.arguments.first()
            }
            "insertAdjacentHTML" => it.arguments.get(1),
            _ => return,
        };
        if let Some(html) = html.and_then(Argument::as_expression)
            && is_unsafe_html(html)
        {
            let method = callee.property.name;
            self.report(
                RuleId::UnsafeHtml,
                it.span,
                format!("`{method}` interpreta conteúdo dinâmico como HTML."),
                HTML_SUGGESTION,
            );
        }
    }

    pub(super) fn html_assignment(&mut self, it: &AssignmentExpression<'a>) {
        let AssignmentTarget::StaticMemberExpression(target) = &it.left else { return };
        let property = target.property.name.as_str();
        if matches!(property, "innerHTML" | "outerHTML") && is_unsafe_html(&it.right) {
            self.report(
                RuleId::UnsafeHtml,
                it.span,
                format!("`{property}` interpreta conteúdo dinâmico como HTML."),
                HTML_SUGGESTION,
            );
        }
    }

    pub(super) fn html_attribute(&mut self, it: &JSXAttribute<'a>) {
        let JSXAttributeName::Identifier(name) = &it.name else { return };
        let Some(JSXAttributeValue::ExpressionContainer(value)) = &it.value else { return };
        if name.name != "dangerouslySetInnerHTML" {
            return;
        }
        let is_unsafe = match &value.expression {
            JSXExpression::ObjectExpression(object) => object
                .properties
                .iter()
                .filter_map(ObjectPropertyKind::as_property)
                .any(|property| is_unsafe_html(&property.value)),
            other => other.as_expression().is_some_and(is_unsafe_html),
        };
        if is_unsafe {
            self.report(
                RuleId::UnsafeHtml,
                it.span,
                "`dangerouslySetInnerHTML` recebe conteúdo dinâmico.",
                "Renderize o conteúdo como texto, ou sanitize-o com uma biblioteca como DOMPurify.",
            );
        }
    }
}

/// Se o HTML depende de valores de execução que não passaram por algo que pareça uma sanitização.
fn is_unsafe_html<'a>(html: &Expression<'a>) -> bool {
    struct Sanitizer(bool);
    impl<'a> Visit<'a> for Sanitizer {
        fn enter_node(&mut self, kind: AstKind<'a>) {
            let AstKind::CallExpression(call) = kind else { return };
            self.0 |= match &call.callee {
                Expression::Identifier(id) => is_sanitizer(&id.name),
                Expression::StaticMemberExpression(member) => {
                    is_sanitizer(&member.property.name)
                        || matches!(&member.object, Expression::Identifier(id) if is_sanitizer(&id.name))
                }
                _ => false,
            };
        }
    }
    if is_constant_text(html) {
        return false;
    }
    let mut sanitizer = Sanitizer(false);
    sanitizer.visit_expression(html);
    !sanitizer.0
}

fn is_sanitizer(name: &str) -> bool {
    let name = name.to_lowercase();
    ["sanitize", "sanitise", "purify", "escape"].iter().any(|word| name.contains(word))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{accepts, flags};

    #[test]
    fn text_executed_as_code() {
        flags(
            "dangerous-eval",
            &[
                "eval(x);",
                "f(new Function('a', x));",
                "Function(x);",
                "setTimeout('f()', 10);",
                "setInterval(`f(${x})`, 10);",
            ],
        );
        accepts(&[
            "setTimeout(f, 10);",
            "setTimeout(() => f(), 10);",
            "function eval2() {} eval2(x);",
            "function g(eval) { eval(x); } g(1);",
            "f(new Function());",
        ]);
    }

    #[test]
    fn dynamic_html() {
        flags(
            "unsafe-html",
            &[
                "a.innerHTML = x;",
                "a.outerHTML = `<b>${x}</b>`;",
                "a.innerHTML += '<b>' + x;",
                "document.write(x);",
                "a.insertAdjacentHTML('beforeend', x);",
                "f(<b dangerouslySetInnerHTML={{ __html: x }}/>);",
            ],
        );
        accepts(&[
            "a.innerHTML = '';",
            "a.innerHTML = '<b>' + 'fixo' + '</b>';",
            "a.innerHTML = DOMPurify.sanitize(x);",
            "a.innerHTML = `<b>${escapeHtml(x)}</b>`;",
            "a.textContent = x;",
            "f(<b dangerouslySetInnerHTML={{ __html: '<i/>' }}/>);",
            "arquivo.write(x);",
        ]);
    }

    #[test]
    fn dynamic_shell_commands() {
        flags(
            "shell-injection",
            &[
                "import { exec } from 'child_process'; f(exec(`rm ${x}`));",
                "import cp from 'node:child_process'; cp.execSync('ls ' + x);",
                "const { exec } = require('child_process'); f(exec('ls ' + x, g));",
            ],
        );
        accepts(&[
            "import { exec } from 'child_process'; f(exec('ls -la'));",
            "import { execFile } from 'child_process'; f(execFile('ls', [x]));",
            "import { exec } from './banco'; f(exec(`select ${x}`));",
            "re.exec(`a${x}`);",
        ]);
    }
}
