//! Métrica 4.4: LCOM4, falta de coesão entre métodos (Hitz e Montazeri, 1995).
//!
//! Dado o grafo não direcionado em que os vértices são os métodos e atributos de instância da
//! classe, com uma aresta entre
//!
//! - um método e cada atributo que ele acessa por `this`, e
//! - dois métodos, quando um menciona o outro por `this`,
//!
//! `LCOM4` é o número de componentes conexos que contêm algum método. `1` é uma classe coesa; `n > 1`
//! indica `n` responsabilidades que não se tocam.
//!
//! Ficam de fora o construtor, que inicializa tudo e ligaria qualquer par de atributos, os membros
//! estáticos, que não pertencem à instância, e os métodos sem corpo. Campos que guardam uma função
//! (`salvar = () => {...}`) são métodos. Um getter e um setter de mesmo nome são um único vértice.
//! Membros herdados contam como atributos, já que são estado compartilhado do ponto de vista da
//! classe.

use std::borrow::Cow;

use oxc::ast::ast::*;
use oxc::ast_visit::{Visit, walk};
use oxc::semantic::{Scoping, SymbolId};
use oxc::syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

/// Coesão de uma classe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cohesion {
    /// Os métodos de cada componente, na ordem em que aparecem. O LCOM4 é a quantidade de grupos.
    pub groups: Vec<Vec<String>>,
}

impl Cohesion {
    pub fn lcom4(&self) -> u32 {
        self.groups.len() as u32
    }
}

/// Mede a classe, ou devolve `None` se ela não tem métodos de instância.
pub fn measure<'a>(class: &Class<'a>, scoping: &Scoping) -> Option<Cohesion> {
    let mut graph = MemberGraph::default();
    for element in &class.body.body {
        let Some((key, body)) = instance_method(element) else { continue };
        let mut usage =
            ThisUsage { scoping, aliases: FxHashSet::default(), rebound: 0, members: Vec::new() };
        match body {
            MethodBody::Method(function) => {
                walk::walk_function(&mut usage, function, ScopeFlags::Function)
            }
            MethodBody::Field(Expression::ArrowFunctionExpression(arrow)) => {
                walk::walk_arrow_function_expression(&mut usage, arrow);
            }
            // Uma `function` guardada em um campo recebe a instância como `this` ao ser chamada.
            MethodBody::Field(Expression::FunctionExpression(function)) => {
                walk::walk_function(&mut usage, function, ScopeFlags::Function);
            }
            MethodBody::Field(_) => continue,
        }
        let method = graph.vertex(key);
        graph.mark_method(method);
        for member in usage.members {
            let member = graph.vertex(member);
            graph.connect(method, member);
        }
    }
    graph.into_cohesion()
}

enum MethodBody<'c, 'a> {
    Method(&'c Function<'a>),
    Field(&'c Expression<'a>),
}

fn instance_method<'c, 'a>(
    element: &'c ClassElement<'a>,
) -> Option<(Cow<'a, str>, MethodBody<'c, 'a>)> {
    match element {
        ClassElement::MethodDefinition(method)
            if !method.r#static && !method.kind.is_constructor() && method.value.body.is_some() =>
        {
            Some((member_name(&method.key)?, MethodBody::Method(&method.value)))
        }
        ClassElement::PropertyDefinition(property) if !property.r#static => {
            let value = property.value.as_ref()?.get_inner_expression();
            value.is_function().then_some((member_name(&property.key)?, MethodBody::Field(value)))
        }
        _ => None,
    }
}

/// Nome do membro, com `#` nos privados. Chaves computadas dinâmicas não têm nome.
fn member_name<'a>(key: &PropertyKey<'a>) -> Option<Cow<'a, str>> {
    match key.private_name() {
        Some(name) => Some(Cow::Owned(format!("#{name}"))),
        None => key.static_name(),
    }
}

