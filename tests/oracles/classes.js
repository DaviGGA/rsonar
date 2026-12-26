// Compara as medidas por classe (LCOM4 e CBO) com implementações independentes, escritas sobre a AST e
// os escopos do ESLint a partir das definições em docs/metricas.md, sem olhar o código em Rust.
'use strict';

const { report, lint, finish } = require('./common');

const isClass = node => /^Class(Declaration|Expression)$/.test(node.type);
const isPlainFunction = node => /^Function(Declaration|Expression)$/.test(node.type);

/** O nó sem as conversões de tipo em volta. */
function unwrap(node) {
  const isCast = /^TS(As|Satisfies|NonNull)Expression$|^TSTypeAssertion$/;
  while (node && isCast.test(node.type)) node = node.expression;
  return node;
}

/** O nome de um membro, ou `null` se só for conhecido em tempo de execução. */
function memberName(key, isComputed) {
  if (key.type === 'PrivateIdentifier') return `#${key.name}`;
  if (key.type === 'Literal') return String(key.value);
  if (key.type === 'Identifier' && !isComputed) return key.name;
  if (key.type === 'TemplateLiteral' && key.expressions.length === 0) return key.quasis[0].value.cooked;
  return null;
}

/** Métodos de instância, inclusive campos que guardam uma função, com o nome de cada um. */
function instanceMethods(node) {
  const methods = [];
  for (const element of node.body.body) {
    if (element.static) continue;
    const isMethod = element.type === 'MethodDefinition' && element.kind !== 'constructor' && element.value.body;
    const value = element.type === 'PropertyDefinition' ? unwrap(element.value) : null;
    const fn = isMethod ? element.value : /^(Arrow)?FunctionExpression$/.test(value?.type) ? value : null;
    const name = fn && memberName(element.key, element.computed);
    if (name !== null) methods.push([name, fn]);
  }
  return methods;
}

/** Componentes conexos, encontrados por busca no grafo em vez de conjuntos disjuntos. */
function lcom4(node, keys) {
  const methods = instanceMethods(node);
  if (methods.length === 0) return null;

  const edges = new Map();
  const link = (from, to) => {
    for (const [a, b] of [[from, to], [to, from]]) edges.set(a, (edges.get(a) ?? new Set()).add(b));
  };
  for (const [name, fn] of methods) {
    link(name, name);
    for (const member of usedMembers(fn, keys)) link(name, member);
  }

  const seen = new Set();
  let components = 0;
  for (const [name] of methods) {
    if (seen.has(name)) continue;
    components += 1;
    const queue = [name];
    while (queue.length > 0) {
      const next = queue.pop();
      if (seen.has(next)) continue;
      seen.add(next);
      queue.push(...edges.get(next));
    }
  }
  return components;
}

/** Membros que o método acessa pelo próprio `this`, por um apelido dele ou por desestruturação. */
function usedMembers(fn, keys) {
  const members = new Set();
  const aliases = new Set();
  const add = name => { if (name !== null) members.add(name); };

  const isThis = (node, isBound) => {
    const { type, name } = unwrap(node);
    return (type === 'ThisExpression' && isBound) || (type === 'Identifier' && aliases.has(name));
  };
  // `function` e classes aninhadas têm outro `this`; arrows mantêm o do método.
  const walk = (node, isBound) => {
    if (node.type === 'MemberExpression' && isThis(node.object, isBound)) {
      add(memberName(node.property, node.computed));
    }
    if (node.type === 'VariableDeclarator' && node.init && isThis(node.init, isBound)) {
      if (node.id.type === 'Identifier') aliases.add(node.id.name);
      for (const property of node.id.properties ?? []) {
        if (property.type === 'Property') add(memberName(property.key, property.computed));
      }
    }
    children(node, isBound);
  };
  const children = (node, isBound) => {
    for (const key of keys[node.type] ?? []) {
      for (const child of [node[key]].flat()) {
        if (child?.type) walk(child, isBound && !isPlainFunction(child) && !isClass(child));
      }
    }
  };
  children(fn, true);
  return members;
}

const requiredModule = node =>
  node?.type === 'CallExpression' && node.callee.name === 'require' && node.arguments.length === 1
    ? node.arguments[0].value
    : undefined;

