//! Normalização dos tokens de um arquivo para comparação.
//!
//! O parser já entrega os tokens sem espaços nem comentários. Aqui caem também as diferenças de
//! formatação (ponto e vírgula, vírgula final, estilo das aspas) e, conforme a configuração, os
//! literais e os nomes locais. Nomes de propriedades, funções importadas e tipos são mantidos: é por
//! eles que dois trechos com a mesma forma deixam de ser o mesmo código.

use std::hash::Hasher;

use oxc::ast::AstKind;
use oxc::ast::ast::{Expression, Statement};
use oxc::parser::{Kind, Token};
use oxc::span::{GetSpan, Span};
use rustc_hash::FxHasher;

use crate::config::DuplicationConfig;
use crate::semantic::FileContext;

/// Separa trechos que não podem formar um bloco juntos. Nunca é igual a nada.
pub const SEPARATOR: u32 = 0;

// Os tipos de token do Oxc cabem em um byte; os valores abaixo de 256 são reservados para eles.
const LOCAL_NAME: u32 = 256;
const FIRST_HASH: u32 = 257;

/// Tokens normalizados de um arquivo, com o que é preciso para localizar um bloco nele.
#[derive(Debug, Default)]
pub struct TokenStream {
    pub values: Vec<u32>,
    /// Linha inicial de cada token. O bit mais alto marca o início de uma unidade sintática.
    lines: Vec<u32>,
    /// (token, linha final) dos tokens que ocupam mais de uma linha.
    multiline: Vec<(u32, u32)>,
}

const BOUNDARY: u32 = 1 << 31;

impl TokenStream {
    pub fn start_line(&self, token: usize) -> u32 {
        self.lines[token] & !BOUNDARY
    }

    pub fn end_line(&self, token: usize) -> u32 {
        match self.multiline.binary_search_by_key(&(token as u32), |entry| entry.0) {
            Ok(index) => self.multiline[index].1,
            Err(_) => self.start_line(token),
        }
    }

    /// Se um comando, membro, propriedade ou lista de parâmetros começa neste token.
    pub fn is_boundary(&self, token: usize) -> bool {
        self.lines[token] & BOUNDARY != 0
    }

    fn push(&mut self, value: u32, line: u32, is_boundary: bool) {
        self.values.push(value);
        self.lines.push(if is_boundary { line | BOUNDARY } else { line });
    }

    fn separate(&mut self) {
        if self.values.last().is_some_and(|&last| last != SEPARATOR) {
            self.push(SEPARATOR, 0, false);
        }
    }
}

pub fn normalize(ctx: &FileContext<'_>, config: &DuplicationConfig) -> TokenStream {
    let mut stream = TokenStream {
        values: Vec::with_capacity(ctx.tokens.len()),
        lines: Vec::with_capacity(ctx.tokens.len()),
        multiline: Vec::new(),
    };
    let locals = if config.ignore_local_names { local_names(ctx) } else { OffsetSet::default() };
    let boundaries = boundaries(ctx);
    let mut skipped = import_spans(ctx).into_iter().peekable();
    let mut lines = LineCursor::new(ctx);

    for (index, token) in ctx.tokens.iter().enumerate() {
        while skipped.next_if(|span| span.end <= token.start()).is_some() {}
        if skipped.peek().is_some_and(|span| span.start <= token.start()) {
            stream.separate();
            continue;
        }
        let next = ctx.tokens.get(index + 1).map(Token::kind);
        let Some(value) = value_of(ctx, token, next, &locals, config) else { continue };
        let line = lines.line_of(token.start());
        stream.push(value, line, boundaries.contains(token.start()));
        let end_line = lines.line_of(token.end().saturating_sub(1).max(token.start()));
        if end_line != line {
            stream.multiline.push((stream.values.len() as u32 - 1, end_line));
        }
    }
    stream
}

