//! Projetos sintéticos de qualquer tamanho, sempre iguais para o mesmo tamanho.
//!
//! Todos os módulos têm a mesma forma, com medidas conhecidas, então os totais de um projeto de mil
//! ou dez mil arquivos podem ser conferidos. Os nomes mudam de um módulo para outro, para que só o
//! bloco copiado de propósito conte como duplicação.
#![allow(dead_code, reason = "os testes conferem os totais; os benchmarks só geram")]

use std::fmt::Write;
use std::fs;
use std::path::Path;

/// Funções por módulo e soma das medidas delas:
///
/// | função             | ciclomática | cognitiva |
/// |--------------------|------------:|----------:|
/// | constructor        |           1 |         0 |
/// | add                |           2 |         1 |
/// | remove             |           2 |         1 |
/// | average            |           2 |         1 |
/// | compute            |           6 |         8 |
/// | sync               |           3 |         2 |
/// | callback de filter |           1 |         0 |
/// | callback de forEach|           1 |         0 |
pub const FUNCTIONS: usize = 8;
pub const CYCLOMATIC: usize = 18;
pub const COGNITIVE: usize = 13;

/// A cada quantos módulos aparece um ciclo com o seguinte, uma cópia do bloco e um import inútil.
pub const CYCLE_EVERY: usize = 100;
pub const COPY_EVERY: usize = 25;
pub const UNUSED_EVERY: usize = 10;

const MODULES_PER_DIRECTORY: usize = 50;

/// Linhas do bloco copiado, da assinatura à chave final.
pub const COPIED_LINES: u32 = 15;
const COPIED_BLOCK: &str = "
export function parseRange(text: string): [number, number] | null {
  const parts = text.split('-').map(part => part.trim());
  if (parts.length !== 2) {
    return null;
  }
  const start = Number.parseInt(parts[0], 10);
  const end = Number.parseInt(parts[1], 10);
  if (Number.isNaN(start) || Number.isNaN(end)) {
    return null;
  }
  if (start > end) {
    return [end, start];
  }
  return [start, end];
}
";

/// Cria `modules` módulos e um `src/index.ts` que importa o último. Devolve o total de linhas.
pub fn generate(root: &Path, modules: usize) -> usize {
    let mut lines = 0;
    let mut write = |path: String, text: String| {
        lines += text.lines().count();
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write(
        "package.json".into(),
        "{ \"name\": \"synthetic\", \"main\": \"src/index.ts\" }\n".into(),
    );
    for n in 0..modules {
        write(format!("{}.ts", path_of(n)), module(n, modules));
    }
    let last = modules - 1;
    write(
        "src/index.ts".into(),
        format!("export {{ compute{last} }} from './{}';\n", &path_of(last)["src/".len()..]),
    );
    lines
}

fn path_of(n: usize) -> String {
    format!("src/area{}/module{n}", n / MODULES_PER_DIRECTORY)
}

fn import_path(n: usize) -> String {
    format!("../area{}/module{n}", n / MODULES_PER_DIRECTORY)
}

fn module(n: usize, modules: usize) -> String {
    let mut text = String::with_capacity(4096);
    let mut line = |content: String| writeln!(text, "{content}").unwrap();

    if n % UNUSED_EVERY == 3 {
        line("import { basename } from 'node:path';".into());
    }
    if n > 0 {
        line(format!("import {{ compute{} }} from '{}';", n - 1, import_path(n - 1)));
        line(format!("import type {{ Record{} }} from '{}';", n / 2, import_path(n / 2)));
    }
    let has_cycle = n % CYCLE_EVERY == 50 && n + 1 < modules;
    if has_cycle {
        line(format!("import {{ LIMIT_{} }} from '{}';", n + 1, import_path(n + 1)));
    }
    let previous = match n {
        0 => "sum".to_owned(),
        _ => format!("compute{}([], sum)", n - 1),
    };
    let limit = if has_cycle { format!("LIMIT_{} + 1", n + 1) } else { (n * 10).to_string() };
    let source = if n > 0 { format!("Record{}['id']", n / 2) } else { "string".to_owned() };
    line(format!(
        "
/** Registro do módulo {n}. */
export interface Record{n} {{
  id: string;
  amount{n}: number;
  active: boolean;
  tags: string[];
}}

export const LIMIT_{n} = {limit};

export class Service{n} {{
  private records = new Map<string, Record{n}>();
  private total{n} = 0;

  constructor(private readonly origin: string) {{}}

  add(record: Record{n}): void {{
    if (this.records.has(record.id)) {{
      throw new Error(`Repeated in ${{this.origin}}: ${{record.id}}`);
    }}
    this.records.set(record.id, record);
    this.total{n} += record.amount{n};
  }}

  remove(id: {source}): boolean {{
    const record = this.records.get(id);
    if (!record) {{
      return false;
    }}
    // Mantém o total coerente com o que sobrou.
    this.total{n} -= record.amount{n};
    return this.records.delete(id);
  }}

  average(): number {{
    return this.records.size === 0 ? 0 : this.total{n} / this.records.size;
  }}
}}

export function compute{n}(records: Record{n}[], factor = 1): number {{
  let sum = 0;
  for (const record of records) {{
    if (!record.active) {{
      continue;
    }}
    if (record.amount{n} > LIMIT_{n} && record.tags.length > 0) {{
      sum += record.amount{n} * factor;
    }} else if (record.tags.includes('special{n}')) {{
      sum += record.amount{n} / 2;
    }} else {{
      sum += record.amount{n};
    }}
  }}
  return {previous};
}}

export async function sync{n}(service: Service{n}, url: string): Promise<number> {{
  try {{
    const response = await fetch(`${{url}}/records{n}`);
    if (!response.ok) {{
      return 0;
    }}
    const records = (await response.json()) as Record{n}[];
    records.filter(record => record.active).forEach(record => service.add(record));
    return records.length;
  }} catch (error) {{
    console.error('Sync failed for {n}', error);
    return -1;
  }}
}}"
    ));
    if n.is_multiple_of(COPY_EVERY) {
        line(COPIED_BLOCK.trim_end().to_owned());
    }
    text
}
