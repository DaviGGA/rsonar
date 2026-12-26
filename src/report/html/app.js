'use strict';

const DATA = JSON.parse(document.getElementById('data').textContent);
const FILES = new Map(DATA.files.map(file => [file.path, file]));
const RULES = new Map(DATA.rules.map(rule => [rule.id, rule]));
const PAGE_SIZE = 50;
/** Em um projeto com produção e testes, as medidas do resumo consideram só a produção. */
const HAS_BOTH_SCOPES = DATA.summary.testFiles > 0 && DATA.summary.testFiles < DATA.summary.files;

const METRICS = [
  ['cyclomatic', 'Complexidade ciclomática'],
  ['cognitive', 'Complexidade cognitiva'],
  ['cbo', 'CBO'],
  ['lcom', 'LCOM4'],
  ['duplication', 'Duplicação'],
  ['circular-dependencies', 'Dependências circulares'],
  ['coupling', 'Acoplamento Ca/Ce'],
  ['nesting', 'Aninhamento'],
  ['dead-code', 'Código morto'],
  ['findings', 'Findings'],
];

const SEVERITIES = {
  error: { label: 'Erro', plural: 'erros', icon: 'critical', color: 'var(--critical)' },
  warning: { label: 'Aviso', plural: 'avisos', icon: 'warning', color: 'var(--warning)' },
  info: { label: 'Informação', plural: 'informações', icon: 'info', color: 'var(--neutral)' },
};
const SEVERITY_ORDER = ['error', 'warning', 'info'];

const state = { file: '', metric: '', severity: '', rule: '', scope: '', module: null };

// Formatação

const integer = new Intl.NumberFormat('pt-BR');
const decimal = new Intl.NumberFormat('pt-BR', { minimumFractionDigits: 1, maximumFractionDigits: 1 });
const ratio = new Intl.NumberFormat('pt-BR', { minimumFractionDigits: 2, maximumFractionDigits: 2 });

const plural = (count, one, many) => `${integer.format(count)} ${count === 1 ? one : many}`;
const percent = value => `${decimal.format(value)}%`;

function duration(milliseconds) {
  return milliseconds < 1000
    ? `${integer.format(Math.max(1, Math.round(milliseconds)))} ms`
    : `${ratio.format(milliseconds / 1000)} s`;
}

// DOM. Todo texto entra como nó de texto: nomes e código vêm do projeto analisado.

function h(tag, attributes, ...children) {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes ?? {})) {
    if (value === null || value === undefined || value === false) continue;
    if (name.startsWith('on')) element.addEventListener(name.slice(2), value);
    else if (name.startsWith('--')) element.style.setProperty(name, value);
    else element.setAttribute(name, value === true ? '' : value);
  }
  element.append(...children.flat().filter(child => child !== null && child !== undefined && child !== false));
  return element;
}

const icon = name =>
  document.getElementById('icons').content.querySelector(`[data-icon="${name}"]`).cloneNode(true);

const status = (name, text) => h('span', { class: 'status' }, icon(name), text);

/** Caminho com o diretório em segundo plano. Sem outra ação, clicar filtra pelo arquivo. */
function path(file, line, title = 'Filtrar por este arquivo', onclick = () => filterBy({ file })) {
  const at = file.lastIndexOf('/') + 1;
  return h(
    'button',
    { type: 'button', class: 'path', title, onclick },
    h('span', { class: 'dir' }, file.slice(0, at)),
    file.slice(at) + (line ? `:${line}` : ''),
  );
}

const moduleLink = file => path(file, null, 'Ver as relações deste módulo', () => selectModule(file));

const lines = range => (range.endLine > range.line ? `${range.line}-${range.endLine}` : `${range.line}`);

/** Texto em que os trechos entre crases são código. */
const rich = text => text.split('`').map((part, index) => (index % 2 ? h('code', null, part) : part));

function section(title, description, ...content) {
  return h(
    'section',
    { class: 'section' },
    h('div', { class: 'section-head' }, h('h2', null, title), description && h('p', null, description)),
    ...content,
  );
}

const panel = (...content) => h('div', { class: 'panel' }, ...content);
const empty = text => panel(h('p', { class: 'empty' }, text));

// Dica ao passar o mouse ou focar. Só repete ou detalha o que já está visível.

const tip = document.getElementById('tip');

function withTip(element, value, label) {
  const show = event => {
    tip.replaceChildren(h('strong', null, value), h('span', null, label));
    tip.hidden = false;
    const box = element.getBoundingClientRect();
    const x = event.clientX || box.left + box.width / 2;
    const y = event.clientY || box.top;
    tip.style.left = `${Math.min(x + 14, innerWidth - tip.offsetWidth - 8)}px`;
    tip.style.top = `${Math.max(8, y - tip.offsetHeight - 12)}px`;
  };
  const hide = () => { tip.hidden = true; };
  element.addEventListener('pointermove', show);
  element.addEventListener('pointerleave', hide);
  element.addEventListener('focus', show);
  element.addEventListener('blur', hide);
  return element;
}

/**
 * Barras horizontais com o valor na ponta.
 * Linha: { label, value, detail, color, icon, onclick, limitAfter }.
 */
