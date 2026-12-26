// O que os oráculos têm em comum: argumentos, leitura do relatório e resultado final.
'use strict';

const fs = require('node:fs');
const path = require('node:path');

const [modules, root, reportPath] = process.argv.slice(2);
if (!reportPath) {
  console.error('uso: node <oráculo>.js <node_modules> <projeto> <relatório JSON do rsonar>');
  process.exit(2);
}

/** Carrega um pacote do node_modules informado: os oráculos não têm dependências próprias. */
const load = name => require(require.resolve(name, { paths: [modules] }));

const report = JSON.parse(fs.readFileSync(reportPath, 'utf8'));
const read = file => fs.readFileSync(path.join(root, file), 'utf8');
const isTypeScript = file => /\.[mc]?tsx?$/.test(file);

/** Roda uma regra do ESLint em um arquivo e devolve o que ela relatou, em ordem de posição. */
function lint(file, rule) {
  const { Linter } = load('eslint');
  const text = read(file);
  const isTs = isTypeScript(file);
  const isModule = isTs || file.endsWith('.mjs') || /^\s*(import|export)\b/m.test(text);
  const config = {
    files: ['**/*.{js,jsx,mjs,cjs,ts,tsx,mts,cts}'],
    linterOptions: { noInlineConfig: true, reportUnusedDisableDirectives: 'off' },
    languageOptions: {
      ecmaVersion: 'latest',
      sourceType: isModule ? 'module' : 'commonjs',
      parserOptions: { ecmaFeatures: { jsx: !isTs || file.endsWith('x') } },
      ...(isTs && { parser: load('@typescript-eslint/parser') }),
    },
    plugins: { oracle: { rules: { rule: { meta: { schema: [] }, create: rule } } } },
    rules: { 'oracle/rule': 'error' },
  };
  const messages = new Linter({ configType: 'flat' })
    .verify(text, [config], { filename: `file${path.extname(file)}` });
  const fatal = messages.find(message => message.fatal);
  if (fatal) throw new Error(`o ESLint não leu ${file}: ${fatal.message}`);
  return messages
    .filter(message => message.ruleId === 'oracle/rule')
    .sort((a, b) => a.line - b.line || a.column - b.column)
    .map(({ message }) => JSON.parse(message));
}

/** Mostra as divergências e termina com código 1 se houver alguma. */
function finish(compared, divergences) {
  console.log(`${compared}: ${divergences.length} divergências`);
  for (const line of divergences.slice(0, 20)) console.log(`  ${line}`);
  process.exitCode = divergences.length > 0 ? 1 : 0;
}

module.exports = { load, report, root, read, isTypeScript, lint, finish };
