//! Tabela das funções de um arquivo, com nomes legíveis.
//!
//! Complexidade e aninhamento percorrem a AST separadamente e se encontram pelo índice da função.
//! O contrato é simples: o índice 0 é o código solto do módulo e as funções **com corpo** vêm em
//! seguida, na ordem em que o visitor padrão do Oxc as alcança.

use std::borrow::Cow;

use oxc::ast::ast::*;
use oxc::ast_visit::{Visit, walk};
use oxc::span::{GetSpan, Span};
use oxc::syntax::scope::ScopeFlags;
use rustc_hash::FxHashMap;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FunctionKind {
    /// Código fora de qualquer função.
    Module,
    Function,
    Arrow,
    Method,
    Constructor,
    Getter,
    Setter,
}

/// Como uma função é chamada de dentro dela mesma, para reconhecer recursão.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfReference<'a> {
    /// `nome()`
    Name(&'a str),
    /// `this.nome()`
    This(&'a str),
}

#[derive(Debug, Clone)]
pub struct FunctionInfo<'a> {
    pub name: Cow<'a, str>,
    pub kind: FunctionKind,
    /// Do nome, quando há um, até o fim da função.
    pub span: Span,
    pub self_reference: Option<SelfReference<'a>>,
}

/// Valores de uma métrica por função, indexados como em [`collect_functions`].
#[derive(Debug)]
pub struct PerFunction<T> {
    values: Vec<T>,
    stack: Vec<usize>,
}

impl<T> PerFunction<T> {
    /// Começa com o valor do código solto do módulo.
    pub fn new(module: T) -> Self {
        Self { values: vec![module], stack: vec![0] }
    }

    pub fn enter(&mut self, value: T) {
        self.stack.push(self.values.len());
        self.values.push(value);
    }

    /// Sai da função atual e devolve o índice dela.
    pub fn leave(&mut self) -> usize {
        debug_assert!(self.stack.len() > 1, "saiu de uma função em que não entrou");
        self.stack.pop().unwrap_or_default()
    }

    /// A função mais interna.
    pub fn current(&mut self) -> &mut T {
        let index = self.stack.last().copied().unwrap_or_default();
        &mut self.values[index]
    }

    /// Índices das funções abertas, da mais externa (o módulo) para a mais interna.
    pub fn open(&self) -> &[usize] {
        &self.stack
    }

    pub fn get_mut(&mut self, index: usize) -> &mut T {
        &mut self.values[index]
    }

    pub fn into_values(self) -> Vec<T> {
        self.values
    }
}

/// Lista as funções do arquivo. O índice 0 é o código solto do módulo.
pub fn collect_functions<'a>(program: &Program<'a>, source: &'a str) -> Vec<FunctionInfo<'a>> {
    let mut collector = Collector {
        source,
        functions: vec![FunctionInfo {
            name: Cow::Borrowed("(módulo)"),
            kind: FunctionKind::Module,
            span: program.span,
            self_reference: None,
        }],
        hints: FxHashMap::default(),
        classes: Vec::new(),
    };
    collector.visit_program(program);
    collector.functions
}

/// Nome deduzido do contexto em que uma função anônima aparece.
struct Hint<'a> {
    name: Cow<'a, str>,
    start: u32,
    kind: Option<FunctionKind>,
    self_reference: Option<SelfReference<'a>>,
}

struct Collector<'a> {
    source: &'a str,
    functions: Vec<FunctionInfo<'a>>,
    /// Por offset inicial da função (ou classe) anônima.
    hints: FxHashMap<u32, Hint<'a>>,
    classes: Vec<Cow<'a, str>>,
}

/// Funções que devolvem, embrulhada, a função que recebem: o nome da variável pertence ao argumento.
const WRAPPERS: [&str; 9] = [
    "memo",
    "forwardRef",
    "useCallback",
    "useMemo",
    "observer",
    "debounce",
    "throttle",
    "once",
    "cache",
];

impl<'a> Collector<'a> {
    fn push(&mut self, own_name: Option<&'a str>, span: Span, default_kind: FunctionKind) {
        let hint = self.hints.remove(&span.start);
        let own = own_name.map(|name| (Cow::Borrowed(name), SelfReference::Name(name)));
        let start = hint.as_ref().map_or(span.start, |hint| hint.start);
        let kind = hint.as_ref().and_then(|hint| hint.kind).unwrap_or(default_kind);
        let (name, self_reference) = match (own, hint) {
            (Some((name, reference)), _) => (name, Some(reference)),
            (None, Some(hint)) => (hint.name, hint.self_reference),
            (None, None) => (Cow::Borrowed("(anônima)"), None),
        };
        self.functions.push(FunctionInfo {
            name,
            kind,
            span: Span::new(start, span.end),
            self_reference,
        });
    }