function bars(rows, labelWidth) {
  const highest = Math.max(1, ...rows.map(row => row.value));
  const list = h('div', { class: 'bars', '--label': labelWidth });
  for (const row of rows) {
    const bar = h(
      row.onclick ? 'button' : 'div',
      { class: 'bar', type: row.onclick && 'button', tabindex: row.onclick ? null : 0, onclick: row.onclick },
      h('span', { class: 'bar-label' }, row.icon && icon(row.icon), h('span', null, row.label)),
      h(
        'span',
        { class: 'bar-track' },
        h('span', { class: row.value ? 'bar-fill' : 'bar-fill zero', '--size': row.value / highest, '--fill': row.color }),
        h('span', { class: 'bar-value' }, integer.format(row.value)),
      ),
    );
    list.append(withTip(bar, integer.format(row.value), row.detail ?? row.label));
    if (row.limitAfter) list.append(h('div', { class: 'limit' }, row.limitAfter));
  }
  return list;
}

/** Tabela ordenável e paginada. Coluna: { label, value, cell, numeric }. */
function table(columns, rows, { sort = 0, descending = true, empty: message = 'Nada a mostrar.' } = {}) {
  if (rows.length === 0) return empty(message);
  let order = { column: sort, descending };
  let shown = PAGE_SIZE;
  const body = h('tbody');
  const more = h('div', { class: 'more' });
  const headers = columns.map((column, index) =>
    h(
      'th',
      { scope: 'col', class: column.numeric && 'number' },
      h('button', { type: 'button', class: 'sort', onclick: () => sortBy(index) }, column.label),
    ),
  );

  function sortBy(index) {
    order = {
      column: index,
      descending: order.column === index ? !order.descending : Boolean(columns[index].numeric),
    };
    render();
  }

  function render() {
    const { value } = columns[order.column];
    const direction = order.descending ? -1 : 1;
    // Valores ausentes ficam sempre no fim.
    const compare = (a, b) => {
      const [x, y] = [value(a), value(b)];
      if (x === y) return 0;
      if (x === undefined || x === null) return 1;
      if (y === undefined || y === null) return -1;
      return (x < y ? -1 : 1) * direction;
    };
    const sorted = [...rows].sort(compare).slice(0, shown);
    body.replaceChildren(
      ...sorted.map(row =>
        h('tr', null, columns.map((column, index) => {
          const content = column.cell ? column.cell(row) : column.value(row) ?? '—';
          return h(index === 0 ? 'th' : 'td', { scope: index === 0 && 'row', class: column.numeric && 'number' }, content);
        })),
      ),
    );
    headers.forEach((header, index) => {
      if (index === order.column) header.setAttribute('aria-sort', order.descending ? 'descending' : 'ascending');
      else header.removeAttribute('aria-sort');
    });
    more.hidden = shown >= rows.length;
    more.replaceChildren(
      h('button', { type: 'button', class: 'quiet', onclick: () => { shown += PAGE_SIZE * 4; render(); } }, 'Mostrar mais'),
      `${integer.format(Math.min(shown, rows.length))} de ${integer.format(rows.length)}`,
    );
  }

  render();
  return panel(
    h('div', { class: 'scroll' }, h('table', null, h('thead', null, h('tr', null, headers)), body)),
    more,
  );
}

/** Número com destaque quando passa do limite. */
function measured(value, limit) {
  if (value === undefined || value === null) return '—';
  const text = Number.isInteger(value) ? integer.format(value) : decimal.format(value);
  if (value <= limit) return text;
  return h('span', { class: 'over', title: `Acima do limite de ${limit}` }, icon('warning'), text);
}

/** As duas colunas de uma medida agregada por arquivo. */
const averageAndMax = (label, key) => [
  { label: `${label}: média`, numeric: true, value: row => row[key]?.average, cell: row => (row[key] ? decimal.format(row[key].average) : '—') },
  { label: 'máx.', numeric: true, value: row => row[key]?.max, cell: row => measured(row[key]?.max, DATA.limits[key]) },
];

// Filtros

function matches(filePath) {
  const file = FILES.get(filePath);
  return (
    (!state.scope || file?.scope === state.scope) &&
    (!state.file || filePath.toLowerCase().includes(state.file.toLowerCase()))
  );
}

const visibleFiles = () => DATA.files.filter(file => matches(file.path));

const visibleFunctions = () =>
  visibleFiles().flatMap(file => file.functions.map(entry => ({ ...entry, file: file.path })));

const visibleClasses = () =>
  visibleFiles().flatMap(file => file.classes.map(entry => ({ ...entry, file: file.path })));

function filterBy(changes) {
  Object.assign(state, changes);
  syncFilters();
  render();
  scrollTo({ top: 0 });
}

/** Abre a lista de ocorrências já filtrada. */
function openFindings(changes) {
  Object.assign(state, { file: '', metric: '', severity: '', rule: '', scope: '' }, changes);
  syncFilters();
  if (location.hash === '#findings') render();
  else location.hash = '#findings';
}

const filterInputs = {
  file: document.getElementById('filter-file'),
  metric: document.getElementById('filter-metric'),
  severity: document.getElementById('filter-severity'),
  rule: document.getElementById('filter-rule'),
  scope: document.getElementById('filter-scope'),
};

function options(select, entries, selected) {
  select.replaceChildren(
    ...entries.map(([value, label]) => h('option', { value, selected: value === selected }, label)),
  );
}

