//! Complexidade cognitiva, segundo o white paper da SonarSource.
//!
//! Três tipos de incremento somam-se em cada função:
//!
//! - **Estrutural**, `1 + nível de aninhamento`: `if`, `?:`, `switch`, laços e `catch`.
//! - **Híbrido**, `1`: `else if` e `else`. O corpo deles também aumenta o aninhamento.
//! - **Fundamental**, `1`: cada sequência de operadores `&&` ou `||` iguais, `break` e `continue`
//!   com rótulo, e recursão direta.
//!
//! Diferenças em relação ao white paper, explicadas em `docs/metricas.md`:
//!
//! - Cada função é medida sozinha, com aninhamento zero. No white paper, uma função aninhada soma
//!   no total da externa. O SonarJS atual também pontua cada função isoladamente.
//! - `{condicao && <Jsx/>}` não conta, por ser a forma idiomática de renderização condicional.
//! - Só a recursão direta é detectada.

use oxc::ast::ast::*;
use oxc::ast_visit::{Visit, walk};
use oxc::syntax::operator::LogicalOperator;
use oxc::syntax::scope::ScopeFlags;

use crate::semantic::{FunctionInfo, PerFunction, SelfReference};

/// Complexidade de cada função de `functions`, na mesma ordem.
pub fn measure<'a>(program: &Program<'a>, functions: &[FunctionInfo<'a>]) -> Vec<u32> {
    let mut visitor = Cognitive { infos: functions, functions: PerFunction::new(State::default()) };
    visitor.visit_program(program);
    visitor
        .functions
        .into_values()
        .into_iter()
        .map(|state| state.score + u32::from(state.is_recursive))
        .collect()
}

#[derive(Default)]
struct State {
    score: u32,
    nesting: u32,
    is_recursive: bool,
}

struct Cognitive<'f, 'a> {
    infos: &'f [FunctionInfo<'a>],
    functions: PerFunction<State>,
}

impl<'a> Cognitive<'_, 'a> {
    /// Incremento que cresce com o aninhamento.
    fn structural(&mut self) {
        let state = self.functions.current();
        state.score += 1 + state.nesting;
    }

    /// Incremento fixo.
    fn fundamental(&mut self) {
        self.functions.current().score += 1;
    }

    fn nested(&mut self, visit: impl FnOnce(&mut Self)) {
        self.functions.current().nesting += 1;
        visit(self);
        self.functions.current().nesting -= 1;
    }

    fn if_chain(&mut self, it: &IfStatement<'a>, is_else_if: bool) {
        if is_else_if {
            self.fundamental();
        } else {
            self.structural();
        }
        self.visit_expression(&it.test);
        self.nested(|visitor| visitor.visit_statement(&it.consequent));
        match &it.alternate {
            Some(Statement::IfStatement(next)) => self.if_chain(next, true),
            Some(alternate) => {
                self.fundamental();
                self.nested(|visitor| visitor.visit_statement(alternate));
            }
            None => {}
        }
    }

    /// Percorre uma expressão lógica na ordem de leitura, contando cada troca de operador.
    ///
    /// `??` não conta, como as demais formas abreviadas de lidar com nulos, mas separa sequências.
    fn logical_sequence(
        &mut self,
        it: &LogicalExpression<'a>,
        previous: &mut Option<LogicalOperator>,
    ) {
        self.logical_operand(&it.left, previous);
        if *previous != Some(it.operator) {
            if !it.operator.is_coalesce() {
                self.fundamental();
            }
            *previous = Some(it.operator);
        }
        self.logical_operand(&it.right, previous);
    }

    fn logical_operand(
        &mut self,
        operand: &Expression<'a>,
        previous: &mut Option<LogicalOperator>,
    ) {
        match operand {
            Expression::LogicalExpression(inner) => self.logical_sequence(inner, previous),
            other => self.visit_expression(other),
        }
    }

    /// Condições de `a && b && <Jsx/>`, sem contar os `&&` que levam até o elemento.
    fn jsx_guards(&mut self, it: &LogicalExpression<'a>) {
        match &it.left {
            Expression::LogicalExpression(left) if left.operator.is_and() => self.jsx_guards(left),
            left => self.visit_expression(left),
        }
        self.visit_expression(&it.right);
    }

    fn mark_recursion(&mut self, callee: &Expression<'a>) {
        let matches = |reference: SelfReference<'a>| match (callee, reference) {
            (Expression::Identifier(id), SelfReference::Name(name)) => id.name == name,
            (Expression::StaticMemberExpression(member), SelfReference::This(name)) => {
                matches!(member.object, Expression::ThisExpression(_))
                    && member.property.name == name
            }
            (Expression::PrivateFieldExpression(member), SelfReference::This(name)) => {
                matches!(member.object, Expression::ThisExpression(_))
                    && name.strip_prefix('#') == Some(member.field.name.as_str())
            }
            _ => false,
        };
        let infos = self.infos;
        let called = self
            .functions
            .open()
            .iter()
            .rev()
            .copied()
            .find(|&index| infos[index].self_reference.is_some_and(matches));
        if let Some(index) = called {
            self.functions.get_mut(index).is_recursive = true;
        }
    }
}