/// Conjuntos disjuntos sobre os membros da classe.
#[derive(Default)]
struct MemberGraph<'a> {
    ids: FxHashMap<Cow<'a, str>, usize>,
    names: Vec<Cow<'a, str>>,
    parent: Vec<usize>,
    /// Na ordem de declaração e sem repetir getters e setters de mesmo nome.
    methods: Vec<usize>,
}

impl<'a> MemberGraph<'a> {
    fn vertex(&mut self, name: Cow<'a, str>) -> usize {
        *self.ids.entry(name.clone()).or_insert_with(|| {
            self.names.push(name);
            self.parent.push(self.parent.len());
            self.parent.len() - 1
        })
    }

    fn mark_method(&mut self, vertex: usize) {
        if !self.methods.contains(&vertex) {
            self.methods.push(vertex);
        }
    }

    fn root(&mut self, mut vertex: usize) -> usize {
        while self.parent[vertex] != vertex {
            self.parent[vertex] = self.parent[self.parent[vertex]];
            vertex = self.parent[vertex];
        }
        vertex
    }

    fn connect(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.parent[a] = b;
    }

    fn into_cohesion(mut self) -> Option<Cohesion> {
        let mut roots: Vec<usize> = Vec::new();
        let mut groups: Vec<Vec<String>> = Vec::new();
        for method in std::mem::take(&mut self.methods) {
            let root = self.root(method);
            let name = self.names[method].to_string();
            match roots.iter().position(|&known| known == root) {
                Some(group) => groups[group].push(name),
                None => {
                    roots.push(root);
                    groups.push(vec![name]);
                }
            }
        }
        (!groups.is_empty()).then_some(Cohesion { groups })
    }
}

/// Coleta os membros que um método acessa na própria instância.
struct ThisUsage<'s, 'a> {
    scoping: &'s Scoping,
    /// Variáveis que guardam a instância: `const self = this`.
    aliases: FxHashSet<SymbolId>,
    /// Quantas funções comuns ou classes aninhadas separam o ponto atual do método. Dentro delas,
    /// `this` é outro objeto.
    rebound: u32,
    members: Vec<Cow<'a, str>>,
}

impl<'a> ThisUsage<'_, 'a> {
    fn is_instance(&self, object: &Expression<'a>) -> bool {
        match object.get_inner_expression() {
            Expression::ThisExpression(_) => self.rebound == 0,
            Expression::Identifier(id) if !self.aliases.is_empty() => id
                .reference_id
                .get()
                .and_then(|reference| self.scoping.get_reference(reference).symbol_id())
                .is_some_and(|symbol| self.aliases.contains(&symbol)),
            _ => false,
        }
    }
}