function syncFilters() {
  // Só entram nas listas as opções que têm alguma ocorrência.
  const byRule = countBy(DATA.issues, issue => issue.rule);
  const present = DATA.rules.filter(rule => byRule.has(rule.id));
  const metrics = METRICS.filter(([id]) => present.some(rule => rule.metrics.includes(id)));
  if (state.metric && !RULES.get(state.rule)?.metrics.includes(state.metric)) state.rule = '';
  const rules = present.filter(rule => !state.metric || rule.metrics.includes(state.metric));

  options(filterInputs.metric, [['', 'Todas'], ...metrics], state.metric);
  options(
    filterInputs.severity,
    [['', 'Todas'], ...SEVERITY_ORDER.map(id => [id, SEVERITIES[id].label])],
    state.severity,
  );
  options(
    filterInputs.rule,
    [['', 'Todos'], ...rules.map(rule => [rule.id, `${rule.title} (${byRule.get(rule.id)})`])],
    state.rule,
  );
  filterInputs.file.value = state.file;
  filterInputs.scope.value = state.scope;
}

function countBy(items, key) {
  const counts = new Map();
  for (const item of items) counts.set(key(item), (counts.get(key(item)) ?? 0) + 1);
  return counts;
}

// Visão geral

function metricCards() {
  const { summary, limits } = DATA;
  const above = (count, limit, one, many) =>
    count === 0
      ? status('good', `Nada acima de ${limit}`)
      : status('warning', `${plural(count, one, many)} acima de ${limit}`);
  const distribution = (values, unit, one, many) =>
    values && {
      value: values.count ? decimal.format(values.average) : '—',
      unit: values.count ? `média por ${unit}` : '',
      detail: values.maxAt
        ? `Máximo de ${integer.format(values.max)} em ${values.maxAt.name}`
        : `Nenhuma ${unit} no projeto`,
      status: values.count ? above(values.aboveLimit, values.limit, one, many) : null,
    };
  const total = counts => counts.error + counts.warning + counts.info;

  const content = {
    cyclomatic: distribution(summary.cyclomatic, 'função', 'função', 'funções'),
    cognitive: distribution(summary.cognitive, 'função', 'função', 'funções'),
    nesting: distribution(summary.nesting, 'função', 'função', 'funções'),
    cbo: distribution(summary.cbo, 'classe', 'classe', 'classes'),
    lcom: distribution(summary.lcom4, 'classe', 'classe', 'classes'),
    duplication: summary.duplication && {
      value: percent(summary.duplication.percent),
      unit: 'das linhas',
      detail: `${plural(summary.duplication.duplicatedLines, 'linha', 'linhas')} em ${plural(summary.duplication.files, 'arquivo', 'arquivos')}`,
      status: summary.duplication.blocks
        ? status('warning', plural(summary.duplication.blocks, 'bloco repetido', 'blocos repetidos'))
        : status('good', 'Nenhum bloco repetido'),
    },
    'circular-dependencies': summary.circularDependencies && {
      value: integer.format(summary.circularDependencies.groups),
      unit: summary.circularDependencies.groups === 1 ? 'ciclo' : 'ciclos',
      detail: summary.circularDependencies.typeOnlyGroups
        ? `Mais ${integer.format(summary.circularDependencies.typeOnlyGroups)} só entre tipos`
        : 'Entre módulos do projeto',
      status: summary.circularDependencies.groups
        ? status('warning', `${plural(summary.circularDependencies.modules, 'módulo envolvido', 'módulos envolvidos')}`)
        : status('good', 'Nenhum módulo em ciclo'),
    },
    coupling: summary.coupling && {
      value: decimal.format(summary.coupling.average),
      unit: 'média por módulo',
      detail: summary.coupling.maxEfferent
        ? `Máximo de ${integer.format(summary.coupling.maxEfferent.value)} em ${fileName(summary.coupling.maxEfferent.file)}`
        : 'Nenhuma dependência interna',
      status: above(summary.coupling.aboveLimit, limits.efferentCoupling, 'módulo', 'módulos'),
    },
    'dead-code': summary.deadCode && {
      value: integer.format(summary.deadCode.certain + summary.deadCode.suspect),
      unit: 'ocorrências',
      detail: `${integer.format(summary.deadCode.certain)} certas, ${integer.format(summary.deadCode.suspect)} suspeitas`,
      status: summary.deadCode.certain
        ? status('warning', `${integer.format(summary.deadCode.certain)} sem nenhum uso`)
        : status('good', 'Nada comprovadamente morto'),
    },
    findings: summary.findings && {
      value: integer.format(total(summary.findings)),
      unit: 'ocorrências',
      detail: SEVERITY_ORDER.map(id => `${integer.format(summary.findings[id])} ${SEVERITIES[id].plural}`).join(', '),
      status: summary.findings.error
        ? status('critical', `${plural(summary.findings.error, 'erro provável', 'erros prováveis')}`)
        : summary.findings.warning
          ? status('warning', 'Nenhum erro, mas há avisos')
          : status('good', 'Nenhum erro ou aviso'),
    },
  };

  return h(
    'div',
    { class: 'cards' },
    METRICS.map(([id, label]) => {
      const card = content[id];
      if (!card) {
        return h('div', { class: 'panel card' },
          h('span', { class: 'card-label' }, label),
          h('span', { class: 'card-detail' }, 'Não calculada nesta execução'));
      }
      return h(
        'a',
        { class: 'panel card', href: `#${CARD_VIEWS[id][0]}`, onclick: () => filterLikeCard(id) },
        h('span', { class: 'card-label' }, label),
        h('span', { class: 'card-value' }, card.value, ' ', h('small', null, card.unit)),
        h('span', { class: 'card-detail' }, card.detail),
        card.status,
      );
    }),
  );
}