    /// Registra o nome de `value`, se for uma função ou classe. O contexto mais externo é visitado
    /// primeiro e prevalece: em `const A = memo(() => ...)`, o nome é `A`.
    fn hint(&mut self, value: &Expression<'a>, hint: Hint<'a>) {
        let start = match value.get_inner_expression() {
            Expression::FunctionExpression(function) => function.span.start,
            Expression::ArrowFunctionExpression(function) => function.span.start,
            Expression::ClassExpression(class) => class.span.start,
            Expression::CallExpression(call)
                if callee_name(&call.callee).is_some_and(|name| WRAPPERS.contains(&name)) =>
            {
                if let Some(inner) = call.arguments.first().and_then(Argument::as_expression) {
                    self.hint(inner, hint);
                }
                return;
            }
            _ => return,
        };
        self.hints.entry(start).or_insert(hint);
    }

    fn named(name: &'a str, start: u32) -> Hint<'a> {
        Hint {
            name: Cow::Borrowed(name),
            start,
            kind: None,
            self_reference: Some(SelfReference::Name(name)),
        }
    }

    /// Nome de um membro da classe atual.
    fn member(
        &self,
        key: &PropertyKey<'a>,
        computed: bool,
    ) -> (Cow<'a, str>, Option<SelfReference<'a>>) {
        let key_text = key.span().source_text(self.source);
        let class = self.classes.last().map_or("", |class| class.as_ref());
        if computed {
            return (Cow::Owned(format!("{class}[{key_text}]")), None);
        }
        let reference = (key.is_identifier() || key.is_private_identifier())
            .then_some(SelfReference::This(key_text));
        (Cow::Owned(format!("{class}.{key_text}")), reference)
    }
}

/// Último nome de quem é chamado: `map` em `lista.map(...)`.
fn callee_name<'a>(callee: &Expression<'a>) -> Option<&'a str> {
    match callee.get_inner_expression() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::ChainExpression(chain) => {
            chain.expression.member_expression()?.static_property_name()
        }
        other => other.as_member_expression()?.static_property_name(),
    }
}

