// Compara as medidas por função (complexidade ciclomática, complexidade cognitiva e aninhamento) com
// implementações independentes, escritas sobre a AST do ESLint a partir das definições em
// docs/metricas.md, sem olhar o código em Rust.
'use strict';

const { report, lint, finish } = require('./common');

const LOOPS = new Set([
  'ForStatement', 'ForInStatement', 'ForOfStatement', 'WhileStatement', 'DoWhileStatement',
]);
const isFunction = node => /Function(Declaration|Expression)$/.test(node.type) && node.body;
const isJsx = node => node.type === 'JSXElement' || node.type === 'JSXFragment';

/** Devolve uma função que visita os filhos de um nó, sejam quais forem. */
function visitorOf(context, visit) {
  const keys = context.sourceCode.visitorKeys;
  return (node, ...rest) => {
    for (const key of keys[node.type] ?? []) {
      for (const child of [node[key]].flat()) if (child?.type) visit(child, ...rest);
    }
  };
}

/**
 * As três medidas de cada função. A ciclomática é a regra `complexity` do ESLint 10.4, menos os valores
 * padrão e o encadeamento opcional, que a definição do rsonar deixa de fora.
 */
function measures(context) {
  const stack = [];
  const decide = () => { stack[stack.length - 1] += 1; };
  return {
    onCodePathStart() { stack.push(1); },
    IfStatement: decide,
    ConditionalExpression: decide,
    LogicalExpression: decide,
    ForStatement: decide,
    ForInStatement: decide,
    ForOfStatement: decide,
    WhileStatement: decide,
    DoWhileStatement: decide,
    CatchClause: decide,
    'SwitchCase[test]': decide,
    AssignmentExpression(node) { if (/^(&&|\|\||\?\?)=$/.test(node.operator)) decide(); },
    onCodePathEnd(path, node) {
      const cyclomatic = stack.pop();
      // O módulo e os inicializadores de campos também têm um caminho próprio.
      if (path.origin !== 'function') return;
      const found = { cyclomatic, cognitive: cognitive(context, node), nesting: nesting(context, node) };
      context.report({ node, message: JSON.stringify(found) });
    },
  };
}

function cognitive(context, fn) {
  let total = 0;
  let isRecursive = false;
  const { names, calls } = selfReferences(fn);
  const children = visitorOf(context, visit);

  function visit(node, depth) {
    if (isFunction(node)) {
      findRecursion(node);
      return;
    }
    switch (node.type) {
      case 'IfStatement': {
        const isElseIf = node.parent.type === 'IfStatement' && node.parent.alternate === node;
        total += isElseIf ? 1 : 1 + depth;
        visit(node.test, depth);
        visit(node.consequent, depth + 1);
        if (node.alternate?.type === 'IfStatement') visit(node.alternate, depth);
        else if (node.alternate) {
          total += 1;
          visit(node.alternate, depth + 1);
        }
        return;
      }
      case 'ForStatement': case 'ForInStatement': case 'ForOfStatement':
      case 'WhileStatement': case 'DoWhileStatement':
        total += 1 + depth;
        for (const key of ['init', 'left', 'right', 'test', 'update']) {
          if (node[key]) visit(node[key], depth);
        }
        visit(node.body, depth + 1);
        return;
      case 'SwitchStatement':
        total += 1 + depth;
        visit(node.discriminant, depth);
        for (const item of node.cases) visit(item, depth + 1);
        return;
      case 'CatchClause':
        total += 1 + depth;
        if (node.param) visit(node.param, depth);
        visit(node.body, depth + 1);
        return;
      case 'ConditionalExpression':
        total += 1 + depth;
        visit(node.test, depth);
        visit(node.consequent, depth + 1);
        visit(node.alternate, depth + 1);
        return;
      case 'BreakStatement': case 'ContinueStatement':
        if (node.label) total += 1;
        return;
      case 'JSXExpressionContainer': {
        // `{condição && <Elemento />}` é a forma de escrever um if em JSX.
        let guard = node.expression;
        if (guard.type === 'LogicalExpression' && guard.operator === '&&' && isJsx(guard.right)) {
          while (guard.type === 'LogicalExpression' && guard.operator === '&&') {
            visit(guard.right, depth);
            guard = guard.left;
          }
          visit(guard, depth);
          return;
        }
        break;
      }
      case 'LogicalExpression': {
        const [operators, operands] = [[], []];
        flatten(node, operators, operands);
        operators.forEach((operator, index) => {
          if (operator !== '??' && operator !== operators[index - 1]) total += 1;
        });
        for (const operand of operands) visit(operand, depth);
        return;
      }
      case 'CallExpression':
        if (calls(node)) isRecursive = true;
        break;
    }
    children(node, depth);
  }

  // Uma chamada feita de dentro de um callback também é recursão direta.
  function findRecursion(inner) {
    const search = visitorOf(context, node => {
      if (node.type === 'CallExpression' && calls(node)) isRecursive = true;
      const own = node.id?.name ?? (node.parent.type === 'VariableDeclarator' && node.parent.id.name);
      if (isFunction(node) && names.has(own)) return;
      search(node);
    });
    search(inner);
  }

  children(fn, 0);
  return total + (isRecursive ? 1 : 0);
}

