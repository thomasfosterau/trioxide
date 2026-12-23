import { fileURLToPath, pathToFileURL } from 'node:url';

function show(input: string, base?: string): void {
  try {
    const url = new URL(input, base);
    const { href, origin, protocol, username, password, host, hostname, port, pathname, search, hash } = url;
    console.log(JSON.stringify({ href, origin, protocol, username, password, host, hostname, port, pathname, search, hash }));
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    console.log(name, code, message, URL.canParse(input, base));
  }
}

function setting(): void {
  const url = new URL('https://example.com/a?b=1#c');
  url.pathname = '/x y/é';
  url.port = '8080';
  url.hash = '';
  url.host = 'other.org:99';
  url.protocol = 'http';
  url.username = 'me@';
  url.search = 'q=1&q=2';
  console.log(url.href, url.searchParams.getAll('q'));
  url.searchParams.append('r', 'a b&c');
  console.log(url.search, String(url), JSON.stringify({ url }));
  url.searchParams.delete('q');
  url.searchParams.delete('r');
  console.log(url.href);
}

function parameters(): void {
  const params = new URLSearchParams('?b=2&a=1&b=3&c&d=%F0%9F%A6%80+x&%zz=%e');
  console.log([...params], params.size, params.get('c'), params.get('none'), params.has('b', '3'));
  params.sort();
  params.set('b', 'é/~*');
  console.log(params.toString());
  params.forEach((value, key) => console.log(key, value));
  console.log(new URLSearchParams({ x: '1', y: 'two words' }).toString());
  console.log(new URLSearchParams([['x', '1'], ['x', '2']]).toString());
  console.log(new URLSearchParams(new Map([['k', 'v']])).toString());
  console.log(Object.fromEntries(new URLSearchParams('a=1&b=2')));
  try {
    new URLSearchParams([['x']] as never);
  } catch (error) {
    console.log((error as NodeJS.ErrnoException).code, (error as Error).message);
  }
}

export function main(): void {
  show('http://user:pa%20ss@Example.COM:80/a/../b/./c?x=1#frag');
  show('/greet?name=Zo%C3%AB', 'http://localhost:3000/deep/er');
  show('//other/x', 'https://a.b/');
  show('?only=query', 'http://a/b/c');
  show('http://[::1]:3000/');
  show('http://127.1/');
  show('http://bücher.example/ü');
  show('mailto:me@example.com');
  show('file:///tmp/a b.txt');
  show('data:text/plain,hi there');
  show('nonsense');
  show('http://');
  show('/x', 'also nonsense');
  setting();
  parameters();
  console.log(fileURLToPath('file:///tmp/a%20b.txt'), pathToFileURL('/tmp/a b#c?.txt').href);
  console.log(new URL('http://a/?x=1'));
  console.log(new URLSearchParams('a=1&b=2'), new URLSearchParams());
}
