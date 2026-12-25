import querystring, { parse, stringify, unescapeBuffer } from 'node:querystring';

export function main(): void {
  for (const text of [
    'a=1&b=2&a=3&a=4',
    'a=%20b+c&d=%zz&%41=%E2%82%AC',
    '&&a&=b&c=&=',
    'a=b=c&d==',
    'bad=%E2%82&ok=1',
    '__proto__=1&toString=2',
    'x=%',
    '',
  ]) {
    console.log(text, parse(text));
  }
  console.log(parse('a:1;b:2;;c', ';', ':'), parse('a::1&&b::2', '&&', '::'));
  console.log(parse('a=1&b=2&c=3', null as never, null as never, { maxKeys: 2 }), parse(undefined as never));
  console.log(Object.keys(parse(Array.from({ length: 1200 }, (_, i) => `k${i}`).join('&'))).length);
  console.log(Object.keys(parse(Array.from({ length: 1200 }, (_, i) => `k${i}`).join('&'), '&', '=', { maxKeys: 0 })).length);
  console.log(parse('a=x+y', '&', '=', { decodeURIComponent: (text: string) => `<${text}>` }));
  console.log(parse('a=x', '&', '=', { decodeURIComponent: () => { throw new Error('no'); } }));

  console.log(stringify({ a: 'b c', d: ['1', 2, true, null, 10n], e: [], 'é&': '€=', f: NaN, g: 1e21, h: { x: 1 } }));
  console.log(stringify({ a: 1, b: 'x y' }, ';', ':'), stringify('text' as never), stringify({ a: "!'()*-._~" }));
  console.log(stringify({ a: 'b' }, '&', '=', { encodeURIComponent: (text: string) => text.toUpperCase() }));
  try {
    stringify({ a: '\ud800' });
  } catch (error) {
    console.log((error as NodeJS.ErrnoException).name, (error as NodeJS.ErrnoException).code, (error as Error).message);
  }
  console.log(querystring.escape('a b&é'), querystring.escape(5 as never), querystring.unescape('%41%zz'));
  console.log(unescapeBuffer('a%20%4', ), querystring.encode === stringify, querystring.decode === parse);
  querystring.escape = (text: string) => `[${text}]`;
  querystring.unescape = (text: string) => `(${text})`;
  console.log(stringify({ a: 1 }), parse('a=b'));
}
