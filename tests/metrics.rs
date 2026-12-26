//! As dez métricas em projetos pequenos, com valores esperados calculados à mão.
//!
//! Os cálculos estão anotados nos próprios arquivos de `tests/fixtures`.

mod common;

use common::{analyze, fixture, sample};
use rsonar::diagnostics::{Confidence, Severity};

#[test]
fn low_complexity() {
    let project = fixture("low-complexity");
    assert_eq!(project.complexity("fullName"), (1, 0, 0));
    assert_eq!(project.complexity("initials"), (1, 0, 1));
    assert_eq!(project.complexity("callback de map"), (1, 0, 0));
    assert_eq!(project.complexity("greeting"), (2, 1, 0));
    assert!(project.analysis.issues.is_empty(), "código simples não gera ocorrências");
}

#[test]
fn high_complexity() {
    let project = fixture("high-complexity");
    assert_eq!(project.complexity("route"), (13, 19, 3));
    assert_eq!(project.complexity("noop"), (1, 0, 0));
    assert_eq!(project.issues("high-cyclomatic-complexity"), ["src/index.js:5"]);
    assert_eq!(project.issues("high-cognitive-complexity"), ["src/index.js:5"]);
}

#[test]
fn excessive_nesting() {
    let project = fixture("nesting");
    assert_eq!(project.function("pyramid").nesting.unwrap().depth, 6);
    assert_eq!(project.function("flat").nesting.unwrap().depth, 2);
    assert_eq!(project.function("drain").nesting.unwrap().depth, 2);
    // A ocorrência aponta para o ponto mais fundo, não para o início da função.
    assert_eq!(project.issues("deep-nesting"), ["src/index.js:9"]);
}

#[test]
fn circular_dependencies() {
    let project = fixture("cycles");
    let groups: Vec<(Vec<&str>, usize, bool)> = project
        .analysis
        .cycles
        .iter()
        .map(|group| {
            let modules = group.modules.iter().map(|&module| project.path(module)).collect();
            (modules, group.cycles[0].len(), group.is_type_only)
        })
        .collect();
    assert_eq!(
        groups,
        [
            (vec!["src/direct/a.ts", "src/direct/b.ts"], 2, false),
            // d.ts só reexporta, e isso também é uma dependência.
            (vec!["src/indirect/c.ts", "src/indirect/d.ts", "src/indirect/e.ts"], 3, false),
            (vec!["src/types/order.ts", "src/types/user.ts"], 2, true),
        ]
    );
    // O import() de router.ts é sob demanda, então page.ts e router.ts não formam um ciclo.
    assert_eq!(project.issues("circular-dependency"), ["src/direct/a.ts:1", "src/indirect/c.ts:1"]);
    assert_eq!(project.issues("type-only-cycle"), ["src/types/order.ts:2"]);
}

#[test]
fn afferent_and_efferent_coupling() {
    let project = fixture("cycles");
    let coupling = |path: &str| {
        let file = project.project.find_relative(path).unwrap();
        let graph = &project.analysis.graph;
        (graph.dependents(file).len(), graph.dependencies(file).len())
    };
    assert_eq!(coupling("src/index.ts"), (0, 4));
    assert_eq!(coupling("src/direct/a.ts"), (2, 1), "index.ts e b.ts dependem de a.ts");
    assert_eq!(coupling("src/lazy/page.ts"), (2, 1), "a importação sob demanda também acopla");
    assert_eq!(coupling("src/types/user.ts"), (2, 1), "e a de tipos também");
}

#[test]
fn duplicated_code() {
    let project = fixture("duplication");
    let duplication = &project.analysis.duplication;
    assert_eq!(duplication.blocks.len(), 1);
    let places: Vec<_> = duplication.blocks[0]
        .occurrences
        .iter()
        .map(|it| (project.path(it.file), it.start_line, it.end_line))
        .collect();
    // O corpo inteiro. As assinaturas citam tipos diferentes, então ficam de fora, e com elas a
    // chave que fecha cada função.
    assert_eq!(places, [("src/invoices.ts", 4, 14), ("src/receipts.ts", 5, 17)]);
    let lines: u32 = duplication.duplicated_lines.values().sum();
    assert_eq!(lines, 11 + 13);
    assert_eq!(project.issues("duplicated-code"), ["src/invoices.ts:4"]);
}

#[test]
fn cohesion_and_class_coupling() {
    let project = fixture("cohesion");

    let account = project.class("Account");
    assert_eq!(account.cohesion.as_ref().unwrap().lcom4(), 1);
    assert_eq!(account.dependencies.as_deref().unwrap(), ["Logger", "Money"]);

    let utilities = project.class("Utilities");
    assert_eq!(
        utilities.cohesion.as_ref().unwrap().groups,
        [vec!["hit", "hits"], vec!["add", "names"], vec!["slug"]]
    );
    assert!(utilities.dependencies.as_ref().unwrap().is_empty());

    assert!(project.class("Money").cohesion.is_none(), "sem métodos, LCOM4 não se aplica");
    assert_eq!(project.issues("low-cohesion"), ["src/utilities.ts:3"]);
}

#[test]
fn dead_code() {
    let project = fixture("dead-code");
    assert_eq!(project.issues("unused-import"), ["src/index.ts:1"]);
    assert_eq!(project.issues("unused-variable"), ["src/index.ts:5"]);
    assert_eq!(project.issues("unused-function"), ["src/index.ts:7"]);
    assert_eq!(project.issues("unused-class"), ["src/index.ts:11"]);
    assert_eq!(project.issues("unreachable-code"), ["src/index.ts:18"]);
    assert_eq!(
        project.issues("unused-export"),
        ["src/deep.ts:2", "src/library.ts:3", "src/library.ts:4", "src/tools.ts:2"]
    );
    assert_eq!(project.issues("unused-module"), ["src/island.ts:1"]);

    // O que depende de quem está fora do projeto é suspeita, e nunca passa de informação.
    for rated in &project.analysis.issues {
        let depends_on_others = ["unused-export", "unused-module"].contains(&rated.issue.rule.id());
        assert_eq!(rated.issue.confidence == Confidence::Suspect, depends_on_others);
        assert_eq!(rated.severity == Severity::Info, depends_on_others);
    }
}

