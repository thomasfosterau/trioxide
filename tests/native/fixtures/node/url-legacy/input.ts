// The older API of `node:url`, and paths and names in its other functions.

import url from 'node:url';

function show(label: string, run: () => unknown): void {
  try {
    console.log(label, run());
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    console.log(label, name, code, message);
  }
}

const URLS = [
  'http://user:pass@sub.Example.com:8080/p/a/t/h?query=string&a=1&a=2#hash',
  'HTTP://a@b@c/d',
  'http://a@b?@c',
  '//host/path',
  '/path?x=1',
  'path/../other',
  '',
  '  http://spaced.example/a b"c  ',
  'http:\\\\back\\slash?\\kept',
  'mailto:someone@example.com?subject=hi',
  'javascript:alert(\'hello\');',
  'file:///etc/passwd',
  'http://[fe80::1]:81/x',
  'http://münchen.de/ä',
  'http://x.y.com+a/b/c',
  'http://example.com:80:80/',
  'coap:u:p@::1:61616/.well-known/r?n=T#c',
  'http://a.com/\t\nb',
];

const PAIRS = [
  ['/one/two/three', 'four'],
  ['http://example.com/', '/one'],
  ['http://example.com/one', '/two'],
  ['http://a/b/c/d;p?q', '../../../g'],
  ['http://a/b/c/d;p?q', '?y#z'],
  ['http://a/b/c/d;p?q', './g/.'],
  ['http://a/b', 'https:c'],
  ['http://a/b', '//other/x'],
  ['mailto:local1@domain1', 'local2@domain2'],
  ['.', '../../x'],
  ['http://user:pass@a/b', 'http://a/c'],
  ['file:///a/b', 'http://c'],
];

export function main(): void {
  for (const text of URLS) {
    show(JSON.stringify(text), () => url.parse(text));
    show('  with a query', () => url.parse(text, true).query);
    show('  with a host', () => url.parse(text, false, true).href);
  }
  show('forbidden', () => url.parse('http://a\u2100.com/'));
  show('not text', () => url.parse(5 as unknown as string));
  show('same', () => {
    const parsed = url.parse('http://a/');
    return url.parse(parsed as unknown as string) === parsed && parsed instanceof url.Url;
  });
  for (const [from, to] of PAIRS) {
    show(`${from} + ${to}`, () => url.resolve(from, to));
    show('  object', () => (url as unknown as { resolveObject(a: string, b: string): url.Url }).resolveObject(from, to).pathname);
  }
  show('format', () => url.format('http://a.com/x y#z'));
  show('format', () => url.format({ protocol: 'https', hostname: 'a.b', pathname: 'c', query: { d: [1, 2] } }));
  show('unicode', () => url.format(new URL('https://測試.example:81/a?b#c'), { unicode: true, fragment: false }));
  const toBuffer = (url as unknown as { fileURLToPathBuffer(value: string | URL): Buffer }).fileURLToPathBuffer;
  show('buffer', () => toBuffer('file:///caf%C3%A9/%ff'));
  show('buffer', () => toBuffer(new URL('file:///a%2Fb')));
  show('pathToFileURL', () => url.pathToFileURL(5 as unknown as string));
}
