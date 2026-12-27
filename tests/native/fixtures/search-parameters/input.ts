// What `URLSearchParams` reads and writes.
const texts = [
  '', '?', '&', '&&a', '=', '=b', 'a', 'a=', 'a=b', 'a=b=c', 'a&b=&=c&', '?a=1&?b=2', '??a=1',
  'a+b=c+d', 'a%20b=c%2Bd', '%', '%2', '%zz=%4', '%%41', 'a=%e2%82%ac', 'a=%E2%82', 'a=%ff%41&%C3%A9=%c3', 'é=ü', '%61=b&a=%62', 'x=€%20€', '%3D=%26&%26=%3d', 'a=1&a=2&a=1', '\ud83d\ude00=%F0%9F%98%80', '+=+', '%00=%7f', 'a=%EF%BB%BFb',
];
export function main() {
  for (const text of texts) {
    const found = new URLSearchParams(text);
    console.log(JSON.stringify(text), JSON.stringify([...found]), found.toString(), found.size);
  }
  const all = new URLSearchParams();
  for (let code = 0; code < 0x180; code++) all.append(String.fromCharCode(code), `${String.fromCharCode(code)}x`);
  const written = all.toString();
  console.log(written);
  console.log([...new URLSearchParams(written)].every(([name, value], code) => name === String.fromCharCode(code) && value === `${name}x`));
  const names = new URLSearchParams([['é é', '€€'], ['a*b-c.d_e~f', "(g)'!"], ['\ud800', 'x\udc00']]);
  console.log(names.toString(), names.get('é é'));
  names.set('é é', '1'); names.delete('a*b-c.d_e~f');
  console.log(names.toString());
  const url = new URL('https://example.com/a?x=1%202&y=a+b#z');
  url.searchParams.append('n m', 'ö&=');
  console.log(url.href, url.searchParams.get('x'), url.searchParams.get('y'));
}