/** A aba que cada cartão abre e o que o número dele considera. */
const CARD_VIEWS = {
  cyclomatic: ['complexidade', 'production'],
  cognitive: ['complexidade', 'production'],
  nesting: ['complexidade', 'production'],
  cbo: ['arquitetura', 'production'],
  lcom: ['arquitetura', 'production'],
  coupling: ['arquitetura', 'production'],
  'circular-dependencies': ['arquitetura', ''],
  duplication: ['duplicacao', ''],
  'dead-code': ['findings', ''],
  findings: ['findings', ''],
};

/** Deixa os filtros como o cartão mede, para que a aba aberta por ele mostre os mesmos números. */
function filterLikeCard(id) {
  const [view, scope] = CARD_VIEWS[id];
  const metric = view === 'findings' ? id : '';
  Object.assign(state, { file: '', metric, severity: '', rule: '', scope: HAS_BOTH_SCOPES ? scope : '' });
  syncFilters();
}

const fileName = file => file.slice(file.lastIndexOf('/') + 1);

function parseErrors() {
  if (DATA.parseErrors.length === 0) return null;
  return section(
    'Erros de parsing',
    'Estes arquivos têm sintaxe que o parser não aceitou. As medidas deles podem estar incompletas.',
    table(
      [
        { label: 'Arquivo', value: row => row.file, cell: row => path(row.file, row.line) },
        { label: 'Erro', value: row => row.message },
      ],
      DATA.parseErrors,
      { descending: false },
    ),
  );
}

function overview() {
  const byRule = [...countBy(DATA.issues, issue => issue.rule)].sort((a, b) => b[1] - a[1]);
  const weight = { error: 100, warning: 10, info: 1 };
  const byFile = new Map();
  for (const issue of DATA.issues) {
    const entry = byFile.get(issue.file) ?? { file: issue.file, error: 0, warning: 0, info: 0, weight: 0 };
    entry[issue.severity] += 1;
    entry.weight += weight[issue.severity];
    byFile.set(issue.file, entry);
  }
  const worst = [...byFile.values()].sort((a, b) => b.weight - a.weight).slice(0, 10);

  const scopeNote = HAS_BOTH_SCOPES
    ? 'Medidas do código de produção; ciclos, código morto e findings incluem os testes. '
    : '';
  return [
    section('As 10 métricas', `${scopeNote}Clique em um cartão para ver mais.`, metricCards()),
    parseErrors(),
    DATA.issues.length === 0
      ? section('Ocorrências', null, empty('Nenhuma ocorrência encontrada.'))
      : h(
          'div',
          { class: 'columns' },
          section(
            'Ocorrências por severidade',
            null,
            h('figure', { class: 'panel chart' }, bars(
              SEVERITY_ORDER.map(id => ({
                label: SEVERITIES[id].label,
                icon: SEVERITIES[id].icon,
                color: SEVERITIES[id].color,
                value: DATA.summary.issues[id],
                detail: `Ver ${SEVERITIES[id].plural}`,
                onclick: () => openFindings({ severity: id }),
              })),
              '110px',
            )),
            h('h2', null, 'Tipos mais comuns'),
            h('figure', { class: 'panel chart' }, bars(
              byRule.slice(0, 8).map(([id, count]) => ({
                label: RULES.get(id).title,
                value: count,
                detail: RULES.get(id).title,
                onclick: () => openFindings({ rule: id }),
              })),
              'minmax(120px, 46%)',
            )),
          ),
          section(
            'Arquivos que pedem mais atenção',
            null,
            table(
              [
                { label: 'Arquivo', value: row => row.file, cell: row => path(row.file, null, 'Ver as ocorrências deste arquivo', () => openFindings({ file: row.file })) },
                ...SEVERITY_ORDER.map(id => ({
                  label: { error: 'Erros', warning: 'Avisos', info: 'Info' }[id],
                  numeric: true,
                  value: row => row[id],
                  cell: row => integer.format(row[id]),
                })),
              ],
              worst,
              { sort: 1 },
            ),
          ),
        ),
  ];
}

// Complexidade

function distributionChart(title, key, functions, buckets, limit) {
  const values = functions.map(entry => entry[key]).filter(value => value !== undefined);
  const label = ({ from, to }) => (to === undefined ? `${from}+` : from === to ? `${from}` : `${from}–${to}`);
  const rows = buckets.map(bucket => ({
    label: label(bucket),
    value: values.filter(value => value >= bucket.from && (bucket.to === undefined || value <= bucket.to)).length,
    limitAfter: bucket.to === limit && `limite ${limit}`,
  }));
  for (const row of rows) {
    const share = values.length ? (row.value * 100) / values.length : 0;
    row.detail = `funções entre ${row.label}, ${percent(share)} do total`;
  }
  const average = values.length ? values.reduce((sum, value) => sum + value, 0) / values.length : 0;
  const highest = values.reduce((max, value) => Math.max(max, value), 0);
  return h(
    'figure',
    { class: 'panel chart' },
    h('figcaption', null,
      h('h3', null, title),
      h('span', { class: 'muted' }, `Média ${decimal.format(average)}, máximo ${integer.format(highest)}`)),
    bars(rows, '56px'),
  );
}

