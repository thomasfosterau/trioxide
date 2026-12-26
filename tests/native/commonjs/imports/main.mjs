// ES modules that import CommonJS files: the names they find, and when the files run.
import './first.cjs';
import { order } from './order.mjs';
import './second.cjs';
import whole, { a, b, renamed } from './assigned.cjs';
import * as assigned from './assigned.cjs';
import * as defined from './defined.cjs';
import * as compiled from './compiled.cjs';
import * as star from './star.cjs';
import * as babel from './babel.cjs';
import * as object from './object.cjs';
import * as spread from './spread.cjs';
import * as chosen from './chosen.cjs';
import * as strange from './strange.cjs';
import answer from './value.cjs';
import { required } from './bundled.mjs';
import data from './data.json' with { type: 'json' };
import two, { kind } from 'two';
import { join } from 'two/tools';
import Module, { builtinModules, createRequire, isBuiltin } from 'node:module';
import { fileURLToPath } from 'node:url';
import { dirname, relative } from 'node:path';

console.log(order, globalThis.order);
console.log(a, b, renamed, whole.a === a);
for (const module of [assigned, defined, compiled, star, babel, object, spread, chosen, strange]) {
  console.log(module);
}
whole.a = 'changed';
console.log(a, assigned.a, whole.a);
console.log(required);
console.log(answer, data, two, kind, join('a', 'b'));

const here = dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);
console.log(require('./value.cjs'), require('./only-required.cjs'), require('two').kind);
console.log(require('./assigned.cjs') === whole, require('./data.json') === data, require.main);
console.log(relative(here, require.resolve('two')), require('fs') === require('node:fs'));
console.log(createRequire(`${here}/`)('./value.cjs'));
for (const from of [undefined, '', './relative.js', 'https://example.com/a.js']) {
  try {
    createRequire(from);
  } catch (error) {
    console.log(error.name, error.code, error.message);
  }
}
console.log(builtinModules.length, builtinModules.includes('fs'), builtinModules.includes('node:test'));
console.log(['fs', 'node:fs', 'node:test', 'test', 'nothing', 'fs/promises'].map(isBuiltin));
console.log(Module.Module === Module, Module.wrap('code'), Module._nodeModulePaths('/a/node_modules/b'));
const { default: late, ...names } = await import('./late.cjs');
console.log(late, names);
