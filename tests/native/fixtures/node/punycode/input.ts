import punycode, { decode, encode, toASCII, toUnicode, ucs2 } from 'node:punycode';

export function main(): void {
  for (const text of ['mañana', '☃-⌘', 'abc', '他们为什么不说中文', 'büch🐎er', '']) {
    const encoded = encode(text);
    console.log(encoded, decode(encoded) === text);
  }
  console.log(toASCII('mañana.com'), toASCII('джумла@джpумлатест.bрфa'), toUnicode('xn--maana-pta.com'));
  console.log(toUnicode('xn--ls8h。la'), ucs2.decode('a🐎'), ucs2.encode([0x61, 0x1f40e]), punycode.version);
  for (const bad of ['ü-a', '!', 'a-99999999999']) {
    try {
      console.log(decode(bad));
    } catch (error) {
      console.log((error as Error).name, (error as Error).message);
    }
  }
}
