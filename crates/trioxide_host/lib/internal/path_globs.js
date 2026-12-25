// `path.matchesGlob`, which `node:path` only has in programs that name it.

import { checkString } from 'internal/errors';
import { matchesGlob, parseGlob } from 'internal/glob';
import { provide } from 'internal/optional';

provide('path/globs', (path, pattern, isWindows) => {
  checkString(path, 'path');
  checkString(pattern, 'pattern');
  return matchesGlob(isWindows ? path.replaceAll('\\', '/') : path, parseGlob(pattern, isWindows));
});
