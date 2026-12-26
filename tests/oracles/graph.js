// Compara o grafo de dependências e os ciclos com o que o compilador TypeScript resolve e emite.
//
// Dependências que só o rsonar encontra são listadas, mas não contam como divergência: ele também liga
// pacotes de um mesmo monorepo e `require` com partes dinâmicas, que o TypeScript não resolve.
'use strict';

const fs = require('node:fs');
const path = require('node:path');

const { load, report, root, read, isTypeScript, finish } = require('./common');

const ts = load('typescript');
const realRoot = fs.realpathSync(root);
const known = new Set(report.files.map(file => file.path));
const options = {
  allowJs: true,
  resolveJsonModule: true,
  target: ts.ScriptTarget.ESNext,
  module: ts.ModuleKind.ESNext,
  moduleResolution: ts.ModuleResolutionKind.Bundler,
  jsx: ts.JsxEmit.Preserve,
};
const cache = ts.createModuleResolutionCache(realRoot, name => name, options);

function resolve(from, specifier) {
  if (!specifier.startsWith('.')) return null;
  const { resolvedModule } = ts.resolveModuleName(specifier, path.join(realRoot, from), options, ts.sys, cache);
  const file = resolvedModule && path.relative(realRoot, resolvedModule.resolvedFileName).replaceAll('\\', '/');
  return known.has(file) ? file : null;
}

/** Uma função chamada no próprio lugar em que é escrita roda durante o carregamento do módulo. */
function isCalledInPlace(node) {
  let callee = node;
  while (ts.isParenthesizedExpression(callee.parent)) callee = callee.parent;
  return ts.isCallExpression(callee.parent) && callee.parent.expression === callee;
}

/** Especificadores carregados junto com o arquivo, sob demanda e só em posição de tipo. */
function specifiers(name, text) {
  const [eager, lazy, types] = [new Set(), new Set(), new Set()];
  const visit = (node, isDeferred) => {
    if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) && node.moduleSpecifier) {
      eager.add(node.moduleSpecifier.text);
    }
    if (ts.isImportEqualsDeclaration(node) && ts.isExternalModuleReference(node.moduleReference)) {
      eager.add(node.moduleReference.expression.text);
    }
    if (ts.isImportTypeNode(node) && ts.isLiteralTypeNode(node.argument)) types.add(node.argument.literal.text);
    if (ts.isCallExpression(node) && node.arguments.length === 1 && ts.isStringLiteralLike(node.arguments[0])) {
      const [{ text: specifier }] = node.arguments;
      const callee = node.expression.getText();
      if (callee === 'require') (isDeferred ? lazy : eager).add(specifier);
      if (callee === 'import' || callee === 'require.resolve') lazy.add(specifier);
    }
    const isInside = isDeferred || (ts.isFunctionLike(node) && !isCalledInPlace(node));
    ts.forEachChild(node, child => visit(child, isInside));
  };
  visit(ts.createSourceFile(name, text, ts.ScriptTarget.ESNext, true), false);
  return { eager, lazy, types };
}

const graphs = { all: new Map(), runtime: new Map(), compile: new Map() };
for (const file of known) {
  const text = read(file);
  const written = specifiers(file, text);
  // O que resta depois da compilação é o que existe em tempo de execução.
  const emitted = isTypeScript(file)
    ? specifiers(
        file.replace(/ts(x?)$/, 'js$1'),
        ts.transpileModule(text, { compilerOptions: options, fileName: file }).outputText,
      )
    : written;
  const targets = (...sets) => {
    const names = sets.flatMap(set => [...set]);
    return new Set(names.map(name => resolve(file, name)).filter(Boolean));
  };
  graphs.all.set(file, targets(written.eager, written.lazy, written.types));
  graphs.runtime.set(file, targets(emitted.eager));
  graphs.compile.set(file, targets(written.eager, written.types));
}

/** Componentes fortemente conectados por alcance mútuo: ineficiente, mas obviamente correto. */
function components(edges) {
  const reach = new Map();
  for (const start of edges.keys()) {
    const seen = new Set();
    const queue = [...edges.get(start)];
    while (queue.length > 0) {
      const next = queue.pop();
      if (seen.has(next)) continue;
      seen.add(next);
      queue.push(...edges.get(next));
    }
    reach.set(start, seen);
  }
  const groups = new Set();
  for (const [start, reached] of reach) {
    if (!reached.has(start)) continue;
    groups.add([...reached].filter(other => reach.get(other).has(start)).sort().join(' '));
  }
  return groups;
}

const divergences = [];
const extra = [];
let dependencies = 0;
for (const { path: file, coupling } of report.files) {
  const [found, expected] = [new Set(coupling.dependencies), graphs.all.get(file)];
  // Importar a si mesmo é um ciclo, mas não é acoplamento.
  expected.delete(file);
  dependencies += found.size;
  for (const to of expected) if (!found.has(to)) divergences.push(`falta ${file} -> ${to}`);
  for (const to of found) if (!expected.has(to)) extra.push(`${file} -> ${to}`);
}

function compareCycles(label, isTypeOnly, expected) {
  const groups = report.cycles.filter(group => Boolean(group.typeOnly) === isTypeOnly);
  const found = new Set(groups.map(group => [...group.modules].sort().join(' ')));
  for (const group of found) if (!expected.has(group)) divergences.push(`${label} a mais: ${group}`);
  for (const group of expected) if (!found.has(group)) divergences.push(`${label} que falta: ${group}`);
  return found.size;
}
const runtime = components(graphs.runtime);
const inRuntime = new Set([...runtime].flatMap(group => group.split(' ')));
const typeOnly = [...components(graphs.compile)]
  .filter(group => !group.split(' ').some(module => inRuntime.has(module)));
const cycles = compareCycles('ciclo', false, runtime);
const typeCycles = compareCycles('ciclo de tipos', true, new Set(typeOnly));

if (extra.length > 0) {
  console.log(`${extra.length} dependências só no rsonar, como ${extra.slice(0, 3).join(', ')}`);
}
finish(`${dependencies} dependências, ${cycles} ciclos e ${typeCycles} ciclos só de tipos`, divergences);
