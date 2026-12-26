#!/usr/bin/env node
// A program of CommonJS files: when each runs, and what it gets.
'use strict';
const path = require('path');
const { basename } = require('node:path');
const print = console.log;

print('main starts', basename(__filename), path.relative(__dirname, __filename));
print(require.main === module, module.id, module.parent, module.loaded, this === module.exports);
print(typeof require, require.name, arguments.length, new.target);

const counter = require('./counter');
print(counter.next(), require('./counter.js').next(), require('./counter') === counter);

function later() {
  return require('./later');
}
print('before later');
print(later().value, later() === later());

print('cycle', require('./cycle/a').done);
print(require('./data'), require('./data.json') === require('./data'));
print(require('./folder').name, require('./folder/').name, require('./folder/index.js').name);

print(require('./early')(3), require('./replaced'), require('./nothing'));
print(require('./this').own, exports);

for (const name of ['counter', 'later']) print(name, Object.keys(require(`./${name}`)));
print(Object.keys(require.cache).map((file) => path.relative(__dirname, file)));
print(module.children.map((child) => path.relative(__dirname, child.id)));
print(require('./counter').parent === module, path.relative(__dirname, require.resolve('./folder')));

const key = require.resolve('./counter');
delete require.cache[key];
print(require('./counter').next());

for (const request of ['./missing', 'missing-package', '', undefined, 'node:missing']) {
  try {
    require(request);
  } catch (error) {
    const stack = error.requireStack?.map((file) => path.relative(__dirname, file));
    print(error.name, error.code, error.message.split('\n')[0], stack);
  }
}
for (let round = 0; round < 2; round++) {
  try {
    require('./throws');
  } catch (error) {
    print(error.message);
  }
}
print(require.cache[require.resolve('./throws')]);

const module_ = require('./module.mjs');
print(module_, module_.default(), require('./names.mjs'));

// How bundled code requires what bundlers are to leave alone.
print(eval("require")("./counter") === require("./counter"), typeof eval("require"));
print(require('one'), require('one/extra'), require('two').kind, require('@scope/three'));
import('two').then((two) => print(two.kind, two.default.kind));
import('./counter.js').then((own) => print(own.default === require('./counter'), Object.keys(own)));
Promise.resolve().then(() => print('job'));
process.nextTick(() => print('tick, before jobs'));
print('main ends');
return;
print('never');
