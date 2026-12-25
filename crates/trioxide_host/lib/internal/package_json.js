// `findPackageJSON` of node:module. It looks at the disk, as programs read what it finds.

import { statSync } from 'fs';
import { checkString, codedError } from 'internal/errors';
import { isUrl } from 'internal/file_url';
import { provide } from 'internal/optional';
import { dirname, isAbsolute, join } from 'path';
import { fileURLToPath, pathToFileURL } from 'url';

const is = (path, kind) => statSync(path, { throwIfNoEntry: false })?.[kind]() ?? false;

function* parentsOf(path) {
  for (let own = path; ; own = dirname(own)) {
    yield own;
    if (own === dirname(own)) return;
  }
}

function notFound(what, base) {
  return codedError(Error, 'ERR_MODULE_NOT_FOUND', `Cannot find ${what} imported from ${base}`);
}

function ofPackage(specifier, base) {
  const name = /^(?:@[^/]+\/)?[^/]+/.exec(specifier)[0];
  for (const directory of parentsOf(dirname(base))) {
    const found = join(directory, 'node_modules', name, 'package.json');
    if (is(found, 'isFile')) return found;
  }
  throw notFound(`package '${name}'`, base);
}

function findPackageJSON(specifier, base = 'data:') {
  if (arguments.length === 0) {
    throw codedError(TypeError, 'ERR_MISSING_ARGS', 'The "specifier" argument must be specified');
  }
  const wanted = `${specifier}`;
  let from = base;
  if (!isUrl(base)) {
    checkString(base, 'base');
    from = isAbsolute(base) ? pathToFileURL(base) : new URL(base);
  }
  const pathOfBase = () => fileURLToPath(from);
  if (wanted && !/^[./]/.test(wanted) && !URL.canParse(wanted)) return ofPackage(wanted, pathOfBase());
  if (!URL.canParse(wanted, from)) {
    throw codedError(
      TypeError,
      'ERR_UNSUPPORTED_RESOLVE_REQUEST',
      `Failed to resolve module specifier "${wanted}" from "${from}": Invalid relative URL or base scheme is not hierarchical.`,
    );
  }
  const target = fileURLToPath(new URL(wanted, from));
  if (!is(target, 'isFile') && !is(target, 'isDirectory')) throw notFound(`module '${target}'`, pathOfBase());
  const start = is(target, 'isDirectory') && target.endsWith('/') ? target : dirname(target);
  for (const directory of parentsOf(start)) {
    const found = join(directory, 'package.json');
    if (is(found, 'isFile')) return found;
  }
  return undefined;
}

provide('module/packageJson', findPackageJSON);
