//! Um projeto de mil arquivos cujos totais são conhecidos de antemão.

mod common;
#[path = "support/generator.rs"]
mod generator;

use common::analyze;
use generator::{
    COGNITIVE, COPIED_LINES, COPY_EVERY, CYCLE_EVERY, CYCLOMATIC, FUNCTIONS, UNUSED_EVERY,
};
use rsonar::semantic::FunctionKind;

const MODULES: usize = 1_000;

#[test]
fn totals_match_what_was_generated() {
    let temp = tempfile::tempdir().unwrap();
    generator::generate(temp.path(), MODULES);
    let project = analyze(temp.path());
    let copies = MODULES / COPY_EVERY;

    assert_eq!(project.project.files.len(), MODULES + 1);
    assert!(project.analysis.files.iter().all(|file| file.parse_errors.is_empty()));

    // O bloco copiado tem duas funções a mais: ele mesmo (ciclomática 5, cognitiva 4) e o callback.
    let functions = || {
        let all = project.analysis.files.iter().flat_map(|file| &file.functions);
        all.filter(|function| function.kind != FunctionKind::Module)
    };
    let total = |value: Option<u32>| value.unwrap() as usize;
    assert_eq!(functions().count(), MODULES * FUNCTIONS + copies * 2);
    assert_eq!(
        functions().map(|it| total(it.cyclomatic)).sum::<usize>(),
        MODULES * CYCLOMATIC + copies * (5 + 1)
    );
    assert_eq!(
        functions().map(|it| total(it.cognitive)).sum::<usize>(),
        MODULES * COGNITIVE + copies * 4
    );

    for class in project.analysis.files.iter().flat_map(|file| &file.classes) {
        assert_eq!(class.cohesion.as_ref().unwrap().lcom4(), 1);
        // O próprio registro e, a partir do segundo módulo, o que tipa `remove`.
        assert!((1..=2).contains(&class.dependencies.as_ref().unwrap().len()), "{}", class.name);
    }

    let duplication = &project.analysis.duplication;
    assert_eq!(duplication.blocks.len(), 1, "só o bloco copiado de propósito");
    assert_eq!(duplication.blocks[0].occurrences.len(), copies);
    let duplicated: u32 = duplication.duplicated_lines.values().sum();
    assert_eq!(duplicated, copies as u32 * COPIED_LINES);

    assert_eq!(project.analysis.cycles.len(), MODULES / CYCLE_EVERY);
    assert!(project.analysis.cycles.iter().all(|group| group.modules.len() == 2));
    assert_eq!(project.issues("unused-import").len(), MODULES / UNUSED_EVERY);

    // Cada módulo depende do anterior e do que está na metade; o índice, do último.
    let graph = &project.analysis.graph;
    let last = project.project.find_relative("src/area19/module999.ts").unwrap();
    assert_eq!(graph.dependencies(last).len(), 2);
    assert_eq!(graph.dependents(last).len(), 1);
}

#[test]
fn the_result_does_not_depend_on_the_number_of_threads() {
    let temp = tempfile::tempdir().unwrap();
    generator::generate(temp.path(), 200);
    let summary = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        let project = pool.install(|| analyze(temp.path()));
        let issues: Vec<String> = project
            .analysis
            .issues
            .iter()
            .map(|rated| {
                let issue = &rated.issue;
                format!("{} {:?} {}", issue.file, issue.location, issue.message)
            })
            .collect();
        (issues, project.analysis.duplication.blocks, project.analysis.cycles)
    };
    let sequential = summary(1);
    assert!(sequential.0.len() > 100);
    assert_eq!(summary(2), sequential);
    assert_eq!(summary(8), sequential);
}
