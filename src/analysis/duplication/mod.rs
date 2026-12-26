//! Métrica 4.5: código duplicado.
//!
//! Um bloco duplicado é uma **repetição maximal** de tokens normalizados: uma sequência que aparece
//! em dois ou mais lugares e que não pode ser estendida, para nenhum dos lados, sem que alguma
//! ocorrência fique diferente das outras. A repetição é então recortada em fronteiras sintáticas,
//! para que o bloco seja algo que se possa extrair, e só é relatada se ainda tiver `min_tokens`
//! tokens e `min_lines` linhas.
//!
//! O algoritmo é exato. Todas as janelas de `min_tokens` tokens são agrupadas por hash; cada grupo
//! que não pode crescer para a esquerda é estendido para a direita e, onde as ocorrências divergem,
//! dividido em subgrupos que continuam iguais entre si.
//!
//! Trechos repetitivos por natureza, como tabelas de dados, não são relatados: um bloco precisa ter
//! pelo menos metade de `min_tokens` em conteúdo que não seja repetição de si mesmo.

pub mod tokens;

use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

pub use tokens::{TokenStream, normalize};

use self::tokens::SEPARATOR;
use crate::config::DuplicationConfig;
use crate::diagnostics::FileId;
use oxc::parser::Kind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub tokens: u32,
    /// Linhas da maior ocorrência.
    pub lines: u32,
    /// Em ordem de arquivo e linha.
    pub occurrences: Vec<Occurrence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Occurrence {
    pub file: FileId,
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Debug, Default)]
pub struct Duplication {
    /// Do maior impacto para o menor.
    pub blocks: Vec<Block>,
    /// Linhas de cada arquivo cobertas por algum bloco, sem contar nenhuma duas vezes.
    pub duplicated_lines: FxHashMap<FileId, u32>,
    /// Arquivos que participaram da comparação, inclusive os sem duplicação.
    pub compared_files: FxHashSet<FileId>,
}

pub fn detect(files: &[(FileId, &TokenStream)], config: &DuplicationConfig) -> Duplication {
    let corpus = Corpus::new(files, config);
    let repeats: Vec<Repeat> =
        corpus.maximal_repeats().par_iter().flat_map_iter(|repeat| corpus.trim(repeat)).collect();

    let mut blocks: Vec<Block> =
        remove_contained(repeats).iter().filter_map(|repeat| corpus.block(repeat)).collect();
    blocks.sort_by(|a, b| {
        let impact = |block: &Block| block.tokens as usize * (block.occurrences.len() - 1);
        impact(b).cmp(&impact(a)).then_with(|| a.occurrences.cmp(&b.occurrences))
    });
    let duplicated_lines = count_lines(&blocks);
    let compared_files = files.iter().map(|(file, _)| *file).collect();
    Duplication { blocks, duplicated_lines, compared_files }
}

/// Uma janela de `min_tokens` tokens. A ordem agrupa hashes iguais e, no grupo, as posições.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Window {
    hash: u64,
    start: u32,
}

/// Reconhece hashes vistos mais de uma vez: nunca erra os repetidos e deixa passar poucos únicos.
///
/// Quase toda janela de um projeto é única. Descartá-las aqui, com dois bits para cada uma, evita
/// guardar e ordenar 16 bytes por token.
struct RepeatFilter {
    seen: Vec<AtomicU64>,
    repeated: Vec<AtomicU64>,
    /// Quantos bits do hash sobram depois de escolher a posição.
    shift: u32,
}

impl RepeatFilter {
    fn new(windows: usize) -> Self {
        let bits = (windows * 16).next_power_of_two();
        let words = || (0..bits.div_ceil(64)).map(|_| AtomicU64::new(0)).collect();
        Self { seen: words(), repeated: words(), shift: u64::BITS - bits.trailing_zeros() }
    }

    /// A posição vem dos bits altos, os mais bem misturados de um hash polinomial.
    fn slot(&self, hash: u64) -> (usize, u64) {
        let bit = hash >> self.shift;
        ((bit / 64) as usize, 1 << (bit % 64))
    }