function complexity() {
  const { summary, limits } = DATA;
  const functions = visibleFunctions();
  const charts = [
    ['Complexidade ciclomática', 'cyclomatic', 'Ciclomática'],
    ['Complexidade cognitiva', 'cognitive', 'Cognitiva'],
    ['Aninhamento', 'nesting', 'Aninhamento'],
  ].filter(([, key]) => summary[key]);
  if (charts.length === 0) return [empty('Nenhuma métrica de complexidade foi calculada nesta execução.')];
  if (functions.length === 0) return [empty('Nenhuma função corresponde aos filtros.')];

  const functionColumns = [
    { label: 'Função', value: row => row.name, cell: row => [h('code', null, row.name), row.kind === 'module' ? null : h('span', { class: 'muted' }, ` ${plural(row.endLine - row.line + 1, 'linha', 'linhas')}`)] },
    { label: 'Local', value: row => row.file, cell: row => path(row.file, row.line) },
    summary.cyclomatic && { label: 'Ciclomática', numeric: true, value: row => row.cyclomatic, cell: row => measured(row.cyclomatic, limits.cyclomatic) },
    summary.cognitive && { label: 'Cognitiva', numeric: true, value: row => row.cognitive, cell: row => measured(row.cognitive, limits.cognitive) },
    summary.nesting && { label: 'Aninhamento', numeric: true, value: row => row.nesting, cell: row => measured(row.nesting, limits.nesting) },
    summary.nesting && { label: 'Ponto mais fundo', numeric: true, value: row => row.deepestLine, cell: row => (row.deepestLine ? `linha ${row.deepestLine}` : '—') },
  ].filter(Boolean);

  return [
    section(
      'Distribuição',
      'Quantas funções há em cada faixa. A linha tracejada marca o limite configurado.',
      h('div', { class: 'columns' }, charts.map(([title, key]) =>
        distributionChart(title, key, functions, summary[key].buckets, limits[key]))),
    ),
    section(
      'Funções mais complexas',
      'Clique no nome de uma coluna para reordenar.',
      table(functionColumns, functions, { sort: summary.cognitive ? functionColumns.findIndex(it => it.label === 'Cognitiva') : 2 }),
    ),
    section(
      'Por arquivo',
      null,
      table(
        [
          { label: 'Arquivo', value: row => row.path, cell: row => path(row.path) },
          { label: 'Funções', numeric: true, value: row => row.functions.length },
          ...charts.flatMap(([, key, label]) => averageAndMax(label, key)),
        ],
        visibleFiles().filter(file => file.functions.length > 0),
        { sort: 3 },
      ),
    ),
  ];
}

// Arquitetura

let dependentsByFile;

function dependentsOf(file) {
  if (!dependentsByFile) {
    dependentsByFile = new Map();
    for (const { path: from, coupling } of DATA.files) {
      for (const to of coupling?.dependencies ?? []) {
        if (!dependentsByFile.has(to)) dependentsByFile.set(to, []);
        dependentsByFile.get(to).push(from);
      }
    }
  }
  return dependentsByFile.get(file) ?? [];
}

function cycles() {
  const visible = DATA.cycles.filter(group => group.modules.some(matches));
  const description = 'Módulos que dependem uns dos outros, direta ou indiretamente. Imports sob demanda não formam ciclos.';
  if (visible.length === 0) return section('Dependências circulares', description, empty('Nenhum ciclo encontrado.'));
  return section(
    'Dependências circulares',
    description,
    panel(h('div', { class: 'stack' }, visible.map(group => {
      const isDirect = group.cycles.every(cycle => cycle.length <= 2);
      const list = h('ol');
      const show = count => {
        list.replaceChildren(...group.cycles.slice(0, count).map(cycle =>
          h('li', null, [...cycle, cycle[0]].flatMap((module, index) => [
            index > 0 && h('span', { class: 'arrow' }, '→'),
            moduleLink(module),
          ]))));
      };
      show(3);
      const hidden = group.cycles.length - 3;
      return h(
        'div',
        { class: 'cycle padded' },
        h('div', { class: 'cycle-head' },
          h('h3', null, plural(group.modules.length, 'módulo', 'módulos')),
          h('span', { class: 'tag' }, isDirect ? 'direto' : 'indireto'),
          group.typeOnly && h('span', { class: 'tag' }, 'só entre tipos'),
          group.truncated && h('span', { class: 'tag' }, 'lista parcial de ciclos')),
        list,
        hidden > 0 && h('p', null, h('button', {
          type: 'button',
          class: 'quiet',
          onclick: event => { show(group.cycles.length); event.target.remove(); },
        }, `Mostrar mais ${plural(hidden, 'ciclo', 'ciclos')}`)),
      );
    }))),
  );
}

function selectModule(module) {
  state.module = module;
  const explorer = document.getElementById('explorer');
  explorer?.replaceChildren(...explorerContent(module));
  explorer?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
}

function explorerContent(module) {
  const { coupling, lines: lineCount } = FILES.get(module);
  const side = (title, modules, message) =>
    h('div', null,
      h('h3', null, title),
      modules.length === 0
        ? h('p', { class: 'muted' }, message)
        : h('ul', null, modules.map(other => h('li', null, moduleLink(other)))));
  return [
    side(`Usado por ${plural(coupling.afferent, 'módulo', 'módulos')}`, dependentsOf(module), 'Nenhum módulo do projeto o importa.'),
    h('div', { class: 'focus' },
      h('p', null, path(module)),
      h('dl', null,
        h('dt', null, 'Ca, acoplamento aferente'), h('dd', null, integer.format(coupling.afferent)),
        h('dt', null, 'Ce, acoplamento eferente'), h('dd', null, integer.format(coupling.efferent)),
        h('dt', null, 'Instabilidade'), h('dd', null, coupling.instability === undefined ? '—' : ratio.format(coupling.instability)),
        h('dt', null, 'Linhas'), h('dd', null, integer.format(lineCount)))),
    side(`Depende de ${plural(coupling.efferent, 'módulo', 'módulos')}`, coupling.dependencies, 'Não importa nada do projeto.'),
  ];
}

