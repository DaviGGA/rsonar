//! Andamento da análise na saída de erro.
//!
//! Em um terminal, uma única linha é reescrita. Fora dele, como em um log de CI, cada etapa ocupa
//! uma linha e a contagem de arquivos é omitida.

use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use crate::analysis::Progress;

/// Intervalo mínimo entre atualizações, para que o terminal não atrase a análise.
const REFRESH_MS: u64 = 50;

pub struct Reporter {
    total: usize,
    done: AtomicUsize,
    started: Instant,
    last_refresh: AtomicU64,
    is_terminal: bool,
}

impl Reporter {
    pub fn start(total: usize) -> Self {
        let reporter = Self {
            total,
            done: AtomicUsize::new(0),
            started: Instant::now(),
            last_refresh: AtomicU64::new(0),
            is_terminal: io::stderr().is_terminal(),
        };
        let files = if total == 1 { "arquivo" } else { "arquivos" };
        reporter.show(&format!("Analisando {total} {files}..."));
        reporter
    }

    /// Apaga a linha de andamento.
    pub fn finish(self) {
        if self.is_terminal {
            let _ = write!(io::stderr(), "\r\x1b[K");
        }
    }

    fn show(&self, text: &str) {
        let mut output = io::stderr().lock();
        let _ = if self.is_terminal {
            write!(output, "\r\x1b[K{text}").and_then(|()| output.flush())
        } else {
            writeln!(output, "{text}")
        };
    }
}

impl Progress for Reporter {
    fn file_done(&self) {
        let done = self.done.fetch_add(1, Ordering::Relaxed) + 1;
        if !self.is_terminal {
            return;
        }
        let now = self.started.elapsed().as_millis() as u64;
        let last = self.last_refresh.load(Ordering::Relaxed);
        // Só uma thread vence a troca e escreve; as outras seguem trabalhando.
        if now >= last + REFRESH_MS
            && self
                .last_refresh
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let percent = done * 100 / self.total;
            self.show(&format!("Analisando arquivos: {done} de {} ({percent}%)", self.total));
        }
    }

    fn project_stage(&self) {
        self.show("Cruzando dependências, duplicação e exportações...");
    }
}
