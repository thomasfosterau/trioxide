// The parts of node:fs that only some programs have: a program is only compiled with those that
// it names somewhere (`OPTIONAL` in `trioxide_translate`), and they add themselves here.

import { codedError } from 'internal/errors';

const parts = { __proto__: null };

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