/** Agrupa os módulos por diretório, no menor nível que separe o projeto em partes. */
function directories(files) {
  const MAX_GROUPS = 14;
  const groupAt = depth => file => file.split('/').slice(0, -1).slice(0, depth).join('/') || '(raiz)';
  let depth = 1;
  let sizes = countBy(files, file => groupAt(depth)(file.path));
  while (sizes.size < 4 && depth < 6) {
    depth += 1;
    sizes = countBy(files, file => groupAt(depth)(file.path));
  }
  const kept = new Set([...sizes].sort((a, b) => b[1] - a[1]).slice(0, MAX_GROUPS).map(([name]) => name));
  return file => {
    const group = groupAt(depth)(file);
    return kept.has(group) ? group : '(outros)';
  };
}

function directoryMatrix(files) {
  const groupOf = directories(files);
  const counts = new Map();
  const groups = new Set();
  for (const file of files) {
    const from = groupOf(file.path);
    groups.add(from);
    for (const to of file.coupling.dependencies) {
      if (!matches(to)) continue;
      const key = `${from}\n${groupOf(to)}`;
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
  }
  // Os grupos sem nome próprio, `(raiz)` e `(outros)`, ficam no fim.
  const names = [...groups].sort((a, b) => a.startsWith('(') - b.startsWith('(') || (a < b ? -1 : 1));
  if (names.length < 2) return null;
  const between = [...counts].filter(([key]) => { const [from, to] = key.split('\n'); return from !== to; });
  const highest = Math.max(1, ...between.map(([, count]) => count));

  // O prefixo comum a todos os diretórios só repetiria a mesma informação.
  const real = names.filter(name => !name.startsWith('('));
  let shared = real[0]?.split('/').slice(0, -1) ?? [];
  for (const name of real) {
    const parts = name.split('/');
    shared = shared.filter((part, index) => shared.slice(0, index + 1).every((it, at) => it === parts[at]) && index < parts.length - 1);
  }
  const prefix = shared.length ? `${shared.join('/')}/` : '';
  const short = name => (name.startsWith('(') ? name : name.slice(prefix.length));

  return section(
    'Relações entre diretórios',
    `Quantas dependências saem do diretório da linha para o da coluna.${prefix ? ` Dentro de ${prefix}.` : ''} Valores dos dois lados da diagonal indicam diretórios que dependem um do outro.`,
    panel(h('div', { class: 'scroll padded' }, h(
      'table',
      { class: 'matrix' },
      h('thead', null, h('tr', null, h('td'), names.map(name => h('th', { scope: 'col' }, h('span', null, short(name)))))),
      h('tbody', null, names.map(from => h(
        'tr',
        null,
        h('th', { scope: 'row' }, short(from)),
        names.map(to => {
          const count = counts.get(`${from}\n${to}`) ?? 0;
          if (from === to) return h('td', { class: 'own', title: 'Dependências internas' }, count || '');
          if (count === 0) return h('td');
          const step = Math.max(1, Math.ceil(Math.sqrt(count / highest) * 6));
          return withTip(
            h('td', { class: `s${step}`, tabindex: 0 }, integer.format(count)),
            plural(count, 'dependência', 'dependências'),
            `de ${from} para ${to}`,
          );
        }),
      ))),
    ))),
  );
}

function architecture() {
  const { summary, limits } = DATA;
  const content = [];
  if (summary.circularDependencies) content.push(cycles());

  if (summary.coupling) {
    const modules = visibleFiles();
    if (modules.length > 0) {
      const degree = file => file.coupling.afferent + file.coupling.efferent;
      const isVisible = state.module && matches(state.module);
      const focus = isVisible ? state.module : modules.reduce((a, b) => (degree(b) > degree(a) ? b : a)).path;
      content.push(
        section(
          'Relações entre módulos',
          'Clique em um módulo para navegar pelas dependências dele.',
          h('div', { class: 'panel explorer', id: 'explorer' }, explorerContent(focus)),
        ),
        directoryMatrix(modules),
      );
    }
    content.push(section(
      'Acoplamento por módulo',
      'Ca conta quem depende do módulo; Ce, de quem ele depende. Instabilidade é Ce / (Ca + Ce): perto de 0, muitos dependem dele; perto de 1, ele depende de muitos.',
      table(
        [
          { label: 'Módulo', value: row => row.path, cell: row => moduleLink(row.path) },
          { label: 'Ca', numeric: true, value: row => row.coupling.afferent },
          { label: 'Ce', numeric: true, value: row => row.coupling.efferent, cell: row => measured(row.coupling.efferent, limits.efferentCoupling) },
          { label: 'Instabilidade', numeric: true, value: row => row.coupling.instability, cell: row => (row.coupling.instability === undefined ? '—' : ratio.format(row.coupling.instability)) },
          { label: 'Linhas', numeric: true, value: row => row.lines, cell: row => integer.format(row.lines) },
        ],
        modules,
        { sort: 1, empty: 'Nenhum módulo corresponde aos filtros.' },
      ),
    ));
  }

  if (summary.cbo || summary.lcom4) {
    content.push(section(
      'Coesão e acoplamento por classe',
      'CBO conta as classes e os módulos de que a classe depende. LCOM4 conta os grupos de métodos que não compartilham estado: 1 é uma classe coesa.',
      table(
        [
          { label: 'Classe', value: row => row.name, cell: row => h('code', null, row.name) },
          { label: 'Local', value: row => row.file, cell: row => path(row.file, row.line) },
          summary.cbo && { label: 'CBO', numeric: true, value: row => row.cbo, cell: row => measured(row.cbo, limits.cbo) },
          summary.lcom4 && { label: 'LCOM4', numeric: true, value: row => row.lcom4, cell: row => measured(row.lcom4, limits.lcom4) },
          summary.cbo && { label: 'Depende de', value: row => row.dependencies?.length, cell: row => h('span', { class: 'muted' }, row.dependencies?.join(', ') || '—') },
          summary.lcom4 && { label: 'Grupos de métodos', value: row => row.methodGroups?.length, cell: row => h('span', { class: 'muted' }, row.methodGroups?.length > 1 ? row.methodGroups.map(group => `{${group.join(', ')}}`).join(' ') : '—') },
        ].filter(Boolean),
        visibleClasses(),
        { sort: 2, empty: 'Nenhuma classe corresponde aos filtros.' },
      ),
    ));
  }
  const withClasses = visibleFiles().filter(file => file.cbo);
  if (withClasses.length > 0) {
    content.push(section('CBO por arquivo', null, table(
      [
        { label: 'Arquivo', value: row => row.path, cell: row => path(row.path) },
        { label: 'Classes', numeric: true, value: row => row.classes.length },
        ...averageAndMax('CBO', 'cbo'),
      ],
      withClasses,
      { sort: 3 },
    )));
  }
  return content.length ? content : [empty('Nenhuma métrica de arquitetura foi calculada nesta execução.')];
}

// Duplicação

function duplication() {
  const { summary } = DATA;
  if (!summary.duplication) return [empty('A duplicação não foi calculada nesta execução.')];
  const blocks = DATA.duplicatedBlocks
    .map((block, index) => ({ ...block, code: DATA.blockCode[index] }))
    .filter(block => block.occurrences.some(range => matches(range.file)));
  const files = visibleFiles().filter(file => file.duplicatedLines !== undefined);
  const duplicated = files.reduce((sum, file) => sum + file.duplicatedLines, 0);
  const total = files.reduce((sum, file) => sum + file.lines, 0);
  const affected = files.filter(file => file.duplicatedLines > 0);
  const tile = (label, value, detail) =>
    h('div', { class: 'panel card' },
      h('span', { class: 'card-label' }, label),
      h('span', { class: 'card-value' }, value),
      h('span', { class: 'card-detail' }, detail));

  let shown = PAGE_SIZE;
  const list = h('div', { class: 'stack' });
  const more = h('div', { class: 'more' });
  const showBlocks = () => {
    list.replaceChildren(...blocks.slice(0, shown).map(block => h(
      'details',
      null,
      h('summary', null,
        h('strong', null, plural(block.lines, 'linha', 'linhas')),
        h('span', null, `em ${block.occurrences.length} lugares`),
        h('span', { class: 'muted' }, `${integer.format(block.tokens)} tokens`),
        h('span', { class: 'path muted' }, [...new Set(block.occurrences.map(range => fileName(range.file)))].slice(0, 4).join(', '))),
      h('div', { class: 'detail' },
        h('ul', null, block.occurrences.map(range => h('li', null, path(range.file, lines(range))))),
        block.code && h('pre', null, block.code, block.occurrences[0].endLine - block.occurrences[0].line >= 30 && '\n…')),
    )));
    more.hidden = shown >= blocks.length;
    more.replaceChildren(
      h('button', { type: 'button', class: 'quiet', onclick: () => { shown += PAGE_SIZE; showBlocks(); } }, 'Mostrar mais'),
      `${integer.format(Math.min(shown, blocks.length))} de ${integer.format(blocks.length)}`,
    );
  };
  showBlocks();

  return [
    section('Código duplicado', 'Trechos iguais ignorando formatação, comentários, literais e nomes de variáveis locais.',
      h('div', { class: 'cards' },
        tile('Linhas duplicadas', percent(total ? (duplicated * 100) / total : 0), `${integer.format(duplicated)} de ${plural(total, 'linha', 'linhas')}`),
        tile('Blocos', integer.format(blocks.length), 'trechos repetidos'),
        tile('Arquivos envolvidos', integer.format(affected.length), `de ${integer.format(files.length)} comparados`))),
    section('Blocos duplicados', 'Do maior impacto para o menor. Abra um bloco para ver onde ele se repete.',
      blocks.length ? panel(list, more) : empty('Nenhum bloco duplicado.')),
    affected.length > 0 && section('Por arquivo', null, table(
      [
        { label: 'Arquivo', value: row => row.path, cell: row => path(row.path) },
        { label: 'Linhas duplicadas', numeric: true, value: row => row.duplicatedLines, cell: row => integer.format(row.duplicatedLines) },
        { label: 'Do arquivo', numeric: true, value: row => row.duplicatedLines / row.lines, cell: row => percent((row.duplicatedLines * 100) / row.lines) },
      ],
      affected,
      { sort: 1 },
    )),
  ];
}

// Findings

function findings() {
  const order = Object.fromEntries(SEVERITY_ORDER.map((id, index) => [id, index]));
  const visible = DATA.issues
    .map((issue, index) => ({ issue, code: DATA.issueCode[index] }))
    .filter(({ issue }) =>
      (matches(issue.file) || (issue.related ?? []).some(range => matches(range.file))) &&
      (!state.severity || issue.severity === state.severity) &&
      (!state.rule || issue.rule === state.rule) &&
      (!state.metric || RULES.get(issue.rule).metrics.includes(state.metric)))
    .sort((a, b) => order[a.issue.severity] - order[b.issue.severity]);
  if (visible.length === 0) {
    return [empty(DATA.issues.length ? 'Nenhuma ocorrência corresponde aos filtros.' : 'Nenhuma ocorrência encontrada.')];
  }

  const counts = countBy(visible, ({ issue }) => issue.severity);
  let shown = PAGE_SIZE;
  const list = h('div', { class: 'stack' });
  const more = h('div', { class: 'more' });
  const show = () => {
    list.append(...visible.slice(list.childElementCount, shown).map(issueItem));
    more.hidden = shown >= visible.length;
    more.replaceChildren(
      h('button', { type: 'button', class: 'quiet', onclick: () => { shown += PAGE_SIZE * 2; show(); } }, 'Mostrar mais'),
      `${integer.format(Math.min(shown, visible.length))} de ${integer.format(visible.length)}`,
    );
  };
  show();
  return [
    section(
      plural(visible.length, 'ocorrência', 'ocorrências'),
      SEVERITY_ORDER.filter(id => counts.has(id)).map(id => `${integer.format(counts.get(id))} ${counts.get(id) === 1 ? SEVERITIES[id].label.toLowerCase() : SEVERITIES[id].plural}`).join(', '),
      panel(list, more),
    ),
  ];
}

function issueItem({ issue, code }) {
  const severity = SEVERITIES[issue.severity];
  const rule = RULES.get(issue.rule);
  return h(
    'article',
    { class: 'issue' },
    status(severity.icon, severity.label),
    h('div', { class: 'issue-body' },
      h('div', { class: 'issue-head' },
        h('div', { class: 'issue-title' },
          h('h3', { title: rule.description }, rule.title),
          h('span', { class: 'tag' }, issue.rule),
          issue.confidence === 'suspect' && h('span', { class: 'tag', title: 'A análise estática não garante: pode haver uso que ela não enxerga.' }, 'suspeita')),
        path(issue.file, `${issue.line}:${issue.column}`)),
      h('p', null, rich(issue.message)),
      code && h('pre', null, code),
      issue.related?.length > 0 && h('p', { class: 'muted' }, 'Também em ', issue.related.slice(0, 6).flatMap((range, index) => [
        index > 0 && ', ',
        path(range.file, range.endLine > 1 ? lines(range) : null),
      ]), issue.related.length > 6 && ` e mais ${issue.related.length - 6}`),
      issue.suggestion && h('p', { class: 'muted' }, rich(issue.suggestion))),
  );
}

// Navegação

const VIEWS = {
  resumo: { render: overview, filters: false },
  complexidade: { render: complexity, filters: true },
  arquitetura: { render: architecture, filters: true },
  duplicacao: { render: duplication, filters: true },
  findings: { render: findings, filters: true },
};

function currentView() {
  const name = location.hash.slice(1);
  return VIEWS[name] ? name : 'resumo';
}

function render() {
  const name = currentView();
  tip.hidden = true;
  for (const link of document.querySelectorAll('#tabs a')) {
    if (link.hash === `#${name}`) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  document.getElementById('filters').hidden = !VIEWS[name].filters;
  for (const label of document.querySelectorAll('[data-for]')) label.hidden = label.dataset.for !== name;
  document.getElementById('view').replaceChildren(...VIEWS[name].render().filter(Boolean));
}

function start() {
  const { analysis, project, summary, tool } = DATA;
  document.getElementById('project').textContent = project;
  document.getElementById('tool').textContent = `${tool.name} ${tool.version}`;
  const date = new Date(analysis.date).toLocaleString('pt-BR', { dateStyle: 'long', timeStyle: 'short' });
  const tests = summary.testFiles ? `, ${integer.format(summary.testFiles)} de teste` : '';
  document.getElementById('run').textContent = [
    date,
    `${plural(summary.files, 'arquivo analisado', 'arquivos analisados')}${tests}`,
    `${plural(summary.codeLines, 'linha de código', 'linhas de código')}`,
    DATA.parseErrors.length ? plural(DATA.parseErrors.length, 'erro de parsing', 'erros de parsing') : 'nenhum erro de parsing',
    `análise em ${duration(analysis.durationMs)}`,
  ].join(' · ');

  const theme = document.getElementById('theme');
  const isDark = () =>
    (document.documentElement.dataset.theme ?? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light')) === 'dark';
  const labelTheme = () => { theme.textContent = isDark() ? 'Tema claro' : 'Tema escuro'; };
  theme.addEventListener('click', () => {
    document.documentElement.dataset.theme = isDark() ? 'light' : 'dark';
    labelTheme();
  });
  labelTheme();

  let pending;
  filterInputs.file.addEventListener('input', event => {
    state.file = event.target.value.trim();
    clearTimeout(pending);
    pending = setTimeout(render, 120);
  });
  for (const name of ['metric', 'severity', 'rule', 'scope']) {
    filterInputs[name].addEventListener('change', event => {
      state[name] = event.target.value;
      syncFilters();
      render();
    });
  }
  const form = document.getElementById('filters');
  form.addEventListener('submit', event => event.preventDefault());
  form.addEventListener('reset', event => {
    event.preventDefault();
    filterBy({ file: '', metric: '', severity: '', rule: '', scope: '' });
  });
  addEventListener('hashchange', () => {
    render();
    scrollTo({ top: 0 });
  });
  syncFilters();
  render();
}

start();