    fn insert(&self, hash: u64) {
        let (word, bit) = self.slot(hash);
        if self.seen[word].fetch_or(bit, Ordering::Relaxed) & bit != 0 {
            self.repeated[word].fetch_or(bit, Ordering::Relaxed);
        }
    }

    fn may_repeat(&self, hash: u64) -> bool {
        let (word, bit) = self.slot(hash);
        self.repeated[word].load(Ordering::Relaxed) & bit != 0
    }
}

/// Uma sequência de `length` tokens que aparece em todas as posições de `starts`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Repeat {
    starts: Vec<u32>,
    length: u32,
}

/// Os tokens de todos os arquivos em uma sequência só, com separadores entre eles.
struct Corpus<'t> {
    tokens: Vec<u32>,
    files: Vec<(FileId, &'t TokenStream)>,
    /// Posição do primeiro token de cada arquivo.
    offsets: Vec<u32>,
    config: &'t DuplicationConfig,
}

impl<'t> Corpus<'t> {
    fn new(files: &[(FileId, &'t TokenStream)], config: &'t DuplicationConfig) -> Self {
        let total: usize = files.iter().map(|(_, stream)| stream.values.len() + 1).sum();
        let mut tokens = Vec::with_capacity(total + 1);
        // Com um separador antes e outro depois, toda posição válida tem vizinhos.
        tokens.push(SEPARATOR);
        let mut offsets = Vec::with_capacity(files.len());
        for (_, stream) in files {
            offsets.push(tokens.len() as u32);
            tokens.extend_from_slice(&stream.values);
            tokens.push(SEPARATOR);
        }
        Self { tokens, files: files.to_vec(), offsets, config }
    }

    /// Todas as repetições maximais com pelo menos `min_tokens` tokens, ainda sem recorte.
    fn maximal_repeats(&self) -> Vec<Repeat> {
        self.repeated_windows()
            .par_chunk_by(|a, b| a.hash == b.hash)
            .filter(|group| group.len() > 1)
            .flat_map_iter(|group| {
                let mut found = Vec::new();
                self.expand_group(group.iter().map(|window| window.start).collect(), &mut found);
                found
            })
            .collect()
    }

    /// Janelas que aparecem mais de uma vez, com as iguais lado a lado. Algumas únicas escapam do
    /// filtro e formam grupos de um só elemento.
    fn repeated_windows(&self) -> Vec<Window> {
        let size = self.config.min_tokens;
        let filter = RepeatFilter::new(self.tokens.len());
        self.files.par_iter().for_each(|(_, stream)| {
            windows(&stream.values, size).for_each(|(_, hash)| filter.insert(hash));
        });
        let mut repeated: Vec<Window> = self
            .files
            .par_iter()
            .zip(&self.offsets)
            .flat_map_iter(|((_, stream), &offset)| {
                windows(&stream.values, size)
                    .filter(|&(_, hash)| filter.may_repeat(hash))
                    .map(move |(start, hash)| Window { hash, start: offset + start })
            })
            .collect();
        repeated.par_sort_unstable();
        repeated
    }

    fn token(&self, position: u32) -> u32 {
        self.tokens[position as usize]
    }

    /// Se o token a esta distância do início é o mesmo em todas as ocorrências.
    fn all_equal(&self, starts: &[u32], distance: impl Fn(u32) -> u32) -> bool {
        let first = self.token(distance(starts[0]));
        first != SEPARATOR && starts[1..].iter().all(|&start| self.token(distance(start)) == first)
    }

    fn expand_group(&self, mut starts: Vec<u32>, found: &mut Vec<Repeat>) {
        if self.all_equal(&starts, |start| start - 1) {
            return;
        }
        // Confere os tokens: hashes iguais não bastam para afirmar que o código é igual.
        let size = self.config.min_tokens;
        let window = |start: u32| &self.tokens[start as usize..start as usize + size];
        let first = window(starts[0]);
        starts.retain(|&start| window(start) == first);
        if starts.len() > 1 {
            self.expand(starts, size as u32, found);
        }
    }

    fn expand(&self, starts: Vec<u32>, mut length: u32, found: &mut Vec<Repeat>) {
        // Se todas as ocorrências são precedidas pelo mesmo token, a repetição que começa nele
        // contém esta e será encontrada a partir de outro grupo.
        if self.all_equal(&starts, |start| start - 1) {
            return;
        }
        let spacing = starts.windows(2).map(|pair| pair[1] - pair[0]).min().unwrap_or(u32::MAX);
        if spacing < length {
            return;
        }
        // Ocorrências vizinhas no mesmo arquivo podem se encostar, mas não se sobrepor.
        while length < spacing && self.all_equal(&starts, |start| start + length) {
            length += 1;
        }
        let touches = length == spacing;

        let mut continuations: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        if !touches {
            for &start in &starts {
                let next = self.token(start + length);
                if next != SEPARATOR {
                    continuations.entry(next).or_default().push(start);
                }
            }
        }
        found.push(Repeat { starts, length });
        for (_, subset) in continuations {
            if subset.len() > 1 {
                self.expand(subset, length + 1, found);
            }
        }
    }

    /// Recorta a repetição em blocos que poderiam ser extraídos: cada um começa no início de uma
    /// unidade sintática, termina antes de outra e não fecha nada que tenha sido aberto antes dele.
    ///
    /// Uma repetição que vai do fim de uma função até o fim da seguinte vira dois candidatos, e em
    /// geral só a segunda função é grande o bastante para ser um bloco.
    fn trim(&self, repeat: &Repeat) -> Vec<Repeat> {
        const OPENERS: [u32; 3] = [Kind::LCurly as u32, Kind::LParen as u32, Kind::LBrack as u32];
        const CLOSERS: [u32; 3] = [Kind::RCurly as u32, Kind::RParen as u32, Kind::RBrack as u32];

        let (stream, first) = self.locate(repeat.starts[0]);
        let length = repeat.length as usize;
        let mut blocks = Vec::new();
        let mut start = None;
        let mut end = 0;
        let mut depth = 0_u32;
        // O token seguinte à repetição também é examinado: é ele que diz se ela termina bem.
        for at in 0..=length {
            let token = first + at;
            let value = stream.values.get(token).copied().unwrap_or(SEPARATOR);
            let is_boundary = value != SEPARATOR && stream.is_boundary(token);
            let closes_outside = depth == 0 && CLOSERS.contains(&value);
            if value == SEPARATOR || closes_outside || is_boundary {
                end = at;
            }
            if closes_outside || at == length {
                if let Some(start) = start.take() {
                    blocks.extend(self.sub_block(repeat, &stream.values[first..], start, end));
                }
                continue;
            }
            if start.is_none() && is_boundary {
                start = Some(at);
            }
            if start.is_some() {
                if OPENERS.contains(&value) {
                    depth += 1;
                } else if CLOSERS.contains(&value) {
                    depth -= 1;
                }
            }
        }
        blocks
    }

    /// O trecho `start..end` da repetição, se for grande e variado o bastante.
    fn sub_block(
        &self,
        repeat: &Repeat,
        tokens: &[u32],
        start: usize,
        end: usize,
    ) -> Option<Repeat> {
        let content = tokens.get(start..end)?;
        let is_significant = content.len() >= self.config.min_tokens
            && distinct_content(content) >= self.config.min_tokens / 2;
        is_significant.then(|| Repeat {
            starts: repeat.starts.iter().map(|&position| position + start as u32).collect(),
            length: content.len() as u32,
        })
    }

    fn block(&self, repeat: &Repeat) -> Option<Block> {
        let mut occurrences: Vec<Occurrence> = repeat
            .starts
            .iter()
            .map(|&start| {
                let (stream, token) = self.locate(start);
                Occurrence {
                    file: self.files[self.file_index(start)].0,
                    start_line: stream.start_line(token),
                    end_line: stream.end_line(token + repeat.length as usize - 1),
                }
            })
            .filter(|it| it.end_line - it.start_line + 1 >= self.config.min_lines)
            .collect();
        occurrences.sort_unstable();
        // Dois blocos na mesma linha só acontecem em código minificado.
        occurrences.dedup();
        if occurrences.len() < 2 {
            return None;
        }
        let lines = occurrences.iter().map(|it| it.end_line - it.start_line + 1).max()?;
        Some(Block { tokens: repeat.length, lines, occurrences })
    }

    fn file_index(&self, position: u32) -> usize {
        self.offsets.partition_point(|&offset| offset <= position) - 1
    }

    /// Arquivo que contém a posição e o índice do token nele.
    fn locate(&self, position: u32) -> (&'t TokenStream, usize) {
        let index = self.file_index(position);
        (self.files[index].1, (position - self.offsets[index]) as usize)
    }
}

/// Quantas sequências curtas diferentes o trecho contém: quanto dele não é repetição de si mesmo.
///
/// Em código comum, quase todas são diferentes. Em uma tabela de dados com centenas de linhas,
/// sobram só as da primeira linha, por mais tokens que ela tenha no total.
fn distinct_content(tokens: &[u32]) -> usize {
    const SEQUENCE: usize = 6;
    tokens.windows(SEQUENCE).collect::<FxHashSet<_>>().len()
}

/// Hash polinomial deslizante de cada janela que não atravessa um separador.
fn windows(values: &[u32], size: usize) -> impl Iterator<Item = (u32, u64)> {
    const BASE: u64 = 0x9E37_79B9_7F4A_7C15;
    // Espalha valores pequenos e próximos, como os dos tipos de token.
    let spread = |value: u32| (u64::from(value) + 1).wrapping_mul(0xD6E8_FEB8_6659_FD93);
    let leaving = (0..size).fold(1_u64, |power, _| power.wrapping_mul(BASE));
    let mut hash = 0_u64;
    let mut run = 0;
    values.iter().enumerate().filter_map(move |(index, &value)| {
        if value == SEPARATOR {
            hash = 0;
            run = 0;
            return None;
        }
        hash = hash.wrapping_mul(BASE).wrapping_add(spread(value));
        run += 1;
        if run > size {
            hash = hash.wrapping_sub(spread(values[index - size]).wrapping_mul(leaving));
        }
        (run >= size).then(|| ((index + 1 - size) as u32, hash))
    })
}

/// Descarta repetições que o recorte tornou redundantes: todas as ocorrências estão dentro das de
/// outra que aparece pelo menos o mesmo número de vezes.
fn remove_contained(mut repeats: Vec<Repeat>) -> Vec<Repeat> {
    repeats.sort_unstable_by(|a, b| {
        b.length
            .cmp(&a.length)
            .then_with(|| b.starts.len().cmp(&a.starts.len()))
            .then_with(|| a.starts.cmp(&b.starts))
    });
    let mut kept: Vec<Repeat> = Vec::new();
    // Para cada bloco de posições, as repetições já aceitas que passam por ele.
    const BUCKET: u32 = 256;
    let mut by_bucket: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
    for repeat in repeats {
        let candidates = by_bucket.get(&(repeat.starts[0] / BUCKET)).into_iter().flatten();
        let is_contained = candidates.copied().any(|index| {
            let outer = &kept[index];
            outer.starts.len() >= repeat.starts.len()
                && repeat.starts.iter().all(|&start| {
                    let at = outer.starts.partition_point(|&outer_start| outer_start <= start);
                    at > 0 && start + repeat.length <= outer.starts[at - 1] + outer.length
                })
        });
        if is_contained {
            continue;
        }
        for &start in &repeat.starts {
            for bucket in start / BUCKET..=(start + repeat.length) / BUCKET {
                let indexes = by_bucket.entry(bucket).or_default();
                if indexes.last() != Some(&kept.len()) {
                    indexes.push(kept.len());
                }
            }
        }
        kept.push(repeat);
    }
    kept
}

fn count_lines(blocks: &[Block]) -> FxHashMap<FileId, u32> {
    let mut ranges: FxHashMap<FileId, Vec<(u32, u32)>> = FxHashMap::default();
    for occurrence in blocks.iter().flat_map(|block| &block.occurrences) {
        ranges
            .entry(occurrence.file)
            .or_default()
            .push((occurrence.start_line, occurrence.end_line));
    }
    ranges
        .into_iter()
        .map(|(file, mut ranges)| {
            ranges.sort_unstable();
            let mut covered = 0;
            let mut last_line = 0;
            for (start, end) in ranges {
                let start = start.max(last_line + 1);
                if start <= end {
                    covered += end - start + 1;
                    last_line = end;
                }
            }
            (file, covered)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::testing::with_context;

    fn config(min_tokens: usize, min_lines: u32) -> DuplicationConfig {
        DuplicationConfig { min_tokens, min_lines, ..DuplicationConfig::default() }
    }

    fn detect_in(sources: &[&str], config: &DuplicationConfig) -> Duplication {
        let streams: Vec<TokenStream> = sources
            .iter()
            .map(|source| with_context("a.ts", source, |ctx| normalize(ctx, config)))
            .collect();
        let files: Vec<_> =
            streams.iter().enumerate().map(|(id, stream)| (id as FileId, stream)).collect();
        detect(&files, config)
    }

    /// (arquivo, primeira linha, última linha) das ocorrências de cada bloco.
    fn blocks(sources: &[&str], config: &DuplicationConfig) -> Vec<Vec<(FileId, u32, u32)>> {
        detect_in(sources, config)
            .blocks
            .iter()
            .map(|block| {
                block.occurrences.iter().map(|it| (it.file, it.start_line, it.end_line)).collect()
            })
            .collect()
    }

    const TOTAL: &str = "function total(itens) {
  let soma = 0;
  for (const item of itens) {
    if (item.ativo && item.preco > 0) {
      soma += item.preco * item.quantidade;
    } else {
      registrar('ignorado', item.id);
    }
  }
  return Math.round(soma * 100) / 100;
}
";

    #[test]
    fn finds_a_copy_in_another_file() {
        let other = format!("const antes = 1;\n\n{TOTAL}");
        assert_eq!(blocks(&[TOTAL, &other], &config(30, 5)), [[(0, 1, 11), (1, 3, 13)]]);
    }

    #[test]
    fn finds_copies_in_the_same_file() {
        let twice = format!("{TOTAL}\nusar(total);\n{TOTAL}");
        assert_eq!(blocks(&[&twice], &config(30, 5)), [[(0, 1, 11), (0, 14, 24)]]);
    }

    #[test]
    fn ignores_formatting_comments_literals_and_local_names() {
        let renamed = "function soma(lista) { // outro nome
  let acumulado = 1;

  for (const atual of lista) {
    if (atual.ativo && atual.preco > 5)
    { acumulado += atual.preco * atual.quantidade; }
    /* comentário
       longo */
    else { registrar(\"fora\", atual.id) }
  }
  return Math.round(acumulado * 10) / 10
}
";
        assert_eq!(blocks(&[TOTAL, renamed], &config(30, 5)), [[(0, 1, 11), (1, 1, 12)]]);
    }

    #[test]
    fn different_logic_is_not_duplication() {
        let other = TOTAL.replace("preco", "custo").replace("Math.round", "Math.floor");
        assert_eq!(blocks(&[TOTAL, &other], &config(30, 5)), Vec::<Vec<_>>::new());
    }

    #[test]
    fn respects_the_minimum_size() {
        // A função tem 65 tokens significativos; sem `function` e o nome, que muda, são 63.
        let copy = TOTAL.replace("total", "outra");
        assert_eq!(blocks(&[TOTAL, &copy], &config(63, 5)).len(), 1);
        assert_eq!(blocks(&[TOTAL, &copy], &config(64, 5)).len(), 0);
        assert_eq!(blocks(&[TOTAL, &copy], &config(63, 11)).len(), 1);
        assert_eq!(blocks(&[TOTAL, &copy], &config(63, 12)).len(), 0);
    }

    #[test]
    fn groups_every_occurrence_of_the_same_block() {
        assert_eq!(
            blocks(&[TOTAL, TOTAL, TOTAL], &config(30, 5)),
            [[(0, 1, 11), (1, 1, 11), (2, 1, 11)]]
        );
    }

    #[test]
    fn reports_a_longer_copy_shared_by_fewer_places() {
        // Os três arquivos têm `total`; só os dois primeiros têm também `extra`.
        let extra =
            TOTAL.replace("total", "extra").replace("preco", "custo").replace("ativo", "ok");
        let long = format!("{TOTAL}{extra}");
        let mut found = blocks(&[&long, &long, TOTAL], &config(30, 5));
        found.sort_by_key(Vec::len);
        assert_eq!(found, [vec![(0, 1, 22), (1, 1, 22)], vec![(0, 1, 11), (1, 1, 11), (2, 1, 11)]]);
    }

    #[test]
    fn blocks_end_at_complete_statements() {
        let a = format!("{TOTAL}const x = f(g(1), h);\n");
        let b = format!("{TOTAL}const x = f(g(1), i.j);\n");
        // Os tokens `const x = f(g(1),` também coincidem, mas o comando é diferente.
        assert_eq!(blocks(&[&a, &b], &config(30, 5)), [[(0, 1, 11), (1, 1, 11)]]);
    }

    #[test]
    fn blocks_do_not_start_in_the_middle_of_another_function() {
        // O fim de `a` e de `b` também coincide, mas não dá para extraí-lo junto com `total`.
        let ending = "  log('fim');\n  return resultado.valor;\n}\n";
        let a = format!("function a(x) {{\n  um(x);\n{ending}{TOTAL}");
        let b = format!("function b(x) {{\n  dois(x);\n{ending}{TOTAL}");
        assert_eq!(blocks(&[&a, &b], &config(30, 5)), [[(0, 6, 16), (1, 6, 16)]]);
    }

    #[test]
    fn data_tables_are_not_duplication() {
        let rows = "  { id: 1, nome: 'a', valor: 10 },\n".repeat(60);
        let table = format!("export const tabela = [\n{rows}];\n");
        assert_eq!(blocks(&[&table], &config(50, 5)), Vec::<Vec<_>>::new());
        assert_eq!(blocks(&[&table, &table], &config(50, 5)), Vec::<Vec<_>>::new());
        let numbers = format!("export const n = [{}];", "1,\n".repeat(20_000));
        assert_eq!(blocks(&[&numbers, &numbers], &config(50, 5)), Vec::<Vec<_>>::new());
    }

    #[test]
    fn adjacent_copies_do_not_overlap() {
        let three = TOTAL.repeat(3);
        let found = detect_in(&[&three], &config(30, 5));
        assert_eq!(found.blocks.len(), 1);
        let lines: Vec<_> =
            found.blocks[0].occurrences.iter().map(|it| (it.start_line, it.end_line)).collect();
        assert_eq!(lines, [(1, 11), (12, 22), (23, 33)]);
        assert_eq!(found.duplicated_lines[&0], 33);
    }

    #[test]
    fn each_line_counts_once() {
        let extra =
            TOTAL.replace("total", "extra").replace("preco", "custo").replace("ativo", "ok");
        let long = format!("{TOTAL}{extra}");
        let found = detect_in(&[&long, &long, TOTAL], &config(30, 5));
        assert_eq!(found.duplicated_lines[&0], 22, "a função está em dois blocos");
        assert_eq!(found.duplicated_lines[&2], 11);
    }

    #[test]
    fn the_result_does_not_depend_on_the_execution() {
        let sources: Vec<String> =
            (0..20).map(|n| format!("{}{}", TOTAL.repeat(n % 3 + 1), "f();\n".repeat(n))).collect();
        let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
        let first = detect_in(&sources, &config(30, 5));
        for _ in 0..5 {
            assert_eq!(detect_in(&sources, &config(30, 5)).blocks, first.blocks);
        }
    }

    /// Repetições maximais direto da definição, em tempo cúbico: para cada par de posições que não
    /// pode crescer para a esquerda, o maior trecho em comum e todos os lugares em que ele aparece.
    fn repeats_by_definition(tokens: &[u32], size: usize) -> BTreeSet<(u32, Vec<u32>)> {
        let same = |a: usize, b: usize| tokens[a] == tokens[b] && tokens[a] != SEPARATOR;
        let mut found = BTreeSet::new();
        for a in 1..tokens.len() - 1 {
            for b in a + 1..tokens.len() - 1 {
                if same(a - 1, b - 1) {
                    continue;
                }
                let length = (0..).take_while(|&at| same(a + at, b + at)).count();
                if length >= size {
                    let content = &tokens[a..a + length];
                    let starts = (1..tokens.len() - length)
                        .filter(|&start| &tokens[start..start + length] == content)
                        .map(|start| start as u32)
                        .collect();
                    found.insert((length as u32, starts));
                }
            }
        }
        found
    }

    #[test]
    fn agrees_with_the_definition_on_random_sequences() {
        let config = config(5, 1);
        let mut total = 0;
        for seed in 1..=30_u64 {
            let mut state = seed;
            // Gerador congruente linear: os mesmos casos em toda execução.
            let mut random = |bound: u64| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 33) % bound
            };
            // Pedaços aleatórios de poucos blocos, com um token único entre eles: há cópias longas,
            // cópias parciais e trechos compartilhados por conjuntos diferentes de ocorrências.
            let pool: Vec<Vec<u32>> =
                (0..4).map(|_| (0..24).map(|_| 1_000 + random(60) as u32).collect()).collect();
            let mut stream = TokenStream::default();
            for unique in 0..25 {
                let block = &pool[random(4) as usize];
                let from = random(12) as usize;
                let to = from + 5 + random(8) as usize;
                stream.values.extend_from_slice(&block[from..to]);
                stream.values.push(1_000_000 + unique);
            }
            let corpus_files = [(0, &stream)];
            let corpus = Corpus::new(&corpus_files, &config);

            let expected = repeats_by_definition(&corpus.tokens, 5);
            let overlaps = expected
                .iter()
                .any(|(length, starts)| starts.windows(2).any(|pair| pair[1] - pair[0] <= *length));
            if overlaps {
                continue;
            }
            let found: BTreeSet<_> =
                corpus.maximal_repeats().into_iter().map(|it| (it.length, it.starts)).collect();
            assert_eq!(found, expected, "semente {seed}");
            total += expected.len();
        }
        assert!(total > 500, "os casos gerados são triviais demais: {total}");
    }

    #[test]
    fn the_filter_never_misses_a_repeated_hash() {
        let filter = RepeatFilter::new(1_000);
        let hash = |n: u64| (n + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (0..1_000).for_each(|n| filter.insert(hash(n)));
        (0..500).for_each(|n| filter.insert(hash(n)));
        assert!((0..500).all(|n| filter.may_repeat(hash(n))));
        let escaped = (500..1_000).filter(|&n| filter.may_repeat(hash(n))).count();
        assert!(escaped < 100, "{escaped} de 500 únicos passaram pelo filtro");
    }

    #[test]
    fn rolling_hash_depends_only_on_the_window() {
        let values: Vec<u32> = [7, 300, 5, 5, 9, 0, 7, 300, 5, 5, 9, 1].to_vec();
        let hashes: Vec<_> = windows(&values, 3).collect();
        let starts: Vec<_> = hashes.iter().map(|&(start, _)| start).collect();
        assert_eq!(starts, [0, 1, 2, 6, 7, 8, 9]);
        for offset in 0..3 {
            assert_eq!(hashes[offset].1, hashes[offset + 3].1);
        }
        assert_ne!(hashes[0].1, hashes[1].1);
    }
}
