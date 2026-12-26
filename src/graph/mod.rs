//! Grafo dirigido de dependências entre módulos, `G = (V, E)`.
//!
//! `V` são os arquivos do projeto e `E` contém `(a, b)` quando `a` depende de `b`. Várias
//! importações do mesmo módulo formam uma única aresta, que acumula os tipos de dependência.

use std::collections::VecDeque;

use petgraph::Direction;
use petgraph::algo::kosaraju_scc;
use petgraph::graphmap::DiGraphMap;
use petgraph::visit::EdgeFiltered;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::diagnostics::FileId;

/// Quando a dependência é carregada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum EdgeKind {
    /// Durante o carregamento do módulo: `import`, `export ... from` e `require` no nível superior.
    Runtime = 1,
    /// Nunca: só existe para o verificador de tipos.
    Type = 2,
    /// Sob demanda: `import()` e `require` dentro de funções.
    Lazy = 4,
}

#[derive(Debug, Clone, Copy)]
struct Edge {
    kinds: u8,
    /// Linha da primeira importação.
    line: u32,
}

impl Edge {
    fn is_any(self, kinds: &[EdgeKind]) -> bool {
        kinds.iter().any(|&kind| self.kinds & kind as u8 != 0)
    }
}

/// Um componente fortemente conectado com mais de um módulo, ou um módulo que importa a si mesmo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleGroup {
    /// Todos os módulos do componente, em ordem.
    pub modules: Vec<FileId>,
    /// Ciclos elementares que, juntos, passam por todas as arestas do componente. Os diretos
    /// (`a → b → a`) estão todos aqui; os demais são os mais curtos por cada aresta restante.
    pub cycles: Vec<Vec<FileId>>,
    /// A enumeração parou em [`MAX_CYCLES`].
    pub is_truncated: bool,
    /// O ciclo depende de importações de tipo e, portanto, não existe em tempo de execução.
    pub is_type_only: bool,
}

/// Limite de ciclos listados por componente. O número de ciclos elementares pode ser exponencial;
/// além deste ponto, a lista não ajuda mais do que o próprio componente.
pub const MAX_CYCLES: usize = 100;

#[derive(Debug, Default)]
pub struct ModuleGraph {
    graph: DiGraphMap<FileId, Edge>,
}

impl ModuleGraph {
    pub fn new(module_count: usize) -> Self {
        let mut graph = DiGraphMap::with_capacity(module_count, module_count * 4);
        for id in 0..module_count as FileId {
            graph.add_node(id);
        }
        Self { graph }
    }

    pub fn add(&mut self, from: FileId, to: FileId, kind: EdgeKind, line: u32) {
        match self.graph.edge_weight_mut(from, to) {
            Some(edge) => {
                edge.kinds |= kind as u8;
                edge.line = edge.line.min(line);
            }
            None => {
                self.graph.add_edge(from, to, Edge { kinds: kind as u8, line });
            }
        }
    }

    /// Módulos dos quais `module` depende. A quantidade é o acoplamento eferente, `Ce`.
    pub fn dependencies(&self, module: FileId) -> Vec<FileId> {
        self.neighbors(module, Direction::Outgoing)
    }

    /// Módulos que dependem de `module`. A quantidade é o acoplamento aferente, `Ca`.
    pub fn dependents(&self, module: FileId) -> Vec<FileId> {
        self.neighbors(module, Direction::Incoming)
    }

    fn neighbors(&self, module: FileId, direction: Direction) -> Vec<FileId> {
        let mut found: Vec<_> = self
            .graph
            .neighbors_directed(module, direction)
            // Um módulo que importa a si mesmo não está acoplado a outro.
            .filter(|&other| other != module)
            .collect();
        found.sort_unstable();
        found
    }

    /// Linha em que `from` importa `to`.
    pub fn import_line(&self, from: FileId, to: FileId) -> Option<u32> {
        self.graph.edge_weight(from, to).map(|edge| edge.line)
    }