impl<'a> Visit<'a> for ThisUsage<'_, 'a> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.rebound += 1;
        walk::walk_function(self, it, flags);
        self.rebound -= 1;
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        self.rebound += 1;
        walk::walk_class(self, it);
        self.rebound -= 1;
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if self.is_instance(&it.object) {
            self.members.push(Cow::Borrowed(it.property.name.as_str()));
        }
        walk::walk_static_member_expression(self, it);
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        if self.is_instance(&it.object) {
            self.members.push(Cow::Owned(format!("#{}", it.field.name)));
        }
        walk::walk_private_field_expression(self, it);
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        if self.is_instance(&it.object)
            && let Some(name) = it.static_property_name()
        {
            self.members.push(Cow::Borrowed(name.as_str()));
        }
        walk::walk_computed_member_expression(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let Some(init) = &it.init
            && self.is_instance(init)
        {
            match &it.id {
                BindingPattern::BindingIdentifier(id) => self.aliases.extend(id.symbol_id.get()),
                BindingPattern::ObjectPattern(pattern) => {
                    let names = pattern.properties.iter().filter_map(|it| it.key.static_name());
                    self.members.extend(names);
                }
                _ => {}
            }
        }
        walk::walk_variable_declarator(self, it);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::collect_classes;
    use crate::testing::with_context;

    /// Grupos de métodos da primeira classe.
    fn groups(source: &str) -> Option<Vec<Vec<String>>> {
        with_context("a.ts", source, |ctx| {
            let classes = collect_classes(ctx.semantic(), ctx.source);
            measure(classes[0].class, ctx.semantic().scoping()).map(|cohesion| cohesion.groups)
        })
    }

    #[track_caller]
    fn check(body: &str, expected: &[&[&str]]) {
        let found = groups(&format!("class A extends B {{ {body} }}")).unwrap();
        assert_eq!(found, expected, "{body}");
    }

    #[test]
    fn shared_attributes_connect_methods() {
        check("x = 1; a() { return this.x; } b() { this.x = 2; }", &[&["a", "b"]]);
        check("x = 1; y = 2; a() { return this.x; } b() { return this.y; }", &[&["a"], &["b"]]);
        // A ligação é transitiva: a-x-b-y-c.
        check("a() { this.x; } b() { this.x; this.y; } c() { this.y; }", &[&["a", "b", "c"]]);
    }

    #[test]
    fn calls_connect_methods() {
        check("a() { this.b(); } b() {}", &[&["a", "b"]]);
        check("a() { return [1].map(this.b); } b(x) {}", &[&["a", "b"]]);
    }

    #[test]
    fn published_reference_example() {
        // Exemplo com que a documentação do Project Metrics (Aivosto) apresenta o LCOM4: A chama B,
        // B usa x, C e D usam y e D chama E. São dois componentes.
        let others = "A() { this.B(); } B() { this.x; } D() { this.y; this.E(); } E() {}";
        check(&format!("{others} C() {{ this.y; }}"), &[&["A", "B"], &["D", "E", "C"]]);
        // Se C também usar x, a classe vira um componente só.
        check(&format!("{others} C() {{ this.y; this.x; }}"), &[&["A", "B", "D", "E", "C"]]);
    }

    #[test]
    fn constructors_and_statics_are_ignored() {
        check(
            "constructor() { super(); this.x = 1; this.y = 2; } a() { this.x; } b() { this.y; }
             static s() { return new A().x; }",
            &[&["a"], &["b"]],
        );
    }

    #[test]
    fn methods_without_state_are_isolated() {
        check("a() { return 1; } b() { return 2; }", &[&["a"], &["b"]]);
    }

    #[test]
    fn arrow_fields_are_methods() {
        check("x = 1; a = () => this.x; b() { return this.x; }", &[&["a", "b"]]);
        check("x = 1; a = () => this.b(); b = async () => {};", &[&["a", "b"]]);
    }

    #[test]
    fn getters_and_setters_with_the_same_name_are_one_vertex() {
        check(
            "get v() { return this._v; } set v(x) { this._v = x; } a() { this.v; }",
            &[&["v", "a"]],
        );
    }

    #[test]
    fn private_members_are_distinct_from_public_ones() {
        check("#x = 1; x = 2; a() { return this.#x; } b() { return this.x; }", &[&["a"], &["b"]]);
        check("a() { this.#b(); } #b() {}", &[&["a", "#b"]]);
    }

    #[test]
    fn this_is_followed_through_arrows_aliases_and_destructuring() {
        check("a() { [1].map(() => this.x); } b() { this.x; }", &[&["a", "b"]]);
        check(
            "a() { const self = this; run(function () { self.x; }); } b() { this.x; }",
            &[&["a", "b"]],
        );
        check("a() { const { x, y: z } = this; } b() { this.y; }", &[&["a", "b"]]);
        check("a() { this['x']; } b() { this.x; }", &[&["a", "b"]]);
    }

    #[test]
    fn this_inside_a_regular_function_is_another_object() {
        check("a() { run(function () { this.x; }); } b() { this.x; }", &[&["a"], &["b"]]);
        check("a() { return class { m() { this.x; } }; } b() { this.x; }", &[&["a"], &["b"]]);
    }

    #[test]
    fn classes_without_instance_methods_have_no_measure() {
        assert_eq!(groups("class A { x = 1; static m() {} constructor() {} }"), None);
        assert_eq!(groups("abstract class A { abstract m(): void }"), None);
    }
}