/// Valor de comparação do token, ou `None` se ele for só formatação.
fn value_of(
    ctx: &FileContext<'_>,
    token: &Token,
    next: Option<Kind>,
    locals: &OffsetSet,
    config: &DuplicationConfig,
) -> Option<u32> {
    let kind = token.kind();
    let text = || ctx.text(token.span());
    let value = match kind {
        Kind::Eof | Kind::Semicolon | Kind::HashbangComment => return None,
        Kind::Comma if matches!(next, Some(Kind::RParen | Kind::RBrack | Kind::RCurly)) => {
            return None;
        }
        Kind::JSXText => {
            let text = text().trim();
            if text.is_empty() {
                return None;
            }
            if config.ignore_literals { kind as u32 } else { hash(text) }
        }
        _ if locals.contains(token.start()) => LOCAL_NAME,
        // `'a'` e `"a"` são a mesma string.
        Kind::Str if !config.ignore_literals => {
            let text = text();
            hash(text.get(1..text.len() - 1).unwrap_or(text))
        }
        Kind::Ident | Kind::PrivateIdentifier => hash(text()),
        _ if is_literal(kind) => {
            if config.ignore_literals {
                // Todos os números são equivalentes, qualquer que seja a notação.
                if kind.is_number() { Kind::Decimal as u32 } else { kind as u32 }
            } else {
                hash(text())
            }
        }
        // Pontuação e palavras-chave: o tipo já determina o texto.
        _ => kind as u32,
    };
    Some(value)
}

fn is_literal(kind: Kind) -> bool {
    kind.is_number()
        || matches!(
            kind,
            Kind::Str
                | Kind::RegExp
                | Kind::NoSubstitutionTemplate
                | Kind::TemplateHead
                | Kind::TemplateMiddle
                | Kind::TemplateTail
        )
}

fn hash(text: &str) -> u32 {
    let mut hasher = FxHasher::default();
    hasher.write(text.as_bytes());
    let hash = hasher.finish();
    ((hash >> 32) as u32 ^ hash as u32).max(FIRST_HASH)
}

/// Conjunto de offsets do arquivo, um bit por byte.
#[derive(Default)]
struct OffsetSet(Vec<u64>);

impl OffsetSet {
    fn new(source: &str) -> Self {
        Self(vec![0; source.len() / 64 + 1])
    }

    fn insert(&mut self, offset: u32) {
        self.0[offset as usize / 64] |= 1 << (offset % 64);
    }

    fn contains(&self, offset: u32) -> bool {
        self.0.get(offset as usize / 64).is_some_and(|bits| bits & (1 << (offset % 64)) != 0)
    }
}

/// Declarações e referências de tudo o que não está no escopo do módulo.
fn local_names(ctx: &FileContext<'_>) -> OffsetSet {
    let semantic = ctx.semantic();
    let scoping = semantic.scoping();
    let root = scoping.root_scope_id();
    let mut offsets = OffsetSet::new(ctx.source);
    for symbol in scoping.symbol_ids() {
        if scoping.symbol_scope_id(symbol) == root {
            continue;
        }
        offsets.insert(scoping.symbol_span(symbol).start);
        for redeclaration in scoping.symbol_redeclarations(symbol) {
            offsets.insert(redeclaration.span.start);
        }
        for reference in scoping.get_resolved_references(symbol) {
            offsets.insert(semantic.reference_span(reference).start);
        }
    }
    offsets
}

/// Onde começam as unidades em que um bloco pode ser recortado sem ficar pela metade.
fn boundaries(ctx: &FileContext<'_>) -> OffsetSet {
    let mut offsets = OffsetSet::new(ctx.source);
    for node in ctx.semantic().nodes().iter() {
        let kind = node.kind();
        let is_unit = kind.is_statement()
            || kind.is_declaration()
            || matches!(
                kind,
                AstKind::SwitchCase(_)
                    | AstKind::MethodDefinition(_)
                    | AstKind::PropertyDefinition(_)
                    | AstKind::AccessorProperty(_)
                    | AstKind::StaticBlock(_)
                    | AstKind::ObjectProperty(_)
                    | AstKind::JSXElement(_)
                    | AstKind::JSXAttribute(_)
                    | AstKind::TSPropertySignature(_)
                    | AstKind::TSMethodSignature(_)
                    | AstKind::TSEnumMember(_)
                    // Funções copiadas quase sempre mudam de nome; o bloco começa logo depois dele.
                    | AstKind::FormalParameters(_)
                    | AstKind::ExportNamedDeclaration(_)
                    | AstKind::ExportDefaultDeclaration(_)
            );
        if is_unit {
            offsets.insert(kind.span().start);
        }
    }
    offsets
}

