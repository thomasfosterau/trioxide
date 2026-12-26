// Patterns that start at the start of the text, `test` of values of any type, and views read at
// indexes that are integers. Nothing here changes a built-in, so they are called directly.

const texts = ['', '-0', '-', '0', '0.5', '.5', 'word', '_x_', 'a1', '\u{1F600}', '\ud83d', 'ſ', 'é'];

const patterns: RegExp[] = [
  /^-?0/,
  /^[a-z_$][\w$]*$/i,
  /^(?:0|[1-9]\d*)$/,
  /^\.?\d/,
  /^-?\d*\.?\d+$/,
  /^$/,
  /^a|0/,
  /^(a|\u{1F600})/u,
  /^[^a-z]/,
  /^\ud83d/,
  /^[\u{1F600}]$/u,
  /^s/iu,
  /^a/m,
];

function tested(pattern: any, text: any): string {
  try {
    return String(pattern.test(text));
  } catch (error) {
    return (error as Error).name;
  }
}

function read(view: any, at: any, little?: any): string {
  try {
    return String(view.getInt32(at, little));
  } catch (error) {
    return (error as Error).name;
  }
}

function mixed(one: any, other: any): string {
  try {
    return String((one ^ other) | 0);
  } catch (error) {
    return (error as Error).name;
  }
}

function hash(bytes: Uint8Array, seed: any): number {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const blocks = Math.floor(bytes.byteLength / 4);
  let state = seed ^ 7;
  for (let block = 0; block < blocks; block++) {
    let word = view.getInt32(block * 4, true);
    word = Math.imul(word, 0xcc9e2d51);
    word = (word << 15) | (word >>> 17);
    state ^= word;
    state = Math.imul((state << 13) | (state >>> 19), 5) + 0xe6546b64;
  }
  return state >>> 0;
}

export function main() {
  const log: unknown[] = [];
  for (const pattern of patterns) log.push(texts.map((text) => (pattern.test(text) ? 1 : 0)).join(''));

  // `^` after a line break needs the whole text searched.
  log.push(tested(/^b/m, 'a\nb'), tested(/^b/, 'a\nb'));

  // A pattern that keeps its place, and one that must match there.
  const global = /a/g;
  log.push(tested(global, 'ba'), global.lastIndex, tested(global, 'ba'), global.lastIndex);
  const first = /^a/g;
  log.push(tested(first, 'aa'), first.lastIndex, tested(first, 'aa'), first.lastIndex);
  const sticky = /b/y;
  sticky.lastIndex = 1;
  log.push(tested(sticky, 'ab'), sticky.lastIndex, tested(sticky, 'ab'), sticky.lastIndex);

  // The argument becomes a String, which may run code or throw.
  log.push(tested(/^null$/, null), tested(/^undefined$/, undefined), tested(/^12$/, 12));
  log.push(tested(/^x/, { toString: () => 'xy' }), tested(/^x/, Symbol('x')));

  // Not patterns.
  log.push(tested({ test: (text: string) => text.length }, 'abc'), tested({}, 'a'), tested(null, 'a'));

  // What the last pattern matched stays readable.
  /^(\w)(\d)/.test('a1');
  /^z/.test('a1');
  const found = /^(\w)-(?<name>\d)?/.exec('b-')!;
  log.push(found.length, found[1], String(found[2]), found.index, String(found.groups!.name));

  const view = new DataView(new Uint8Array([1, 2, 3, 4, 5, 6]).buffer);
  for (const at of [0, 2, 3, -1, 1.5, NaN, '1', undefined, 2 ** 32, 1n]) log.push(read(view, at), read(view, at, true));
  for (let at = -1; at < 4; at++) log.push(read(view, at, at));
  log.push(read(new Uint8Array(4), 0), read({ getInt32: (at: number) => at }, 5));

  // Bit operators with a Number and something else.
  for (const value of [5, 1n, '3', null, undefined, {}, 2 ** 31, -0, 1e300]) log.push(mixed(value, 1), mixed(1, value));
  log.push(mixed(1n, 1n));

  // Finding the method comes before the arguments.
  const order: string[] = [];
  const next = (at: number) => {
    order.push(`at ${at}`);
    return at;
  };
  let missing: any;
  try {
    missing.getInt32(next(1));
  } catch (error) {
    order.push((error as Error).name);
  }
  let other: any = view;
  order.push(String(other.getInt16(((other = null), next(2)))));
  try {
    missing.test(next(3));
  } catch (error) {
    order.push((error as Error).name);
  }
  log.push(order.join());

  const bytes = new Uint8Array(41).map((_, at) => at * 37);
  log.push(hash(bytes, 0), hash(bytes, 'x'), hash(bytes.subarray(3, 20), 2 ** 33 + 9));
  return log.map(String);
}