/** Os nomes pelos quais a função se conhece e o teste que reconhece uma chamada a si mesma. */
function selfReferences(fn) {
  const names = new Set();
  let parent = fn.parent;
  while (/^TS(As|Satisfies|NonNull)Expression$/.test(parent.type)) parent = parent.parent;
  if (fn.id) names.add(fn.id.name);
  else if (parent.type === 'VariableDeclarator' && parent.id.type === 'Identifier') names.add(parent.id.name);

  const isMember = /^(Method|Property)Definition$/.test(fn.parent.type) && !fn.parent.computed;
  const member = isMember ? fn.parent.key : null;
  const calls = ({ callee }) =>
    (callee.type === 'Identifier' && names.has(callee.name)) ||
    (member &&
      callee.type === 'MemberExpression' &&
      callee.object.type === 'ThisExpression' &&
      !callee.computed &&
      callee.property.type === member.type &&
      callee.property.name === member.name);
  return { names, calls };
}

function flatten(node, operators, operands) {
  if (node.type !== 'LogicalExpression') {
    operands.push(node);
    return;
  }
  flatten(node.left, operators, operands);
  operators.push(node.operator);
  flatten(node.right, operators, operands);
}

function nesting(context, fn) {
  let deepest = 0;
  const children = visitorOf(context, visit);

  /** As partes de uma estrutura que ficam um nível abaixo dela. */
  function bodies(node) {
    if (isFunction(node)) return context.sourceCode.visitorKeys[node.type].map(key => node[key]).flat();
    if (LOOPS.has(node.type)) return [node.body];
    switch (node.type) {
      case 'IfStatement':
        return [node.consequent, node.alternate?.type === 'IfStatement' ? null : node.alternate];
      case 'SwitchStatement': return node.cases;
      case 'TryStatement': return [node.block, node.handler, node.finalizer];
      default: return null;
    }
  }

  function visit(node, depth) {
    const inside = bodies(node);
    if (inside) deepest = Math.max(deepest, depth + 1);
    for (const key of context.sourceCode.visitorKeys[node.type] ?? []) {
      for (const child of [node[key]].flat()) {
        if (child?.type) visit(child, inside?.includes(child) ? depth + 1 : depth);
      }
    }
  }

  children(fn, 0);
  return deepest;
}

let [files, compared] = [0, 0];
const divergences = [];
for (const file of report.files) {
  if (report.parseErrors.some(error => error.file === file.path)) continue;
  files += 1;
  const expected = lint(file.path, measures);
  const functions = file.functions.filter(entry => entry.kind !== 'module');
  if (functions.length !== expected.length) {
    divergences.push(`${file.path}: ${functions.length} funções no rsonar, ${expected.length} na referência`);
    continue;
  }
  functions.forEach((entry, index) => {
    compared += 1;
    for (const [metric, value] of Object.entries(expected[index])) {
      if (entry[metric] === value) continue;
      divergences.push(`${file.path}:${entry.line} ${entry.name}: ${metric} ${entry[metric]}, referência ${value}`);
    }
  });
}
finish(`${compared} funções em ${files} arquivos`, divergences);
