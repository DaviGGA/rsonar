//! Conversão de offsets em bytes para linha e coluna.

use oxc::span::Span;
use serde::Serialize;

/// Trecho de um arquivo. Linhas e colunas começam em 1; colunas contam unidades UTF-16, como fazem
/// o VS Code, o TypeScript e o ESLint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Location {
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
}

impl Location {
    /// O arquivo inteiro, para ocorrências que não pertencem a um trecho específico.
    pub const FILE: Location = Location { line: 1, column: 1, end_line: 1, end_column: 1 };
}

/// Início de cada linha de um arquivo.
#[derive(Debug, Clone)]
pub struct LineIndex {
    starts: Vec<u32>,
}

impl LineIndex {
    pub fn new(source: &str) -> Self {
        let mut starts = Vec::with_capacity(source.len() / 32 + 1);
        starts.push(0);
        starts.extend(memchr::memchr_iter(b'\n', source.as_bytes()).map(|at| at as u32 + 1));
        Self { starts }
    }

    /// Linhas físicas. Uma quebra no fim do arquivo não abre uma linha nova.
    pub fn line_count(&self, source: &str) -> u32 {
        let lines = self.starts.len() as u32;
        if source.is_empty() || source.ends_with('\n') { lines - 1 } else { lines }
    }

    /// Linha (a partir de 1) que contém o offset.
    pub fn line(&self, offset: u32) -> u32 {
        self.starts.partition_point(|&start| start <= offset) as u32
    }

    /// Como [`LineIndex::line`], avançando a partir de uma linha anterior já conhecida.
    pub fn line_from(&self, line: u32, offset: u32) -> u32 {
        let ahead = self.starts[line as usize..].iter().take_while(|&&start| start <= offset);
        line + ahead.count() as u32
    }

    pub fn location(&self, source: &str, span: Span) -> Location {
        let (line, column) = self.position(source, span.start);
        let (end_line, end_column) = self.position(source, span.end);
        Location { line, column, end_line, end_column }
    }

    fn position(&self, source: &str, offset: u32) -> (u32, u32) {
        let line = self.line(offset);
        let start = self.starts[line as usize - 1] as usize;
        let prefix = &source[start..offset as usize];
        let column = if prefix.is_ascii() {
            prefix.len()
        } else {
            prefix.chars().map(char::len_utf16).sum()
        };
        (line, column as u32 + 1)
    }

    /// Linhas que contêm código, ou seja, algo além de espaços e comentários.
    ///
    /// `comments` precisa estar em ordem e sem sobreposição, como o parser os entrega.
    pub fn code_lines(&self, source: &str, comments: impl Iterator<Item = Span>) -> u32 {
        let bytes = source.as_bytes();
        let mut comments = comments.peekable();
        let mut count = 0;
        // Fim do último comentário visto: tudo antes disso já foi descartado.
        let mut skip_until = 0;

        for (index, &start) in self.starts.iter().enumerate() {
            let end = self.starts.get(index + 1).map_or(bytes.len(), |&next| next as usize);
            let mut at = (start as usize).max(skip_until);
            while at < end {
                if bytes[at].is_ascii_whitespace() {
                    at += 1;
                    continue;
                }
                while comments.next_if(|comment| (comment.end as usize) <= at).is_some() {}
                match comments.peek() {
                    Some(comment) if comment.start as usize <= at => {
                        skip_until = comment.end as usize;
                        at = skip_until;
                    }
                    _ => {
                        count += 1;
                        break;
                    }
                }
            }
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_offsets_to_lines_and_columns() {
        let source = "a\nbc\n\nd";
        let index = LineIndex::new(source);
        assert_eq!(index.line(0), 1);
        assert_eq!(index.line(1), 1, "a quebra pertence à linha que ela termina");
        assert_eq!(index.line(2), 2);
        assert_eq!(index.line(5), 3);
        assert_eq!(index.line(6), 4);
        assert_eq!(
            index.location(source, Span::new(3, 6)),
            Location { line: 2, column: 2, end_line: 4, end_column: 1 }
        );
    }

    #[test]
    fn columns_count_utf16_units() {
        // "é" ocupa 2 bytes e 1 unidade; "😀" ocupa 4 bytes e 2 unidades.
        let source = "é😀x";
        let index = LineIndex::new(source);
        assert_eq!(index.location(source, Span::new(6, 7)).column, 4);
    }

    #[test]
    fn counts_physical_lines() {
        let count = |source: &str| LineIndex::new(source).line_count(source);
        assert_eq!(count(""), 0);
        assert_eq!(count("a"), 1);
        assert_eq!(count("a\n"), 1);
        assert_eq!(count("a\nb"), 2);
        assert_eq!(count("a\r\nb\r\n"), 2);
    }

    #[test]
    fn code_lines_ignore_blank_lines_and_comments() {
        let source =
            "// topo\n\nlet a; // fim\n/* bloco\n   continua */ let b;\n/* só */ /* isto */\n";
        let comments = ["// topo", "// fim", "/* bloco\n   continua */", "/* só */", "/* isto */"]
            .map(|text| {
                let start = source.find(text).unwrap() as u32;
                Span::sized(start, text.len() as u32)
            });
        let index = LineIndex::new(source);
        assert_eq!(index.line_count(source), 6);
        assert_eq!(index.code_lines(source, comments.into_iter()), 2);
    }
}
