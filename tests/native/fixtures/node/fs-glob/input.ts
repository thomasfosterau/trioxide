// `glob` of node:fs, and `matchesGlob` of node:path.

import fs, { globSync } from 'node:fs';
import { glob } from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const root = fs.realpathSync(fs.mkdtempSync('/tmp/trioxide-fs-glob-'));

function attempt(name: string, run: () => unknown) {
  try {
    console.log(name, run());
  } catch (error: any) {
    console.log(name, error.name, error.code, error.message);
  }
}

const PATTERNS = [
  'a.js', 'missing', '*', '*.js', '**', '**/*.js', '**/b', 'src/**', 'src/**/*.ts', './*.js', './**', '*/', '**/',
  'src/*/', 'src/', '.*', '.hidden/*', '**/.hidden/**', '{a,b}.js', 'src/{lib,test}/*.ts', '[ab].js', '[!a].js', '?.js',
  '!(a).js', '@(a|b).js', '+(a|b).js', 'src/../*.js', 'src/./lib/*', 'link/*', '*/one.ts', '**/deep/**', '**/deep',
  '**/..', 'src/**/..', 'src/lib/deep/../*.ts', '..', '.', '', '{1..3}.txt', '**/*.{js,ts}', '**/lib/**/two.ts',
  'broken', '**/link', '**/**/a.js', 'src//lib/*.ts', 'a.js/', 'a.js/*', '*[.]js', '**/src/**', 'src/lib/{deep/,}*.ts',
];

function matching() {
  const cases: [string, string][] = [
    ['a/b/c.js', '**/*.js'], ['a/b/c.js', 'a/*.js'], ['a/b/c.js', 'a/**'], ['a', 'a/**'], ['.a/b', '**'], ['.a/b', '.a/*'],
    ['a/b/', 'a/b'], ['a/./b', 'a/b'], ['a/c/../b', 'a/b'], ['a-1', 'a-[0-9]'], ['ab', 'a{b,c}'], ['a07', 'a{05..10}'],
    ['foo.ts', '!(*.js)'], ['foo.js', '!(*.js)'], ['aXb', 'a[[:upper:]]b'], ['é', '?'], ['a\\b', 'a/b'], ['/x/y', '/x/*'],
    ['a.test.ts', '*.@(test|spec).ts'], ['{a}', '{a}'], ['[a', '[a'], ['a', ''], ['', ''], ['abab', '+(ab)'],
  ];
  for (const [own, pattern] of cases) {
    console.log(own, pattern, path.matchesGlob(own, pattern), path.win32.matchesGlob(own, pattern));
  }
  attempt('path', () => path.matchesGlob(5 as any, '*'));
  attempt('pattern', () => path.matchesGlob('a', 5 as any));
}

export async function main() {
  process.removeAllListeners('warning');
  for (const own of ['src/lib/deep/er', 'src/test', '.hidden/in', 'empty', 'b']) {
    fs.mkdirSync(path.join(root, own), { recursive: true });
  }
  const files = ['a.js', 'b.js', 'c.ts', '1.txt', '2.txt', '.dot', '.hidden/x.js', '.hidden/in/y.js', 'src/a.js'];
  files.push('src/lib/one.ts', 'src/lib/two.ts', 'src/lib/deep/three.ts', 'src/lib/deep/er/two.ts', 'src/test/one.ts');
  for (const own of files) fs.writeFileSync(path.join(root, own), '');
  fs.symlinkSync('src/lib', path.join(root, 'link'));
  fs.symlinkSync('nowhere', path.join(root, 'broken'));

  for (const pattern of PATTERNS) {
    const found = globSync(pattern, { cwd: root }).sort();
    console.log(JSON.stringify(pattern), found.join(' '));
    const later = [];
    for await (const own of glob(pattern, { cwd: root })) later.push(own);
    if (later.sort().join() !== found.join()) console.log('later', later.join(' '));
  }
  const show = (name: string, options: object, pattern: string | string[] = '**') =>
    attempt(name, () => (globSync(pattern as any, { cwd: root, ...options }) as any[]).map((own) => String(own).replace(root, '<root>')).sort().join(' '));
  show('several', {}, ['*.js', 'b*', 'src/*']);
  show('absolute', {}, [`${root}/*.js`].map((own) => own));
  show('excluding', { exclude: ['src/**', '*.js'] });
  show('excluding a directory', { exclude: ['src'] });
  show('excluding with a function', { exclude: (own: string) => own === 'src' || own.endsWith('.txt') });
  show('excluding nothing', { exclude: undefined }, 'src/*');
  attempt('typed', () =>
    globSync('src/**', { cwd: root, withFileTypes: true })
      .map((own) => [own.name, own.parentPath.replace(root, '<root>'), own.isDirectory(), own.isFile()].join())
      .sort());
  attempt('typed, excluding', () =>
    globSync('*', { cwd: root, withFileTypes: true, exclude: (own: any) => own.isDirectory() } as any)
      .map((own: any) => own.name)
      .sort());
  attempt('cwd', () => globSync('*.js', { cwd: pathToFileURL(root) as any }).sort());
  attempt('no directory', () => globSync('*', { cwd: `${root}/missing` }));

  await new Promise<void>((resolve) => {
    fs.glob('*.js', { cwd: root }, (error, found) => {
      console.log(error, found.sort());
      resolve();
    });
  });
  attempt('pattern', () => globSync(5 as any));
  attempt('patterns', () => globSync(['a', 5] as any));
  attempt('options', () => globSync('a', 5 as any));
  attempt('exclude', () => globSync('a', { exclude: 5 } as any));
  attempt('exclude', () => globSync('a', { exclude: ['a', 5] } as any));
  attempt('callback', () => fs.glob('a', undefined as any));
  await new Promise<void>((resolve) => {
    fs.glob(5 as any, (error: any) => {
      console.log(error.message);
      resolve();
    });
  });
  matching();
  fs.rmSync(root, { recursive: true });
}