impl<'a> Visit<'a> for Cognitive<'_, 'a> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if it.body.is_none() {
            return;
        }
        self.functions.enter(State::default());
        walk::walk_function(self, it, flags);
        self.functions.leave();
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.functions.enter(State::default());
        walk::walk_arrow_function_expression(self, it);
        self.functions.leave();
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.if_chain(it, false);
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.structural();
        self.visit_expression(&it.test);
        self.nested(|visitor| {
            visitor.visit_expression(&it.consequent);
            visitor.visit_expression(&it.alternate);
        });
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        self.structural();
        self.visit_expression(&it.discriminant);
        self.nested(|visitor| {
            for case in &it.cases {
                visitor.visit_switch_case(case);
            }
        });
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        self.structural();
        if let Some(init) = &it.init {
            self.visit_for_statement_init(init);
        }
        if let Some(test) = &it.test {
            self.visit_expression(test);
        }
        if let Some(update) = &it.update {
            self.visit_expression(update);
        }
        self.nested(|visitor| visitor.visit_statement(&it.body));
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.structural();
        self.visit_for_statement_left(&it.left);
        self.visit_expression(&it.right);
        self.nested(|visitor| visitor.visit_statement(&it.body));
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.structural();
        self.visit_for_statement_left(&it.left);
        self.visit_expression(&it.right);
        self.nested(|visitor| visitor.visit_statement(&it.body));
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.structural();
        self.visit_expression(&it.test);
        self.nested(|visitor| visitor.visit_statement(&it.body));
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.structural();
        self.nested(|visitor| visitor.visit_statement(&it.body));
        self.visit_expression(&it.test);
    }

    fn visit_catch_clause(&mut self, it: &CatchClause<'a>) {
        self.structural();
        if let Some(param) = &it.param {
            self.visit_catch_parameter(param);
        }
        self.nested(|visitor| visitor.visit_block_statement(&it.body));
    }

    fn visit_break_statement(&mut self, it: &BreakStatement<'a>) {
        if it.label.is_some() {
            self.fundamental();
        }
    }

    fn visit_continue_statement(&mut self, it: &ContinueStatement<'a>) {
        if it.label.is_some() {
            self.fundamental();
        }
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        self.logical_sequence(it, &mut None);
    }

    fn visit_jsx_expression_container(&mut self, it: &JSXExpressionContainer<'a>) {
        match &it.expression {
            JSXExpression::LogicalExpression(logical)
                if logical.operator.is_and() && logical.right.is_jsx() =>
            {
                self.jsx_guards(logical);
            }
            _ => walk::walk_jsx_expression_container(self, it),
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.mark_recursion(&it.callee);
        walk::walk_call_expression(self, it);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::collect_functions;
    use crate::testing::with_context;

    fn functions(source: &str) -> Vec<u32> {
        with_context("a.tsx", source, |ctx| {
            let infos = collect_functions(ctx.program, ctx.source);
            let scores = measure(ctx.program, &infos);
            assert_eq!(scores.len(), infos.len(), "os visitors divergiram sobre as funções");
            scores[1..].to_vec()
        })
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
    fn linear_code_is_free() {
        check("const x = a + b; try { x(); } finally { a(); } return x;", 0);
        check("return a?.b ?? c;", 0);
        check("for (const x of a) { break; }", 1);
    }

    #[test]
    fn nesting_is_penalized() {
        check("if (a) {}", 1);
        check("if (a) { if (b) {} }", 3);
        check("if (a) { if (b) { if (c) {} } }", 6);
        check("if (a) {} if (b) {} if (c) {}", 3);
        check("while (a) { do { for (;;) {} } while (b) }", 6);
    }

    #[test]
    fn else_branches_cost_one_regardless_of_nesting() {
        check("if (a) {} else {}", 2);
        check("if (a) {} else if (b) {} else {}", 3);
        check("if (a) {} else { if (b) {} }", 4);
        // if externo 1; if interno 2; else if 1; else 1.
        check("if (a) { if (b) {} else if (c) {} else {} }", 5);
        // O corpo de um else if fica no mesmo nível do corpo do if.
        check("if (a) {} else if (b) { if (c) {} }", 4);
    }

    #[test]
    fn a_switch_counts_once() {
        check("switch (a) { case 1: break; case 2: break; default: }", 1);
        check("switch (a) { case 1: if (b) {} }", 3);
    }

    #[test]
    fn ternaries_nest() {
        check("return a ? b : c;", 1);
        check("return a ? b : c ? 1 : 2;", 3);
    }

    #[test]
    fn only_catch_counts_in_a_try() {
        check("try { if (a) {} } catch { if (b) {} } finally { if (c) {} }", 5);
    }

    #[test]
    fn logical_operators_count_by_sequence() {
        check("return a && b && c;", 1);
        check("return a && b || c;", 2);
        check("return a && b && c || a || b && c;", 3);
        check("return a && !(b && c);", 2);
        check("return a || (b && c);", 2);
        check("return (a && b) ?? (b && c);", 2);
        check("if (a && b) {}", 2);
    }

    #[test]
    fn labelled_jumps_count() {
        check("x: for (;;) { break x; }", 2);
        check("x: for (;;) { for (;;) { continue x; } }", 4);
    }

    #[test]
    fn direct_recursion_counts_once() {
        assert_eq!(functions("function f(n) { return n < 2 ? n : f(n - 1) + f(n - 2); }"), [2]);
        // Pela variável, e de dentro de um callback.
        assert_eq!(functions("const walk = n => { n.kids.forEach(k => walk(k)); };"), [1, 0]);
        assert_eq!(
            functions("class A { m() { this.m(); } #p() { this.#p(); } q() { this.m(); } }"),
            [1, 1, 0]
        );
        assert_eq!(functions("function a() { b(); } function b() { a(); }"), [0, 0]);
        // O método `push` chama a função `push`, que é outra.
        assert_eq!(functions("A.prototype.push = function (x) { push(this, x); };"), [0]);
        assert_eq!(functions("let f; f = n => n && f(n - 1);"), [2]);
    }

    #[test]
    fn jsx_conditional_rendering_is_free() {
        let component = |jsx: &str| format!("const A = ({{ a, b }}) => <div>{{{jsx}}}</div>;");
        assert_eq!(functions(&component("a && <b/>")), [0]);
        assert_eq!(functions(&component("a && b && <b/>")), [0]);
        assert_eq!(functions(&component("(a || b) && <b/>")), [1]);
        assert_eq!(functions(&component("a && b")), [1]);
        assert_eq!(functions(&component("a ? <b/> : null")), [1]);
    }

    #[test]
    fn nested_functions_start_from_zero() {
        let source = "function f(xs) { if (xs) { return xs.map(x => { if (x) {} }); } }";
        assert_eq!(functions(source), [1, 1]);
    }

    // Exemplos do white paper "Cognitive Complexity" (SonarSource), com os valores publicados.

    #[test]
    fn white_paper_sum_of_primes_is_7() {
        let source = "function sumOfPrimes(max) {
            let total = 0;
            OUT: for (let i = 1; i <= max; ++i) {   // +1
                for (let j = 2; j < i; ++j) {       // +2
                    if (i % j === 0) {              // +3
                        continue OUT;               // +1
                    }
                }
                total += i;
            }
            return total;
        }";
        assert_eq!(functions(source), [7]);
    }

    #[test]
    fn white_paper_get_words_is_1() {
        let source = "function getWords(number) {
            switch (number) {                       // +1
                case 1: return 'one';
                case 2: return 'a couple';
                case 3: return 'a few';
                default: return 'lots';
            }
        }";
        assert_eq!(functions(source), [1]);
    }

    #[test]
    fn white_paper_my_method_is_9() {
        let source = "function myMethod() {
            try {
                if (condition1) {                   // +1
                    for (let i = 0; i < 10; i++) {  // +2
                        while (condition2) {}       // +3
                    }
                }
            } catch (e) {                           // +1
                if (condition2) {}                  // +2
            }
        }";
        assert_eq!(functions(source), [9]);
    }

    #[test]
    fn white_paper_overridden_symbol_from_is_19() {
        let source = "function overriddenSymbolFrom(classType) {
            if (classType.isUnknown()) {                                     // +1
                return Symbols.unknownMethodSymbol;
            }
            let unknownFound = false;
            const symbols = classType.getSymbol().members().lookup(name);
            for (const overrideSymbol of symbols) {                          // +1
                if (overrideSymbol.isKind(MTH) && !overrideSymbol.isStatic()) { // +2 +1
                    const methodSymbol = overrideSymbol;
                    if (canOverride(methodSymbol)) {                         // +3
                        const overriding = checkParameters(methodSymbol, classType);
                        if (overriding === null) {                           // +4
                            if (!unknownFound) {                             // +5
                                unknownFound = true;
                            }
                        } else if (overriding) {                             // +1
                            return methodSymbol;
                        }
                    }
                }
            }
            if (unknownFound) {                                              // +1
                return Symbols.unknownMethodSymbol;
            }
            return null;
        }";
        assert_eq!(functions(source), [19]);
    }

    #[test]
    fn white_paper_to_regexp_is_20() {
        let source = r#"function toRegexp(antPattern, directorySeparator) {
            const escaped = '\\' + directorySeparator;
            let sb = '^';
            let i = antPattern.startsWith('/') || antPattern.startsWith('\\') ? 1 : 0; // +1 +1
            while (i < antPattern.length) {                                  // +1
                const ch = antPattern.charAt(i);
                if (SPECIAL_CHARS.indexOf(ch) !== -1) {                      // +2
                    sb += '\\' + ch;
                } else if (ch === '*') {                                     // +1
                    if (i + 1 < antPattern.length && antPattern.charAt(i + 1) === '*') { // +3 +1
                        if (i + 2 < antPattern.length && isSlash(antPattern.charAt(i + 2))) { // +4 +1
                            sb += '(?:.*' + escaped + '|)';
                            i += 2;
                        } else {                                             // +1
                            sb += '.*';
                            i += 1;
                        }
                    } else {                                                 // +1
                        sb += '[^' + escaped + ']*?';
                    }
                } else if (ch === '?') {                                     // +1
                    sb += '[^' + escaped + ']';
                } else if (isSlash(ch)) {                                    // +1
                    sb += escaped;
                } else {                                                     // +1
                    sb += ch;
                }
                i++;
            }
            return sb + '$';
        }"#;
        assert_eq!(functions(source), [20]);
    }

    #[test]
    fn white_paper_add_version_is_35_minus_the_second_catch() {
        // O original em Java tem um segundo `catch` (+2) que não existe em JavaScript: 35 - 2 = 33.
        let source = "function addVersion(entry, txn) {
            const ti = persistit.getTransactionIndex();
            while (true) {                                                   // +1
                try {
                    if (frst !== null) {                                     // +2
                        if (frst.getVersion() > entry.getVersion()) {        // +3
                            throw new RollbackException();
                        }
                        if (txn.isActive()) {                                // +3
                            for (let e = frst; e !== null; e = e.getPrevious()) { // +4
                                const depends = ti.wwDependency(e.getVersion());
                                if (depends === TIMED_OUT) {                 // +5
                                    throw new WWRetryException(version);
                                }
                                if (depends !== 0 && depends !== ABORTED) {  // +5 +1
                                    throw new RollbackException();
                                }
                            }
                        }
                    }
                    entry.setPrevious(frst);
                    frst = entry;
                    break;
                } catch (re) {                                               // +2
                    try {
                        const depends = ti.wwDependency(re.getVersionHandle());
                        if (depends !== 0 && depends !== ABORTED) {          // +3 +1
                            throw new RollbackException();
                        }
                    } catch (ie) {                                           // +3
                        throw new PersistitInterruptedException(ie);
                    }
                }
            }
        }";
        assert_eq!(functions(source), [33]);
    }
}
