// The parts of Node's modules that only some programs have: a program is only compiled with those
// it names somewhere (`OPTIONAL` in `trioxide_translate`), and they add themselves here.

import { codedError } from 'internal/errors';

const parts = { __proto__: null };

/** Node's modules that something in the program requires, for `process.getBuiltinModule` */
export const builtInModules = new Map();

export function provide(name, part) {
  parts[name] = part;
}

export const provided = (name) => parts[name];

export function required(name, api) {
  if (!(name in parts)) {
    throw codedError(
      Error,
      'ERR_METHOD_NOT_IMPLEMENTED',
      `Compiled programs only have ${api} if they name it in their source`,
    );
  }
  return parts[name];
}
