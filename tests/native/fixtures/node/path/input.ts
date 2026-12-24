// node:path: every function on odd paths, for POSIX and Windows.

import path, { join, posix, win32 } from 'node:path';
import * as namespace from 'path';
import posixModule from 'node:path/posix';

const INPUTS = [
  '', '.', '..', '/', '//', '/a', 'a/b/c.txt', '/a/../b//./c/', '.bashrc', 'a.', '..a', '...', '/..',
  'c:\\x\\..\\y.z', 'c:', 'D:/x', '\\\\srv\\share\\d', '//srv/share', '\\\\?\\c:\\a', 'CON', 'con:x', 'a:b', 'a/b\\c',
  'x.tar.gz/',
];

/** Prints what a call throws. */
function fails(call: () => unknown) {
  try {
    call();
  } catch (error) {
    console.log(String(error), (error as { code: string }).code);
  }
}

export function main() {
  for (const kind of [posix, win32]) {
    // Without a drive Node leaves out a separator on Windows.
    const root = kind === posix ? '/r' : 'c:\\r';
    for (const a of INPUTS) {
      console.log(a, kind.normalize(a), kind.dirname(a), kind.basename(a), kind.basename(a, '.txt'));
      console.log(kind.extname(a), kind.isAbsolute(a), kind.parse(a), kind.format(kind.parse(a)));
      console.log(kind.toNamespacedPath(kind.resolve(root, a)));
      for (const b of INPUTS) {
        console.log(kind.join(a, b), kind.resolve(root, a, b), kind.relative(kind.resolve(root, a), kind.resolve(root, b)));
      }
    }
    console.log(kind.join(), kind.sep, kind.delimiter, kind.posix === posix, kind.win32 === win32);
  }
  console.log(join('a', '..', 'b'), path === posix, posixModule === posix, namespace.default === path);
  console.log(path.resolve('x') === `${process.cwd()}/x`, path.relative('', 'a/b'), path.resolve() === process.cwd());
  console.log(path.format({ name: 'a', ext: 'b' }), path.format({ dir: '/', root: '/', base: 'q' }));

  fails(() => join('a', 1 as never));
  fails(() => path.resolve('a', null as never));
  fails(() => path.basename('a', 2 as never));
  fails(() => path.format(null as never));
  fails(() => path.relative({} as never, 'a'));
}