    /// Ciclos de carregamento e, depois deles, os que só existem entre tipos.
    pub fn cycles(&self) -> Vec<CycleGroup> {
        let runtime = &[EdgeKind::Runtime];
        let mut groups: Vec<_> = self
            .components(runtime)
            .into_iter()
            .map(|modules| self.describe(modules, runtime, false))
            .collect();

        let in_runtime_cycle: FxHashSet<FileId> =
            groups.iter().flat_map(|group| group.modules.iter().copied()).collect();
        let compile = &[EdgeKind::Runtime, EdgeKind::Type];
        groups.extend(
            self.components(compile)
                .into_iter()
                // Um componente que já contém um ciclo de execução foi relatado acima.
                .filter(|modules| !modules.iter().any(|module| in_runtime_cycle.contains(module)))
                .map(|modules| self.describe(modules, compile, true)),
        );
        groups
    }

    /// Componentes fortemente conectados que contêm algum ciclo, em ordem de módulo.
    fn components(&self, kinds: &[EdgeKind]) -> Vec<Vec<FileId>> {
        let filtered = EdgeFiltered::from_fn(&self.graph, |(_, _, edge)| edge.is_any(kinds));
        let mut components: Vec<Vec<FileId>> = kosaraju_scc(&filtered)
            .into_iter()
            .filter(|modules| modules.len() > 1 || self.has_edge(modules[0], modules[0], kinds))
            .map(|mut modules| {
                modules.sort_unstable();
                modules
            })
            .collect();
        components.sort_unstable();
        components
    }

    fn has_edge(&self, from: FileId, to: FileId, kinds: &[EdgeKind]) -> bool {
        self.graph.edge_weight(from, to).is_some_and(|edge| edge.is_any(kinds))
    }

    fn describe(&self, modules: Vec<FileId>, kinds: &[EdgeKind], is_type_only: bool) -> CycleGroup {
        let inside: FxHashSet<FileId> = modules.iter().copied().collect();
        let edges: Vec<(FileId, FileId)> = modules
            .iter()
            .flat_map(|&from| {
                let mut targets: Vec<_> = self
                    .graph
                    .neighbors_directed(from, Direction::Outgoing)
                    .filter(|to| inside.contains(to) && self.has_edge(from, *to, kinds))
                    .collect();
                targets.sort_unstable();
                targets.into_iter().map(move |to| (from, to))
            })
            .collect();
        let mut successors: FxHashMap<FileId, Vec<FileId>> = FxHashMap::default();
        for &(from, to) in &edges {
            successors.entry(from).or_default().push(to);
        }

        let mut covered: FxHashSet<(FileId, FileId)> = FxHashSet::default();
        let mut cycles: Vec<Vec<FileId>> = Vec::new();
        let mut is_truncated = false;

        // Todos os ciclos diretos primeiro; uma aresta pode estar em um deles e em outros maiores.
        for &(from, to) in &edges {
            if from <= to && self.has_edge(to, from, kinds) {
                covered.extend([(from, to), (to, from)]);
                cycles.push(if from == to { vec![from] } else { vec![from, to] });
            }
        }
        for &edge in &edges {
            if cycles.len() >= MAX_CYCLES {
                is_truncated = true;
                break;
            }
            if covered.contains(&edge) {
                continue;
            }
            // Em um componente fortemente conectado sempre há um caminho de volta.
            let Some(cycle) = shortest_cycle(edge, &successors) else { continue };
            for (index, &module) in cycle.iter().enumerate() {
                covered.insert((module, cycle[(index + 1) % cycle.len()]));
            }
            cycles.push(cycle);
        }
        cycles.truncate(MAX_CYCLES);
        cycles.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
        CycleGroup { modules, cycles, is_truncated, is_type_only }
    }
}