#[test]
fn every_language_and_module_system() {
    let project = fixture("languages");
    let (files, errors): (Vec<_>, Vec<_>) = project
        .project
        .files
        .iter()
        .zip(&project.analysis.files)
        .map(|(file, analysis)| (file.relative.as_str(), analysis.parse_errors.len()))
        .partition(|(_, errors)| *errors == 0);
    assert_eq!(
        files.iter().map(|(path, _)| *path).collect::<Vec<_>>(),
        [
            "src/common.cjs",
            "src/component.jsx",
            "src/component.tsx",
            "src/module.mjs",
            "src/plain.js",
            "src/typed.ts"
        ]
    );
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].0, "src/broken.ts");

    assert_eq!(project.function("plain").cyclomatic, Some(2));
    assert_eq!(project.function("Component").cyclomatic, Some(2));
    assert_eq!(project.function("Typed").cyclomatic, Some(2));
    assert_eq!(project.function("typed").cyclomatic, Some(2));
}

#[test]
fn unreadable_files_do_not_stop_the_analysis() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("ok.js"), "export const f = a => a ? 1 : 2;").unwrap();
    std::fs::write(temp.path().join("binary.js"), [0x66, 0xff, 0xfe, 0x00]).unwrap();
    std::fs::write(temp.path().join("empty.js"), "").unwrap();
    std::fs::write(temp.path().join("bom.js"), "\u{feff}export const g = 1;").unwrap();
    let project = analyze(temp.path());
    assert_eq!(project.function("f").cyclomatic, Some(2));
    let errors: Vec<_> = project
        .analysis
        .files
        .iter()
        .enumerate()
        .filter(|(_, file)| !file.parse_errors.is_empty())
        .map(|(id, file)| (project.path(id as u32), file.parse_errors[0].message.as_str()))
        .collect();
    assert_eq!(errors, [("binary.js", "O arquivo não é texto UTF-8 válido.")]);
}

#[test]
fn deeply_nested_expressions_are_handled() {
    // Código gerado encadeia milhares de operações, e a AST delas é tão funda quanto longa.
    let temp = tempfile::tempdir().unwrap();
    let sum = vec!["a"; 3_000].join(" + ");
    std::fs::write(temp.path().join("sum.js"), format!("export const f = a => {sum};")).unwrap();
    let pool = rayon::ThreadPoolBuilder::new().stack_size(64 << 20).build().unwrap();
    let project = pool.install(|| analyze(temp.path()));
    assert_eq!(project.function("f").cyclomatic, Some(1));
}

#[test]
fn promises_are_followed_across_modules() {
    let project = sample(&[
        (
            "api.ts",
            "export async function save() { await fetch('/x'); }
             export async function safe() { try { await fetch('/x'); } catch (e) { console.log(e); } }
             export function sync() {}",
        ),
        ("barrel.ts", "export * from './api';\nexport { save as store } from './api';\n"),
        (
            "index.ts",
            "import { save, safe, sync, store } from './barrel';\nsave();\nsafe();\nsync();\nstore();\nawait save();\nif (safe()) sync();\n",
        ),
    ]);
    assert_eq!(project.issues("floating-promise"), ["index.ts:2", "index.ts:5"]);
    assert_eq!(project.issues("promise-in-condition"), ["index.ts:7"]);
}

#[test]
fn modules_loaded_dynamically_are_in_use() {
    let project = sample(&[
        ("package.json", "{ \"main\": \"index.js\" }"),
        ("index.js", "require('./models'); require('./bot');"),
        // O modelo que o `sequelize init` gera.
        (
            "models/index.js",
            "const fs = require('fs');
             const path = require('path');
             fs.readdirSync(__dirname).filter(file => file !== 'index.js').forEach(file => {
                 const model = require(path.join(__dirname, file))(sequelize);
                 db[model.name] = model;
             });",
        ),
        ("models/user.js", "module.exports = () => 1;"),
        // Um carregador de comandos em subdiretórios.
        (
            "bot.js",
            "const fs = require('fs');
             const path = require('path');
             const root = path.join(__dirname, 'commands');
             for (const folder of fs.readdirSync(root)) {
                 const dir = path.join(root, folder);
                 for (const file of fs.readdirSync(dir)) {
                     const filePath = path.join(dir, file);
                     require(filePath).run();
                 }
             }
             fork(path.join(__dirname, 'worker', 'main.js'));",
        ),
        ("commands/util/ping.js", "exports.run = () => {};"),
        ("commands/util/lib/old.js", "exports.run = () => {};"),
        ("worker/main.js", "exports.run = () => {};"),
    ]);
    assert_eq!(project.issues("unused-module"), ["commands/util/lib/old.js:1"]);

    // Carregar é depender; mencionar o caminho, não.
    let dependencies = |path: &str| -> Vec<&str> {
        let file = project.project.find_relative(path).unwrap();
        let graph = &project.analysis.graph;
        graph.dependencies(file).into_iter().map(|it| project.path(it)).collect()
    };
    assert_eq!(dependencies("models/index.js"), ["models/user.js"]);
    assert_eq!(dependencies("bot.js"), ["commands/util/ping.js"]);
}
