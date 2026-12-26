//! Exportações e módulos sem uso no projeto.
//!
//! O uso se propaga pelas reexportações: importar `a` de um arquivo que faz
//! `export { a } from './b'` é usar `a` de `./b`. Pontos de entrada expõem tudo o que exportam.

use rustc_hash::FxHashSet;

use crate::analysis::dependencies::{ExportOrigin, LocalExport, ModuleFacts, ModuleSyntax, Names};
use crate::diagnostics::{Confidence, FileId, Issue, Location, RuleId};
use crate::graph::ModuleGraph;
use crate::project::EntryPoints;

/// `facts` tem uma posição por arquivo, vazia nos que não puderam ser lidos. `external_uses` são
/// módulos usados por arquivos que o rsonar não analisa.
pub fn check(
    facts: &[Option<ModuleFacts>],
    graph: &ModuleGraph,
    entry_points: &EntryPoints,
    external_uses: &[FileId],
) -> Vec<Issue> {
    let usage = Usage::compute(facts, entry_points, external_uses);
    let external_uses: FxHashSet<FileId> = external_uses.iter().copied().collect();
    let mut issues = Vec::new();
    for (index, module) in facts.iter().enumerate() {
        let file = index as FileId;
        let Some(module) = module else { continue };
        if entry_points.contains(file)
            || external_uses.contains(&file)
            || module.syntax == ModuleSyntax::Script
        {
            continue;
        }
        if graph.dependents(file).is_empty() {
            // Sem saber qual é o módulo principal, qualquer um sem importadores pode ser ele.
            if entry_points.known {
                issues.push(unused_module(file));
            }
            continue;
        }
        if module.syntax != ModuleSyntax::Esm || usage.uses_everything(file) {
            continue;
        }
        for export in &module.exports {
            // Uma reexportação sem uso aparece na declaração original.
            let ExportOrigin::Local(local) = &export.origin else { continue };
            if !local.is_decorated && !usage.uses(file, &export.name) {
                issues.push(unused_export(file, &export.name, export.location, local));
            }
        }
    }
    issues
}

fn unused_module(file: FileId) -> Issue {
    Issue::new(
        RuleId::UnusedModule,
        file,
        Location::FILE,
        "Nenhum módulo do projeto importa este arquivo e ele não parece ser um ponto de entrada.",
    )
    .suggest("Se ele é executado de outra forma, inclua-o em `project.entry_points`.")
    .confidence(Confidence::Suspect)
}

fn unused_export(file: FileId, name: &str, location: Location, local: &LocalExport) -> Issue {
    let (message, suggestion) = if local.is_used_locally {
        (
            format!("`{name}` é exportado, mas só é usado dentro do próprio módulo."),
            "Remova o `export` se o nome não faz parte de uma API pública.",
        )
    } else {
        (
            format!("`{name}` é exportado, mas nenhum módulo do projeto o usa."),
            "Remova a declaração se o nome não faz parte de uma API pública.",
        )
    };
    Issue::new(RuleId::UnusedExport, file, location, message)
        .suggest(suggestion)
        .confidence(Confidence::Suspect)
}

/// A declaração por trás de um nome importado, seguindo reexportações.
pub fn origin_of<'f>(
    facts: &'f [Option<ModuleFacts>],
    module: FileId,
    name: &str,
) -> Option<&'f LocalExport> {
    let mut pending = vec![(module, name)];
    let mut visited = FxHashSet::default();
    while let Some((module, name)) = pending.pop() {
        if !visited.insert((module, name)) {
            continue;
        }
        let Some(facts) = facts.get(module as usize)?.as_ref() else { continue };
        match facts.exports.iter().find(|export| *export.name == *name).map(|it| &it.origin) {
            Some(ExportOrigin::Local(local)) => return Some(local),
            Some(ExportOrigin::Named { dependency, name }) => {
                pending.extend(facts.dependencies[*dependency].target.map(|it| (it, &**name)));
            }
            Some(ExportOrigin::Namespace { .. }) => return None,
            None => pending.extend(
                facts
                    .star_exports
                    .iter()
                    .filter_map(|&dependency| facts.dependencies[dependency].target)
                    .map(|target| (target, name)),
            ),
        }
    }
    None
}