/// O ciclo mais curto que passa pela aresta, começando pelo menor módulo.
fn shortest_cycle(
    (from, to): (FileId, FileId),
    successors: &FxHashMap<FileId, Vec<FileId>>,
) -> Option<Vec<FileId>> {
    let mut previous: FxHashMap<FileId, FileId> = FxHashMap::default();
    let mut queue = VecDeque::from([to]);
    previous.insert(to, from);
    while let Some(module) = queue.pop_front() {
        if module == from {
            let mut cycle = vec![from];
            let mut at = previous[&from];
            while at != from {
                cycle.push(at);
                at = previous[&at];
            }
            cycle.reverse();
            let first = cycle.iter().enumerate().min_by_key(|&(_, module)| module)?.0;
            cycle.rotate_left(first);
            return Some(cycle);
        }
        for &next in successors.get(&module).into_iter().flatten() {
            previous.entry(next).or_insert_with(|| {
                queue.push_back(next);
                module
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(module_count: usize, edges: &[(FileId, FileId)]) -> ModuleGraph {
        let mut graph = ModuleGraph::new(module_count);
        for &(from, to) in edges {
            graph.add(from, to, EdgeKind::Runtime, 1);
        }
        graph
    }

    #[test]
    fn coupling_counts_each_module_once() {
        let mut graph = graph(3, &[(0, 1), (0, 1), (0, 2), (1, 2)]);
        graph.add(0, 1, EdgeKind::Type, 7);
        assert_eq!(graph.dependencies(0), [1, 2]);
        assert_eq!(graph.dependents(2), [0, 1]);
        assert_eq!(graph.dependents(0), Vec::<FileId>::new());
        assert_eq!(graph.graph.edge_count(), 3);
        assert_eq!(graph.import_line(0, 1), Some(1));
    }

    #[test]
    fn an_acyclic_graph_has_no_cycles() {
        assert_eq!(graph(4, &[(0, 1), (0, 2), (1, 3), (2, 3)]).cycles(), []);
    }

    #[test]
    fn finds_direct_and_self_cycles() {
        let groups = graph(3, &[(0, 1), (1, 0), (2, 2)]).cycles();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].modules, [0, 1]);
        assert_eq!(groups[0].cycles, [[0, 1]]);
        assert_eq!(groups[1].cycles, [[2]]);
    }

    #[test]
    fn finds_indirect_cycles() {
        let groups = graph(5, &[(3, 1), (1, 2), (2, 3), (0, 1), (3, 4)]).cycles();
        assert_eq!(groups.len(), 1, "0 e 4 tocam o ciclo, mas não fazem parte dele");
        assert_eq!(groups[0].modules, [1, 2, 3]);
        assert_eq!(groups[0].cycles, [[1, 2, 3]]);
    }

    #[test]
    fn a_component_lists_cycles_covering_every_edge() {
        // 0 ⇄ 1 e também 0 → 1 → 2 → 0.
        let groups = graph(3, &[(0, 1), (1, 0), (1, 2), (2, 0)]).cycles();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].cycles, [vec![0, 1], vec![0, 1, 2]]);
    }

    #[test]
    fn type_only_cycles_are_told_apart() {
        let mut only_types = graph(2, &[(0, 1)]);
        only_types.add(1, 0, EdgeKind::Type, 1);
        let groups = only_types.cycles();
        assert_eq!(groups.len(), 1);
        assert!(groups[0].is_type_only);

        // Com um import comum na volta, o ciclo passa a existir em execução e é relatado uma vez.
        only_types.add(1, 0, EdgeKind::Runtime, 2);
        let groups = only_types.cycles();
        assert_eq!(groups.len(), 1);
        assert!(!groups[0].is_type_only);
    }

    #[test]
    fn lazy_dependencies_break_cycles() {
        let mut graph = graph(2, &[(0, 1)]);
        graph.add(1, 0, EdgeKind::Lazy, 1);
        assert_eq!(graph.cycles(), []);
        assert_eq!(graph.dependencies(1), [0], "mas ainda contam como acoplamento");
    }

    #[test]
    fn dense_components_are_truncated() {
        // Grafo completo com 20 módulos: 190 ciclos diretos.
        let edges: Vec<_> =
            (0..20).flat_map(|a| (0..20).filter(move |&b| a != b).map(move |b| (a, b))).collect();
        let groups = graph(20, &edges).cycles();
        assert_eq!(groups[0].modules.len(), 20);
        assert_eq!(groups[0].cycles.len(), MAX_CYCLES);
        assert!(groups[0].is_truncated);
    }

    #[test]
    fn long_chains_do_not_overflow_the_stack() {
        let count = 50_000;
        let mut edges: Vec<_> = (0..count - 1).map(|id| (id, id + 1)).collect();
        assert_eq!(graph(count as usize, &edges).cycles().len(), 0);
        edges.push((count - 1, 0));
        assert_eq!(graph(count as usize, &edges).cycles()[0].cycles[0].len(), count as usize);
    }
}
