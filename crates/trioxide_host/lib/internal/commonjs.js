// CommonJS modules. The compiler makes an ES module of each file, which gives its code to `define`
// as the function that Node would wrap it in. `require` runs that once it's needed, so this is what
// decides the order.

import { checkString, codedError, invalidArgumentValue } from 'internal/errors';
import { builtInModules as builtIn } from 'internal/optional';
import { begin_with_ticks } from 'native:async_context';
import { dirname, isAbsolute, resolve } from 'path';

/** The files of the program by their paths: the code of each, or the exports of an ES module */
const files = new Map();
/** What each file requires with constant specifiers */
const links = new Map();

const PUBLIC = [
  '_http_agent', '_http_client', '_http_common', '_http_incoming', '_http_outgoing', '_http_server',
  '_stream_duplex', '_stream_passthrough', '_stream_readable', '_stream_transform', '_stream_wrap',
  '_stream_writable', '_tls_common', '_tls_wrap', 'assert', 'assert/strict', 'async_hooks', 'buffer',
  'child_process', 'cluster', 'console', 'constants', 'crypto', 'dgram', 'diagnostics_channel', 'dns',
  'dns/promises', 'domain', 'events', 'fs', 'fs/promises', 'http', 'http2', 'https', 'inspector',
  'inspector/promises', 'module', 'net', 'os', 'path', 'path/posix', 'path/win32', 'perf_hooks', 'process',
  'punycode', 'querystring', 'readline', 'readline/promises', 'repl', 'stream', 'stream/consumers',
  'stream/promises', 'stream/web', 'string_decoder', 'sys', 'timers', 'timers/promises', 'tls', 'trace_events',
  'tty', 'url', 'util', 'util/types', 'v8', 'vm', 'wasi', 'worker_threads', 'zlib',
];
/** Those that are only found with `node:` */
const PREFIXED = ['sea', 'sqlite', 'test', 'test/reporters'];

export function isBuiltin(name) {
  if (typeof name !== 'string') return false;
  if (!name.startsWith('node:')) return PUBLIC.includes(name);
  const own = name.slice(5);
  return PUBLIC.includes(own) || PREFIXED.includes(own);
}

const parents = new WeakMap();

export function Module(id = '', parent) {
  this.id = id;
  this.path = dirname(id);
  this.exports = {};
  parents.set(this, parent);
  adopt(parent, this);
  this.filename = null;
  this.loaded = false;
  this.children = [];
}

function adopt(parent, child) {
  const children = parent?.children;
  if (children && !children.includes(child)) children.push(child);
}

Module.builtinModules = PUBLIC;
Module.isBuiltin = isBuiltin;
Module._cache = { __proto__: null };
Module.Module = Module;
Module._extensions = {
  __proto__: null,
  '.js'(module, filename) {
    run(module, files.get(filename));
  },
  '.json'(module, filename) {
    run(module, files.get(filename));
  },
};

function run(module, file) {
  if (file.exports) {
    const exports = file.exports();
    module.exports = Object.hasOwn(exports, 'module.exports') ? exports['module.exports'] : exports;
    return;
  }
  const { filename } = file;
  const require = makeRequire(module);
  Reflect.apply(file.code, module.exports, [module.exports, require, module, filename, dirname(filename)]);
}

let main;

export function makeRequire(module) {
  const require = function require(path) {
    return module.require(path);
  };
  const resolvePath = function resolve(request, options) {
    checkString(request, 'request');
    return Module._resolveFilename(request, module, false, options);
  };
  resolvePath.paths = function paths(request) {
    checkString(request, 'request');
    return lookupPaths(request, module);
  };
  require.resolve = resolvePath;
  require.main = main;
  require.extensions = Module._extensions;
  require.cache = Module._cache;
  return require;
}

Object.defineProperty(Module.prototype, 'parent', {
  configurable: true,
  enumerable: false,
  get() {
    return parents.get(this);
  },
  set(value) {
    parents.set(this, value);
  },
});

function place(module, filename) {
  module.filename = filename;
  module.paths = nodeModulePaths(dirname(filename));
}

Module.prototype.load = function load(filename) {
  place(this, filename);
  const extension = /\.[^./]+$/.exec(filename)?.[0];
  (Module._extensions[extension] ?? Module._extensions['.js'])(this, filename);
  this.loaded = true;
};

Module.prototype.require = function (id) {
  checkString(id, 'id');
  if (id === '') throw invalidArgumentValue('id', id, 'must be a non-empty string');
  return Module._load(id, this, false);
};

function nodeModulePaths(from) {
  const paths = [];
  for (let directory = resolve(from); ; directory = dirname(directory)) {
    if (!directory.endsWith('/node_modules')) {
      paths.push(directory === '/' ? '/node_modules' : `${directory}/node_modules`);
    }
    if (directory === dirname(directory)) return paths;
  }
}

const isRelative = (request) => /^\.\.?(\/|$)/.test(request);

function lookupPaths(request, parent) {
  if (isBuiltin(request)) return null;
  if (isRelative(request)) return [parent?.filename ? dirname(parent.filename) : '.'];
  return parent?.paths ?? [];
}

const ENDINGS = [
  '', '.js', '.json', '.cjs', '.mjs', '.ts', '.cts', '.mts', '.tsx', '.jsx',
  '/index.js', '/index.json', '/index.cjs', '/index.ts', '/index.cts', '/index.tsx',
];

