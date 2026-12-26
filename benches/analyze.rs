//! Tempo de análise em projetos de tamanhos diferentes.
//!
//! ```text
//! cargo bench                                    # projetos sintéticos
//! RSONAR_PROJECTS=~/app:~/outro cargo bench      # e também projetos reais
//! ```
//!
//! Cada projeto é analisado várias vezes e a tabela mostra a mediana. As etapas são medidas dentro de
//! um processo, do disco ao relatório HTML em memória. O comando é o executável inteiro, do início do
//! processo ao relatório gravado. A primeira execução é descartada: ela mede o cache de disco, não o
//! rsonar.

#[path = "../tests/support/generator.rs"]
mod generator;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use rsonar::analysis::{self, Options};
use rsonar::config::Config;
use rsonar::project::Project;
use rsonar::report::{Report, RunInfo, html};

const SIZES: [usize; 3] = [100, 1_000, 10_000];

#[derive(Clone, Copy)]
struct Sample {
    discovery: Duration,
    files: Duration,
    project: Duration,
    report: Duration,
}

impl Sample {
    fn total(&self) -> Duration {
        self.discovery + self.files + self.project + self.report
    }
}

fn main() {
    rayon::ThreadPoolBuilder::new().stack_size(64 << 20).build_global().unwrap();
    println!("{} threads\n", rayon::current_num_threads());
    println!(
        "| Projeto | Arquivos | Linhas | Descoberta | Por arquivo | Entre arquivos | Relatório | Comando |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|");

    for modules in SIZES {
        let temp = tempfile::tempdir().unwrap();
        generator::generate(temp.path(), modules);
        measure(&format!("sintético, {modules} módulos"), temp.path());
    }
    let projects = std::env::var("RSONAR_PROJECTS").unwrap_or_default();
    for path in projects.split(':').filter(|path| !path.is_empty()).map(PathBuf::from) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        measure(&name, &path);
    }
}

fn measure(name: &str, root: &Path) {
    let (first, files, lines) = run(root);
    // Projetos pequenos variam mais, então são medidos mais vezes.
    let runs = (3_000 / (first.total().as_millis() + 1)).clamp(5, 40) as usize;
    let mut samples: Vec<Sample> = (0..runs).map(|_| run(root).0).collect();
    samples.sort_by_key(Sample::total);
    let median = samples[runs / 2];

    let output = tempfile::tempdir().unwrap();
    let mut commands: Vec<Duration> = (0..runs).map(|_| command(root, output.path())).collect();
    commands.sort_unstable();

    let ms = |duration: Duration| format!("{:.1} ms", duration.as_secs_f64() * 1000.0);
    println!(
        "| {name} | {files} | {lines} | {} | {} | {} | {} | **{}** |",
        ms(median.discovery),
        ms(median.files),
        ms(median.project),
        ms(median.report),
        ms(commands[runs / 2])
    );
}

fn run(root: &Path) -> (Sample, usize, u32) {
    let started = Instant::now();
    let config = Config::load(root).unwrap();
    let project = Project::discover(root, &config).unwrap();
    let discovery = started.elapsed();
    let analysis = analysis::run(&project, &config, Options::default(), &()).unwrap();

    let reporting = Instant::now();
    let run = RunInfo { started_at: SystemTime::now(), total: started.elapsed(), discovery };
    let report = Report::new(&project, &analysis, &config.limits, run);
    std::hint::black_box(html::render(&report, &project.root));
    let sample = Sample {
        discovery,
        files: analysis.timings.files,
        project: analysis.timings.project,
        report: reporting.elapsed(),
    };
    let lines = analysis.files.iter().map(|file| file.lines).sum();
    (sample, project.files.len(), lines)
}

fn command(root: &Path, output: &Path) -> Duration {
    let started = Instant::now();
    let status = Command::new(env!("CARGO_BIN_EXE_rsonar"))
        .args(["analyze", "--fail-on", "never", "--output"])
        .args([output, root])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    let elapsed = started.elapsed();
    assert!(status.success(), "{}: {status}", root.display());
    elapsed
}