impl<'a> Visit<'a> for Collector<'a> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        // Sobrecargas, métodos abstratos e `declare function` não têm código a medir.
        if it.body.is_none() {
            return;
        }
        let name = it.id.as_ref().map(|id| id.name.as_str());
        self.push(name, it.span, FunctionKind::Function);
        walk::walk_function(self, it, flags);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.push(None, it.span, FunctionKind::Arrow);
        walk::walk_arrow_function_expression(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let hint = self.hints.remove(&it.span.start);
        let name = match (&it.id, hint) {
            (Some(id), _) => Cow::Borrowed(id.name.as_str()),
            (None, Some(hint)) => hint.name,
            (None, None) => Cow::Borrowed("(classe anônima)"),
        };
        self.classes.push(name);
        walk::walk_class(self, it);
        self.classes.pop();
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let (Some(init), BindingPattern::BindingIdentifier(id)) = (&it.init, &it.id) {
            self.hint(init, Self::named(id.name.as_str(), id.span.start));
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        let target = it.left.span().source_text(self.source);
        // Alvos longos ou de várias linhas não ajudam como nome.
        if target.len() <= 60 && !target.contains('\n') {
            // Em `A.prototype.push = ...`, chamar `push()` é chamar outra função.
            let self_reference = match &it.left {
                AssignmentTarget::AssignmentTargetIdentifier(id) => {
                    Some(SelfReference::Name(id.name.as_str()))
                }
                _ => None,
            };
            let hint = Hint {
                name: Cow::Borrowed(target),
                start: it.span.start,
                kind: None,
                self_reference,
            };
            self.hint(&it.right, hint);
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        let (name, self_reference) = self.member(&it.key, it.computed);
        let (name, kind) = match it.kind {
            MethodDefinitionKind::Constructor => (name, FunctionKind::Constructor),
            MethodDefinitionKind::Method => (name, FunctionKind::Method),
            MethodDefinitionKind::Get => (Cow::Owned(format!("get {name}")), FunctionKind::Getter),
            MethodDefinitionKind::Set => (Cow::Owned(format!("set {name}")), FunctionKind::Setter),
        };
        let start = it.key.span().start;
        self.hints
            .insert(it.value.span.start, Hint { name, start, kind: Some(kind), self_reference });
        walk::walk_method_definition(self, it);
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        if let Some(value) = &it.value {
            let (name, self_reference) = self.member(&it.key, it.computed);
            let start = it.key.span().start;
            self.hint(value, Hint { name, start, kind: None, self_reference });
        }
        walk::walk_property_definition(self, it);
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        let name = it.key.span().source_text(self.source);
        let (name, kind) = match it.kind {
            PropertyKind::Get => (Cow::Owned(format!("get {name}")), Some(FunctionKind::Getter)),
            PropertyKind::Set => (Cow::Owned(format!("set {name}")), Some(FunctionKind::Setter)),
            PropertyKind::Init => (Cow::Borrowed(name), it.method.then_some(FunctionKind::Method)),
        };
        let start = it.key.span().start;
        self.hint(&it.value, Hint { name, start, kind, self_reference: None });
        walk::walk_object_property(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Some(callee) = callee_name(&it.callee) {
            for argument in it.arguments.iter().filter_map(Argument::as_expression) {
                let start = argument.get_inner_expression().span().start;
                let name = Cow::Owned(format!("callback de {callee}"));
                self.hint(argument, Hint { name, start, kind: None, self_reference: None });
            }
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_jsx_attribute(&mut self, it: &JSXAttribute<'a>) {
        if let (
            JSXAttributeName::Identifier(name),
            Some(JSXAttributeValue::ExpressionContainer(value)),
        ) = (&it.name, &it.value)
            && let Some(expression) = value.expression.as_expression()
        {
            let start = expression.get_inner_expression().span().start;
            let name = Cow::Owned(format!("callback de {}", name.name));
            self.hint(expression, Hint { name, start, kind: None, self_reference: None });
        }
        walk::walk_jsx_attribute(self, it);
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        let start = it.declaration.span().start;
        let hint =
            || Hint { name: Cow::Borrowed("default"), start, kind: None, self_reference: None };
        match &it.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(_)
            | ExportDefaultDeclarationKind::ClassDeclaration(_) => {
                self.hints.insert(start, hint());
            }
            other => {
                if let Some(expression) = other.as_expression() {
                    self.hint(expression, hint());
                }
            }
        }
        walk::walk_export_default_declaration(self, it);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    fn names(source: &str) -> Vec<(String, FunctionKind)> {
        with_context("a.tsx", source, |ctx| {
            collect_functions(ctx.program, ctx.source)
                .iter()
                .skip(1)
                .map(|function| (function.name.to_string(), function.kind))
                .collect()
        })
    }

    #[test]
    fn names_functions_by_their_context() {
        use FunctionKind::*;
        let cases: &[(&str, &[(&str, FunctionKind)])] = &[
            ("function a() {}", &[("a", Function)]),
            ("const a = () => 1;", &[("a", Arrow)]),
            ("const a = function b() {};", &[("b", Function)]),
            ("const a = (() => 1) as F;", &[("a", Arrow)]),
            ("const A = React.memo(forwardRef((p, r) => null));", &[("A", Arrow)]),
            ("const r = xs.map(x => x);", &[("callback de map", Arrow)]),
            ("const r = xs?.map(x => x);", &[("callback de map", Arrow)]),
            ("setTimeout(function () {}, 1);", &[("callback de setTimeout", Function)]),
            ("exports.a = function () {};", &[("exports.a", Function)]),
            ("export default function () {}", &[("default", Function)]),
            ("export default () => 1;", &[("default", Arrow)]),
            (
                "const o = { a() {}, b: () => 1, get c() { return 1 } };",
                &[("a", Method), ("b", Arrow), ("get c", Getter)],
            ),
            (
                "class A { constructor() {} m() {} #p() {} get g() { return 1 } set s(v) {} f = () => 1; }",
                &[
                    ("A.constructor", Constructor),
                    ("A.m", Method),
                    ("A.#p", Method),
                    ("get A.g", Getter),
                    ("set A.s", Setter),
                    ("A.f", Arrow),
                ],
            ),
            ("const B = class { m() {} };", &[("B.m", Method)]),
            ("const x = <a onClick={() => 1}/>;", &[("callback de onClick", Arrow)]),
            ("(() => {})();", &[("(anônima)", Arrow)]),
        ];
        for (source, expected) in cases {
            let expected: Vec<_> =
                expected.iter().map(|&(name, kind)| (name.to_owned(), kind)).collect();
            assert_eq!(names(source), expected, "{source}");
        }
    }

    #[test]
    fn skips_signatures_without_a_body() {
        let source =
            "function a(x: string): void; function a(x: any) {} declare function b(): void;
            abstract class C { abstract m(): void; n() {} }";
        let found: Vec<_> = names(source).into_iter().map(|(name, _)| name).collect();
        assert_eq!(found, ["a", "C.n"]);
    }

    #[test]
    fn functions_come_in_source_order() {
        let source = "function a(b = () => 1) { return function c() { return () => 2; }; } const d = () => 3;";
        let found: Vec<_> = names(source).into_iter().map(|(name, _)| name).collect();
        assert_eq!(found, ["a", "(anônima)", "c", "(anônima)", "d"]);
    }
}