/** De onde vem um símbolo: uma classe local, ou um nome de um módulo importado. */
function originOf(variable) {
  const [definition] = variable.defs;
  if (!definition) return null;
  const { node } = definition;
  if (definition.type === 'ImportBinding') {
    if (node.type === 'TSImportEqualsDeclaration') return { module: node.moduleReference.expression?.value, name: '*' };
    const { imported } = node;
    const name = {
      ImportNamespaceSpecifier: '*',
      ImportDefaultSpecifier: 'default',
      ImportSpecifier: imported?.name ?? imported?.value,
    }[node.type];
    return { module: definition.parent.source.value, name };
  }
  const required = definition.type === 'Variable' && node.init ? requiredName(definition.name, node) : null;
  if (required) return required;
  // Uma interface e uma constante podem ter o mesmo nome e ser o mesmo símbolo.
  const isLocalType = variable.defs.some(it => it.type === 'ClassName' || it.node.type === 'TSInterfaceDeclaration');
  return isLocalType ? { local: node } : null;
}

function requiredName(variable, { id, init }) {
  const whole = requiredModule(init);
  if (whole !== undefined && id.type === 'Identifier') return { module: whole, name: '*' };
  if (whole !== undefined && id.type === 'ObjectPattern') {
    const property = id.properties.find(it =>
      it.type === 'Property' && !it.computed && it.key.type === 'Identifier' && [it.value, it.value.left].includes(variable));
    return property ? { module: whole, name: property.key.name } : null;
  }
  const member = init.type === 'MemberExpression' && !init.computed ? requiredModule(init.object) : undefined;
  return member !== undefined && id.type === 'Identifier' ? { module: member, name: init.property.name } : null;
}

/** Se o nó está em uma posição que só uma classe ou um tipo pode ocupar. */
function isTypePosition(node) {
  const { parent } = node;
  switch (parent.type) {
    case 'NewExpression': return parent.callee === node;
    case 'ClassDeclaration': case 'ClassExpression': return parent.superClass === node;
    case 'BinaryExpression': return parent.operator === 'instanceof' && parent.right === node;
    default: return /^TS(ClassImplements|TypeReference|QualifiedName|TypeQuery)$/.test(parent.type);
  }
}

function enclosingClass(node) {
  for (let at = node.parent; at; at = at.parent) if (isClass(at) && !at.declare) return at;
  return null;
}

/** Percorre todas as referências do arquivo e distribui cada uma à classe que a contém. */
function dependenciesByClass({ scopeManager }) {
  const classes = new Map();
  for (const reference of scopeManager.scopes.flatMap(scope => scope.references)) {
    const { identifier: node, resolved } = reference;
    const owner = resolved && enclosingClass(node);
    const origin = owner && originOf(resolved);
    if (!origin) continue;
    if (!classes.has(owner)) classes.set(owner, { types: new Map(), modules: new Set() });
    const { types, modules } = classes.get(owner);
    if (origin.local) {
      if (origin.local !== owner) types.set(origin.local, null);
      continue;
    }

    const { module, name } = origin;
    const { parent } = node;
    const isNamespaceMember = name === '*' && parent.type === 'MemberExpression' && parent.object === node && !parent.computed;
    if (isNamespaceMember && isTypePosition(parent)) types.set(`${module}#${parent.property.name}`, module);
    else if (name === '*' && parent.type === 'TSQualifiedName') types.set(`${module}#${parent.right.name}`, module);
    else if (isTypePosition(node)) types.set(`${module}#${name === '*' ? 'default' : name}`, module);
    else modules.add(module);
  }
  return classes;
}

/** Tipos distintos mais os módulos de que não se usa nenhum tipo. */
function cbo({ types, modules } = { types: new Map(), modules: new Set() }) {
  const covered = new Set(types.values());
  return types.size + [...modules].filter(module => !covered.has(module)).length;
}

function measures(context) {
  const classes = dependenciesByClass(context.sourceCode);
  return {
    'ClassDeclaration, ClassExpression'(node) {
      if (node.declare) return;
      const found = { lcom4: lcom4(node, context.sourceCode.visitorKeys), cbo: cbo(classes.get(node)) };
      context.report({ node, message: JSON.stringify(found) });
    },
  };
}

let compared = 0;
const divergences = [];
for (const file of report.files) {
  if (file.classes.length === 0) continue;
  const expected = lint(file.path, measures);
  if (file.classes.length !== expected.length) {
    divergences.push(`${file.path}: ${file.classes.length} classes no rsonar, ${expected.length} na referência`);
    continue;
  }
  file.classes.forEach((entry, index) => {
    compared += 1;
    for (const [metric, value] of Object.entries(expected[index])) {
      const found = entry[metric] ?? null;
      if (found === value) continue;
      divergences.push(`${file.path}:${entry.line} ${entry.name}: ${metric} ${found}, referência ${value}`);
    }
  });
}
finish(`${compared} classes`, divergences);
