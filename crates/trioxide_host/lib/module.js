// `node:module`, for programs whose modules are all known when they are compiled.

import { Module, isBuiltin, makeRequire } from 'internal/commonjs';
import { invalidArgumentValue } from 'internal/errors';
import { isUrl, pathOf } from 'internal/file_url';
import { provided, required } from 'internal/optional';
import { isAbsolute } from 'path';

const { _cache, _extensions, _load, _nodeModulePaths, _resolveFilename, _resolveLookupPaths, builtinModules } = Module;

const wrapper = ['(function (exports, require, module, __filename, __dirname) { ', '\n});'];
const wrap = (script) => wrapper[0] + script + wrapper[1];
const globalPaths = [];

/** The path of a file that is given as one or as a URL */
function pathOfFile(filename) {
  if (isUrl(filename)) return pathOf(filename);
  if (typeof filename === 'string') {
    if (isAbsolute(filename)) return filename;
    if (filename.startsWith('file:') && URL.canParse(filename)) return pathOf(new URL(filename));
  }
  throw invalidArgumentValue(
    'filename',
    filename,
    'must be a file URL object, file URL string, or absolute path string',
  );
}

function createRequire(filename) {
  let path = pathOfFile(filename);
  // For a directory, as if a file of it asked.
  if (path.endsWith('/')) path += 'noop.js';
  const module = new Module(path);
  module.filename = path;
  module.paths = _nodeModulePaths(module.path);
  return makeRequire(module);
}

const constants = {
  __proto__: null,
  compileCacheStatus: { __proto__: null, FAILED: 0, ENABLED: 1, ALREADY_ENABLED: 2, DISABLED: 3 },
};

/** Compiled programs have no code to keep. */
const enableCompileCache = () => ({ status: constants.compileCacheStatus.DISABLED });
function flushCompileCache() {}
function getCompileCacheDir() {}

function findSourceMap() {}
const support = { __proto__: null, enabled: false, nodeModules: false, generatedCode: false };
const getSourceMapsSupport = () => ({ __proto__: null, ...support });

const SourceMap = provided('module/sourceMap');
const findPackageJSON = (...args) =>
  (provided('module/packageJson') ?? required('module/packageJson', '`findPackageJSON`'))(...args);

Object.assign(Module, {
  SourceMap,
  constants,
  createRequire,
  enableCompileCache,
  findPackageJSON,
  findSourceMap,
  flushCompileCache,
  getCompileCacheDir,
  getSourceMapsSupport,
  globalPaths,
  wrap,
  wrapper,
});

export {
  Module,
  SourceMap,
  _cache,
  _extensions,
  _load,
  _nodeModulePaths,
  _resolveFilename,
  _resolveLookupPaths,
  builtinModules,
  constants,
  createRequire,
  Module as default,
  enableCompileCache,
  findPackageJSON,
  findSourceMap,
  flushCompileCache,
  getCompileCacheDir,
  getSourceMapsSupport,
  globalPaths,
  isBuiltin,
  wrap,
  wrapper,
};
