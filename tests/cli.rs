//! O executável, do jeito que um usuário ou um pipeline o chama.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

struct Workspace(TempDir);

impl Workspace {
    fn new(files: &[(&str, &str)]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        for (path, content) in files {
            let path = temp.path().join("project").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        Self(temp)
    }

    fn run(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rsonar"))
            .args(arguments)
            .current_dir(self.0.path())
            .output()
            .unwrap()
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.path().join(path)).unwrap()
    }

    /// Analisa com `--format json` e devolve o relatório.
    fn json(&self, arguments: &[&str]) -> Value {
        let base = ["analyze", "project", "--format", "json", "--output", "out"];
        self.run(&[&base, arguments].concat());
        serde_json::from_str(&self.read("out/rsonar-report.json")).unwrap()
    }

    fn exists(&self, path: &str) -> bool {
        self.0.path().join(path).exists()
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

const CLEAN: (&str, &str) = ("index.js", "export const add = (a, b) => a + b;\n");
/// Um erro (typeof inválido), um aviso (variável não usada) e uma informação (`==`).
const FLAWED: (&str, &str) = (
    "index.js",
    "export function f(a, b) {\n  const unused = 1;\n  if (typeof a === 'strnig') return 1;\n  return a == b;\n}\n",
);

#[test]
fn writes_html_by_default() {
    let workspace = Workspace::new(&[CLEAN]);
    let output = workspace.run(&["analyze", "project"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(workspace.exists("rsonar-report/rsonar-report.html"));
    assert!(!workspace.exists("rsonar-report/rsonar-report.json"));
    let text = stdout(&output);
    assert!(text.contains("Relatório: rsonar-report/rsonar-report.html"), "{text}");
    assert!(text.contains("Concluído em"), "{text}");
    assert!(stderr(&output).contains("Analisando 1 arquivo"));
}

#[test]
fn writes_the_requested_formats_in_the_requested_directory() {
    let workspace = Workspace::new(&[CLEAN]);
    let arguments = ["analyze", "./project", "--output", "./a/b", "--format", "html,json"];
    assert_eq!(workspace.run(&arguments).status.code(), Some(0));
    assert!(workspace.exists("a/b/rsonar-report.html"));
    assert!(workspace.exists("a/b/rsonar-report.json"));
}

#[test]
fn the_json_report_describes_the_ten_metrics() {
    let report = Workspace::new(&[FLAWED]).json(&[]);
    assert_eq!(report["schemaVersion"], 1);
    assert_eq!(report["tool"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(report["project"], "project");
    assert_eq!(report["analysis"]["metrics"].as_array().unwrap().len(), 10);
    let summary = report["summary"].as_object().unwrap();
    for metric in [
        "cyclomatic",
        "cognitive",
        "cbo",
        "lcom4",
        "duplication",
        "circularDependencies",
        "coupling",
        "nesting",
        "deadCode",
        "findings",
    ] {
        assert!(summary.contains_key(metric), "falta {metric}");
    }
    assert_eq!(report["files"][0]["functions"][0]["cyclomatic"], 2);

    let issue = &report["issues"][1];
    assert_eq!(issue["rule"], "invalid-typeof");
    assert_eq!(issue["severity"], "error");
    assert_eq!((&issue["line"], &issue["column"]), (&Value::from(3), &Value::from(7)));
    assert!(issue["message"].as_str().unwrap().contains("strnig"));
    assert!(issue["suggestion"].is_string());
}

#[test]
fn the_summary_measures_only_production_code() {
    let nested = "test('x', () => { if (a) { if (b) { if (c) { run(); } } } });\n";
    let workspace = Workspace::new(&[
        ("index.js", "import { a } from './a';\nexport const run = () => a;\n"),
        ("a.js", "export const a = 1;\n"),
        ("a.test.js", &format!("import {{ a }} from './a';\nimport {{ run }} from '.';\n{nested}")),
    ]);
    let summary = &workspace.json(&[])["summary"];
    assert_eq!((&summary["files"], &summary["testFiles"]), (&Value::from(3), &Value::from(1)));
    assert_eq!(summary["cyclomatic"]["max"], 1);
    assert_eq!(summary["nesting"]["max"], 0);

    let coupling = &summary["coupling"];
    assert_eq!((&coupling["modules"], &coupling["dependencies"]), (&2.into(), &1.into()));
    assert_eq!(coupling["average"], 0.5);
    assert_eq!(coupling["maxEfferent"]["file"], "index.js");
    // Os testes também dependem dos módulos que importam.
    assert_eq!(coupling["maxAfferent"], serde_json::json!({ "file": "a.js", "value": 2 }));

    let only_tests = Workspace::new(&[("a.test.js", nested)]);
    assert_eq!(only_tests.json(&[])["summary"]["nesting"]["max"], 3);
}

#[test]
fn the_report_does_not_reveal_absolute_paths() {
    let workspace = Workspace::new(&[FLAWED]);
    workspace.run(&["analyze", "project", "--format", "html,json"]);
    let root = workspace.0.path().file_name().unwrap().to_str().unwrap();
    assert!(!workspace.read("rsonar-report/rsonar-report.json").contains(root));
    assert!(!workspace.read("rsonar-report/rsonar-report.html").contains(root));
}

#[test]
fn only_the_selected_metrics_are_computed() {
    let report = Workspace::new(&[FLAWED]).json(&["--metrics", "complexity,duplication"]);
    let summary = report["summary"].as_object().unwrap();
    assert!(summary.contains_key("cyclomatic") && summary.contains_key("cognitive"));
    assert!(summary.contains_key("duplication"));
    for metric in ["cbo", "lcom4", "nesting", "deadCode", "findings", "coupling"] {
        assert!(!summary.contains_key(metric), "{metric} não foi pedida");
    }
    assert_eq!(report["issues"].as_array().unwrap().len(), 0);
    assert!(report["files"][0]["functions"][0].get("nesting").is_none());
}

#[test]
fn each_metric_runs_alone() {
    let workspace = Workspace::new(&[FLAWED]);
    for (metric, key) in [
        ("cyclomatic", "cyclomatic"),
        ("cognitive", "cognitive"),
        ("cbo", "cbo"),
        ("lcom", "lcom4"),
        ("duplication", "duplication"),
        ("circular-dependencies", "circularDependencies"),
        ("coupling", "coupling"),
        ("nesting", "nesting"),
        ("dead-code", "deadCode"),
        ("findings", "findings"),
    ] {
        let report = workspace.json(&["--metrics", metric]);
        assert_eq!(report["analysis"]["metrics"], Value::from(vec![metric]));
        assert!(report["summary"].get(key).is_some(), "{metric}");
    }
}

#[test]
fn issues_below_the_minimum_severity_are_left_out() {
    let workspace = Workspace::new(&[FLAWED]);
    let severities = |arguments: &[&str]| -> Vec<String> {
        let report = workspace.json(arguments);
        let issues = report["issues"].as_array().unwrap();
        issues.iter().map(|issue| issue["severity"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(severities(&[]), ["warning", "error", "info"]);
    assert_eq!(severities(&["--min-severity", "warning"]), ["warning", "error"]);
    assert_eq!(severities(&["--min-severity", "error"]), ["error"]);
}

#[test]
fn exit_codes_follow_fail_on() {
    let code = |files: &[(&str, &str)], arguments: &[&str]| {
        let workspace = Workspace::new(files);
        workspace.run(&[&["analyze", "project"], arguments].concat()).status.code().unwrap()
    };
    assert_eq!(code(&[CLEAN], &[]), 0);
    assert_eq!(code(&[CLEAN], &["--fail-on", "info"]), 0);
    assert_eq!(code(&[FLAWED], &[]), 1);
    assert_eq!(code(&[FLAWED], &["--fail-on", "never"]), 0);

    let warning = ("index.js", "export function f() { const unused = 1; }\n");
    assert_eq!(code(&[warning], &[]), 0);
    assert_eq!(code(&[warning], &["--fail-on", "warning"]), 1);

    let broken = ("index.js", "const = ;\n");
    assert_eq!(code(&[broken], &[]), 1, "uma análise parcial não pode passar despercebida");
    assert_eq!(code(&[broken], &["--fail-on", "never"]), 0);
}

#[test]
fn invalid_usage_ends_with_code_2() {
    let workspace = Workspace::new(&[CLEAN]);
    for arguments in [
        &["analyze", "nada"][..],
        &["analyze", "project/index.js"],
        &["analyze", "project", "--metrics", "beleza"],
        &["analyze", "project", "--min-severity", "fatal"],
        &["analyze"],
        &[],
    ] {
        let output = workspace.run(arguments);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        assert!(!stderr(&output).is_empty(), "{arguments:?}");
    }

    let empty = Workspace::new(&[("leia-me.txt", "")]);
    let output = empty.run(&["analyze", "project"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("nenhum arquivo"), "{}", stderr(&output));
}

#[test]
fn parse_errors_are_shown_with_their_position() {
    let workspace = Workspace::new(&[CLEAN, ("src/broken.ts", "let a = 1;\nlet b = ;\n")]);
    let output = workspace.run(&["analyze", "project", "--format", "json"]);
    assert!(stderr(&output).contains("src/broken.ts:2:9: "), "{}", stderr(&output));
    let report: Value =
        serde_json::from_str(&workspace.read("rsonar-report/rsonar-report.json")).unwrap();
    assert_eq!(report["summary"]["filesWithParseErrors"], 1);
    assert_eq!(report["parseErrors"][0]["file"], "src/broken.ts");
}

#[test]
fn the_project_configuration_is_applied() {
    let configuration = "
        [project]
        name = \"Loja\"
        [files]
        ignore_files = [\"*.gen.js\"]
        [limits]
        cyclomatic = 1
        [severity]
        invalid-typeof = \"off\"
        loose-equality = \"error\"
    ";
    let workspace =
        Workspace::new(&[FLAWED, ("code.gen.js", "eval(x);"), (".rsonar.toml", configuration)]);
    let report = workspace.json(&[]);
    assert_eq!(report["project"], "Loja");
    assert_eq!(report["files"].as_array().unwrap().len(), 1);
    let issues: Vec<(&str, &str)> = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| (issue["rule"].as_str().unwrap(), issue["severity"].as_str().unwrap()))
        .collect();
    assert_eq!(
        issues,
        [
            ("high-cyclomatic-complexity", "warning"),
            ("unused-variable", "warning"),
            ("loose-equality", "error")
        ]
    );
}

#[test]
fn a_mistake_in_the_configuration_is_reported() {
    let workspace = Workspace::new(&[CLEAN, (".rsonar.toml", "[limits]\nnestting = 3\n")]);
    let output = workspace.run(&["analyze", "project"]);
    assert_eq!(output.status.code(), Some(2));
    let message = stderr(&output);
    assert!(message.contains(".rsonar.toml") && message.contains("nestting"), "{message}");
    assert!(!workspace.exists("rsonar-report"));
}

#[test]
fn shows_version_and_help() {
    let workspace = Workspace::new(&[]);
    std::fs::create_dir_all(workspace.0.path()).unwrap();
    let version = workspace.run(&["--version"]);
    assert_eq!(version.status.code(), Some(0));
    assert_eq!(stdout(&version).trim(), format!("rsonar {}", env!("CARGO_PKG_VERSION")));

    let help = stdout(&workspace.run(&["--help"]));
    assert!(help.contains("Uso: rsonar <COMANDO>") && help.contains("analyze"), "{help}");
    let help = stdout(&workspace.run(&["analyze", "--help"]));
    for option in ["--output", "--format", "--metrics", "--min-severity", "--fail-on"] {
        assert!(help.contains(option), "falta {option} na ajuda");
    }
}

/// O JSON embutido na página.
fn embedded_data(html: &str) -> Value {
    let (_, rest) = html.split_once("<script id=\"data\" type=\"application/json\">").unwrap();
    let (data, _) = rest.split_once("</script>").unwrap();
    serde_json::from_str(data).unwrap()
}

#[test]
fn the_html_report_is_self_contained() {
    let workspace = Workspace::new(&[FLAWED]);
    workspace.run(&["analyze", "project", "--format", "html,json"]);
    let html = workspace.read("rsonar-report/rsonar-report.html");
    assert!(html.contains("default-src 'none'"), "a política proíbe recursos externos");
    for external in ["http://", "https://", "src=\"//", "<link", "@import", "<img", "<iframe"] {
        assert!(!html.contains(external), "a página referencia {external}");
    }
    let json: Value =
        serde_json::from_str(&workspace.read("rsonar-report/rsonar-report.json")).unwrap();
    let embedded = embedded_data(&html);
    assert_eq!(embedded["issues"], json["issues"]);
    assert_eq!(embedded["summary"], json["summary"]);
    assert_eq!(embedded["issueCode"][1], "if (typeof a === 'strnig') return 1;");
}

#[test]
fn code_shown_in_the_html_cannot_escape_from_the_data() {
    let hostile = "export function f(a) {\n  if (a === a) return \"</script><script>alert(1)</script>\";\n}\n";
    let workspace = Workspace::new(&[
        ("index.js", hostile),
        ("package.json", "{ \"name\": \"</title><script>alert(2)</script>\" }"),
    ]);
    workspace.run(&["analyze", "project"]);
    let html = workspace.read("rsonar-report/rsonar-report.html");
    assert!(!html.contains("<script>alert("));
    let code = &embedded_data(&html)["issueCode"][0];
    assert!(code.as_str().unwrap().contains("</script><script>alert(1)"), "o texto é preservado");
}

#[test]
fn analyzing_does_not_touch_the_project() {
    let workspace = Workspace::new(&[FLAWED]);
    workspace.run(&["analyze", "project"]);
    let entries: Vec<_> = std::fs::read_dir(workspace.0.path().join("project"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, ["index.js"]);
    assert!(Path::new(&workspace.0.path().join("rsonar-report")).is_dir());
}