/** The file of the program that a path means, if there is one */
function findFile(path) {
  for (const ending of ENDINGS) {
    if (files.has(path + ending)) return path + ending;
  }
  // What programs call `a.js` may have been `a.ts`.
  const script = /\.([cm]?)js$/.exec(path);
  if (!script) return undefined;
  const typed = `${path.slice(0, script.index)}.${script[1]}ts`;
  return files.has(typed) ? typed : undefined;
}

function resolveFrom(request, filename, paths) {
  const linked = links.get(filename)?.(request);
  if (linked) return linked;
  if (isAbsolute(request)) return findFile(resolve(request));
  if (isRelative(request)) return filename === undefined ? undefined : findFile(resolve(dirname(filename), request));
  for (const directory of paths) {
    const found = findFile(`${directory}/${request}`);
    if (found) return found;
    // Which file a package starts with is only known where something requires it by its name.
    for (const link of links.values()) {
      const other = link(request);
      if (other?.startsWith(`${directory}/${request}/`)) return other;
    }
  }
  return undefined;
}

Module._nodeModulePaths = nodeModulePaths;
Module._resolveLookupPaths = lookupPaths;

Module._resolveFilename = function (request, parent, isMain, options) {
  if (isBuiltin(request)) return request;
  let found;
  if (options?.paths) {
    for (const path of options.paths) {
      const from = resolve(path);
      found ??= resolveFrom(request, `${from}/noop.js`, nodeModulePaths(from));
    }
  } else {
    found = resolveFrom(request, parent?.filename ?? undefined, parent?.paths ?? []);
  }
  if (found) return found;
  const requireStack = [];
  for (let cursor = parent; cursor; cursor = parents.get(cursor)) {
    requireStack.push(cursor.filename || cursor.id);
  }
  let message = `Cannot find module '${request}'`;
  if (requireStack.length > 0) message += `\nRequire stack:\n- ${requireStack.join('\n- ')}`;
  const error = new Error(message);
  error.code = 'MODULE_NOT_FOUND';
  error.requireStack = requireStack;
  throw error;
};

function startWith(module) {
  main = module;
  begin_with_ticks();
  // Not by its name, which would bring all of `node:process`.
  globalThis.process.mainModule = module;
  module.id = '.';
}

Module._load = function (request, parent, isMain) {
  const isNamed = request.startsWith('node:');
  const own = builtIn.get(isNamed ? request.slice(5) : request);
  if (own && (isNamed || isBuiltin(request))) return own;
  if (isNamed) throw codedError(Error, 'ERR_UNKNOWN_BUILTIN_MODULE', `No such built-in module: ${request}`);
  const filename = Module._resolveFilename(request, parent, isMain);
  const cached = Module._cache[filename];
  if (cached) {
    adopt(parent, cached);
    return cached.exports;
  }
  if (!files.has(filename)) {
    // A module of Node's that isn't in the program.
    const error = new Error(`Cannot find module '${request}': it isn't part of the compiled program`);
    error.code = 'MODULE_NOT_FOUND';
    throw error;
  }
  const module = new Module(filename, parent);
  if (isMain) startWith(module);
  Module._cache[filename] = module;
  let isDone = false;
  try {
    module.load(filename);
    isDone = true;
  } finally {
    if (!isDone) {
      delete Module._cache[filename];
      const children = parent?.children;
      const index = children?.indexOf(module) ?? -1;
      if (index !== -1) children.splice(index, 1);
    }
  }
  return module.exports;
};

/** Tells what the file at `filename` requires: files, ES modules with their exports, and Node's modules */
export function link(filename, wrapped, modules, names) {
  links.set(filename, (request) => {
    if (Object.hasOwn(wrapped, request)) return wrapped[request]().filename;
    if (Object.hasOwn(modules, request)) return resolve(dirname(filename), modules[request][0]);
    return undefined;
  });
  for (const [path, exports] of Object.values(modules)) {
    const own = resolve(dirname(filename), path);
    if (!files.has(own)) files.set(own, { filename: own, exports });
  }
  for (const [name, get] of Object.entries(names)) {
    const module = get();
    if (module !== undefined) builtIn.set(name, module);
  }
}

/** Registers the code of a file */
export function define(filename, wrapped, modules, names, code) {
  link(filename, wrapped, modules, names);
  const file = { filename, code, exports: undefined };
  files.set(filename, file);
  return file;
}

/** What the file that the program starts with has, if its code is that of an ES module */
export function enter(filename, wrapped, modules, names) {
  link(filename, wrapped, modules, names);
  if (!files.has(filename)) files.set(filename, { filename, code: undefined, exports: undefined });
  const module = new Module(filename, null);
  startWith(module);
  Module._cache[filename] = module;
  place(module, filename);
  return {
    exports: module.exports,
    require: makeRequire(module),
    module,
    __filename: filename,
    __dirname: dirname(filename),
    finish() {
      module.loaded = true;
      return module.exports;
    },
  };
}

/** Runs a file that an ES module imports, or that the program starts with */
export function evaluate(file, isMain) {
  return Module._load(file.filename, isMain ? null : undefined, isMain);
}

/** What an ES module gets for a name that it imports from a file */
export function pick(exports, name) {
  const type = typeof exports;
  if (exports === null || (type !== 'object' && type !== 'function')) return undefined;
  return Object.hasOwn(exports, name) ? exports[name] : undefined;
}