/// Imports, reexportações e listas de `require`: iguais entre arquivos por natureza, não por cópia.
fn import_spans(ctx: &FileContext<'_>) -> Vec<Span> {
    let is_require = |init: &Expression<'_>| match init {
        Expression::CallExpression(call) => call.is_require_call(),
        Expression::StaticMemberExpression(member) => member.object.is_require_call(),
        _ => false,
    };
    ctx.program
        .body
        .iter()
        .filter(|statement| match statement {
            Statement::ImportDeclaration(_)
            | Statement::ExportAllDeclaration(_)
            | Statement::TSImportEqualsDeclaration(_) => true,
            Statement::ExportNamedDeclaration(it) => it.declaration.is_none(),
            Statement::VariableDeclaration(it) => {
                it.declarations.iter().all(|it| it.init.as_ref().is_some_and(is_require))
            }
            _ => false,
        })
        .map(GetSpan::span)
        .collect()
}

/// Converte offsets crescentes em linhas sem busca binária a cada token.
struct LineCursor<'c, 'a> {
    ctx: &'c FileContext<'a>,
    line: u32,
}

impl<'c, 'a> LineCursor<'c, 'a> {
    fn new(ctx: &'c FileContext<'a>) -> Self {
        Self { ctx, line: 1 }
    }

    fn line_of(&mut self, offset: u32) -> u32 {
        self.line = self.ctx.lines.line_from(self.line, offset);
        self.line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_context;

    fn values_with(name: &str, source: &str, config: &DuplicationConfig) -> Vec<u32> {
        with_context(name, source, |ctx| normalize(ctx, config).values)
    }

    fn values(source: &str) -> Vec<u32> {
        values_with("a.tsx", source, &DuplicationConfig::default())
    }

    #[test]
    fn formatting_and_comments_do_not_matter() {
        let compact = values("f({ a: 1, b: [2, 3] }); g('x')");
        let spread = values(
            "f({\n  a: 1, // um\n  b: [\n    2,\n    3,\n  ],\n});\n/* dois */\ng(\"x\");\n",
        );
        assert_eq!(compact, spread);
    }

    #[test]
    fn local_names_are_equivalent_but_other_names_are_not() {
        let base = values("function f(a) { const b = a.id; return g(b); }");
        assert_eq!(base, values("function f(x) { const y = x.id; return g(y); }"));
        assert_ne!(base, values("function f(a) { const b = a.nome; return g(b); }"));
        assert_ne!(base, values("function f(a) { const b = a.id; return h(b); }"));

        let exact = DuplicationConfig { ignore_local_names: false, ..Default::default() };
        assert_ne!(
            values_with("a.js", "function f(a) { return a; }", &exact),
            values_with("a.js", "function f(b) { return b; }", &exact)
        );
    }

    #[test]
    fn literals_are_equivalent_by_kind() {
        assert_eq!(values("f('a', 1, /x/)"), values("f(\"b\", 0x2, /y/g)"));
        assert_ne!(values("f('a')"), values("f(1)"));

        let exact = DuplicationConfig { ignore_literals: false, ..Default::default() };
        let exact_values = |source| values_with("a.js", source, &exact);
        assert_eq!(exact_values("f('a')"), exact_values("f(\"a\")"));
        assert_ne!(exact_values("f('a')"), exact_values("f('b')"));
    }

    #[test]
    fn imports_are_skipped_and_split_blocks() {
        assert!(values("import a from 'a'; import b from 'b';").is_empty());
        assert!(values("const a = require('a'), { b } = require('b').c;").is_empty());
        let found = values("f(); export { a } from 'a'; f();");
        let call = values("f();");
        assert_eq!(found, [&call[..], &[SEPARATOR], &call[..]].concat());
    }

    #[test]
    fn whitespace_in_jsx_does_not_matter() {
        assert_eq!(values("const a = <b><c/></b>;"), values("const a = <b>\n  <c/>\n</b>;"));
    }

    #[test]
    fn knows_where_tokens_and_units_start_and_end() {
        let source = "f(`a\nb`);\nif (x) {\n  g();\n}\n";
        with_context("a.js", source, |ctx| {
            let stream = normalize(ctx, &DuplicationConfig::default());
            // f ( `...` ) if ( x ) { g ( ) }
            assert_eq!(stream.values.len(), 13);
            assert_eq!((stream.start_line(2), stream.end_line(2)), (1, 2));
            assert_eq!((stream.start_line(12), stream.end_line(12)), (5, 5));
            let boundaries: Vec<_> = (0..13).filter(|&token| stream.is_boundary(token)).collect();
            assert_eq!(boundaries, [0, 4, 8, 9]);
        });
    }
}
