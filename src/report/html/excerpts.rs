//! Trechos de código exibidos no relatório.
//!
//! O código-fonte é descartado logo depois da análise de cada arquivo. Só os arquivos que aparecem
//! no relatório são lidos de novo, uma vez cada.

use std::path::Path;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

/// Linhas mais longas do que isto, comuns em código gerado, são cortadas.
const MAX_LINE_CHARS: usize = 160;

#[derive(Debug, Clone, Copy)]
pub struct Excerpt<'a> {
    pub file: &'a str,
    /// Primeira e última linhas, a partir de 1.
    pub line: u32,
    pub end_line: u32,
}

/// O texto de cada trecho, na ordem pedida; `None` se o arquivo mudou ou sumiu nesse meio-tempo.
pub fn read_excerpts(root: &Path, excerpts: Vec<Excerpt<'_>>) -> Vec<Option<String>> {
    let mut by_file: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
    for (index, excerpt) in excerpts.iter().enumerate() {
        by_file.entry(excerpt.file).or_default().push(index);
    }
    let read: Vec<(usize, Option<String>)> = by_file
        .into_par_iter()
        .flat_map_iter(|(file, indexes)| {
            let source = std::fs::read_to_string(root.join(file)).unwrap_or_default();
            let lines: Vec<&str> = source.lines().collect();
            let excerpts = &excerpts;
            indexes
                .into_iter()
                .map(|index| (index, extract(&lines, excerpts[index])))
                .collect::<Vec<_>>()
        })
        .collect();

    let mut texts = vec![None; excerpts.len()];
    for (index, text) in read {
        texts[index] = text;
    }
    texts
}

fn extract(lines: &[&str], excerpt: Excerpt<'_>) -> Option<String> {
    let first = (excerpt.line as usize).checked_sub(1)?;
    let last = (excerpt.end_line as usize).min(lines.len());
    let lines = lines.get(first..last)?;
    // A indentação comum a todas as linhas só ocuparia espaço.
    let indentation = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()?;
    let text: Vec<String> = lines
        .iter()
        .map(|line| {
            let line = line.get(indentation..).unwrap_or("").trim_end();
            match line.char_indices().nth(MAX_LINE_CHARS) {
                Some((end, _)) => format!("{}…", &line[..end]),
                None => line.to_owned(),
            }
        })
        .collect();
    Some(text.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempProject;

    #[test]
    fn reads_lines_without_the_common_indentation() {
        let temp = TempProject::new(&[("a.js", "um\n    if (x) {\n\n      dois();\n    }\n")]);
        let excerpt = |line, end_line| Excerpt { file: "a.js", line, end_line };
        let missing = Excerpt { file: "nada.js", line: 1, end_line: 1 };
        assert_eq!(
            read_excerpts(temp.path(), vec![excerpt(2, 5), missing, excerpt(1, 1), excerpt(9, 9)]),
            [Some("if (x) {\n\n  dois();\n}".to_owned()), None, Some("um".to_owned()), None]
        );
    }

    #[test]
    fn long_lines_are_cut_at_a_character_boundary() {
        let line = "é".repeat(MAX_LINE_CHARS + 10);
        let text = extract(&[&line], Excerpt { file: "", line: 1, end_line: 1 }).unwrap();
        assert_eq!(text.chars().count(), MAX_LINE_CHARS + 1);
        assert!(text.ends_with('…'));
    }
}