/// O que é usado de cada módulo.
struct Usage<'f> {
    names: Vec<FxHashSet<&'f str>>,
    everything: Vec<bool>,
}

enum Work<'f> {
    Name(FileId, &'f str),
    Everything(FileId),
}

impl<'f> Usage<'f> {
    fn compute(
        facts: &'f [Option<ModuleFacts>],
        entry_points: &EntryPoints,
        external_uses: &[FileId],
    ) -> Self {
        let mut usage = Self {
            names: vec![FxHashSet::default(); facts.len()],
            everything: vec![false; facts.len()],
        };
        let mut pending: Vec<Work<'f>> =
            external_uses.iter().copied().map(Work::Everything).collect();
        for (index, module) in facts.iter().enumerate() {
            let file = index as FileId;
            if entry_points.contains(file) {
                pending.push(Work::Everything(file));
            }
            for dependency in module.iter().flat_map(|module| &module.dependencies) {
                let Some(target) = dependency.target else { continue };
                match &dependency.names {
                    Names::All => pending.push(Work::Everything(target)),
                    Names::Only(names) => {
                        pending.extend(names.iter().map(|name| Work::Name(target, name)));
                    }
                }
            }
        }
        while let Some(work) = pending.pop() {
            match work {
                Work::Name(file, name) => usage.mark_name(facts, file, name, &mut pending),
                Work::Everything(file) => usage.mark_everything(facts, file, &mut pending),
            }
        }
        usage
    }

    fn uses(&self, file: FileId, name: &str) -> bool {
        self.uses_everything(file) || self.names[file as usize].contains(name)
    }

    fn uses_everything(&self, file: FileId) -> bool {
        self.everything[file as usize]
    }

    fn mark_name(
        &mut self,
        facts: &'f [Option<ModuleFacts>],
        file: FileId,
        name: &'f str,
        pending: &mut Vec<Work<'f>>,
    ) {
        if !self.names[file as usize].insert(name) {
            return;
        }
        let Some(module) = &facts[file as usize] else { return };
        let target = |dependency: usize| module.dependencies[dependency].target;
        match module.exports.iter().find(|export| *export.name == *name).map(|it| &it.origin) {
            Some(ExportOrigin::Local(_)) => {}
            Some(ExportOrigin::Named { dependency, name }) => {
                pending.extend(target(*dependency).map(|file| Work::Name(file, name)));
            }
            Some(ExportOrigin::Namespace { dependency }) => {
                pending.extend(target(*dependency).map(Work::Everything));
            }
            // `export *` não repassa o export padrão.
            None if name == "default" => {}
            None => pending.extend(
                module
                    .star_exports
                    .iter()
                    .filter_map(|&dependency| target(dependency))
                    .map(|file| Work::Name(file, name)),
            ),
        }
    }

    fn mark_everything(
        &mut self,
        facts: &'f [Option<ModuleFacts>],
        file: FileId,
        pending: &mut Vec<Work<'f>>,
    ) {
        if std::mem::replace(&mut self.everything[file as usize], true) {
            return;
        }
        let Some(module) = &facts[file as usize] else { return };
        let target = |dependency: usize| module.dependencies[dependency].target;
        for export in &module.exports {
            match &export.origin {
                ExportOrigin::Local(_) => {}
                ExportOrigin::Named { dependency, name } => {
                    pending.extend(target(*dependency).map(|file| Work::Name(file, name)));
                }
                ExportOrigin::Namespace { dependency } => {
                    pending.extend(target(*dependency).map(Work::Everything));
                }
            }
        }
        let stars = module.star_exports.iter().filter_map(|&dependency| target(dependency));
        pending.extend(stars.map(Work::Everything));
    }
}
