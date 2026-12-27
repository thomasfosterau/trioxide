import buffer, { Buffer as Imported, constants, isAscii, isUtf8, SlowBuffer, transcode } from 'node:buffer';
import { inspect } from 'node:util';

type Any = any;

function attempt(label: string, run: () => unknown): void {
  try {
    console.log(label, run());
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    console.log(label, name, code, message);
  }
}

const OFFSETS: Any[] = [undefined, 0, 1, 2.5, -1, 9, 100, NaN, Infinity, '1', null];
const VALUES: Any[] = [0, 1, 255, 256, -1, -129, 32768, 1.9, -1.5, NaN, Infinity, '7', undefined, null, {}, 2 ** 40, 2 ** 48];
const BIGS: Any[] = [0n, -1n, 2n ** 63n, 2n ** 64n, -(2n ** 63n), -(2n ** 63n) - 1n, 5, -5, undefined, '3'];

function numbers(): void {
  const names = Object.keys(Buffer.prototype).filter((name) => /^(read|write)/.test(name));
  console.log(names.length, names.sort().join());
  const bytes = Buffer.from('f1e2d3c4b5a6978877', 'hex');
  for (const name of names) {
    const own = bytes as Any;
    const isSized = /Int[LB]E$/.test(name);
    console.log(name, own[name].name, own[name].length);
    if (name.startsWith('read')) {
      for (const offset of OFFSETS) {
        if (!isSized) attempt(`${name} ${offset}`, () => own[name](offset));
      }
      for (const size of [1, 2, 3, 4, 5, 6, 0, 7, 1.5, '2', undefined]) {
        if (isSized) attempt(`${name} ${size}`, () => `${own[name](1, size)} ${own[name](-1, size)}`);
      }
      if (isSized) attempt(name, () => own[name](undefined, 2));
      continue;
    }
    for (const value of name.includes('Big') ? BIGS : VALUES) {
      const into = Buffer.alloc(10) as Any;
      const sizes = isSized ? [1, 2, 3, 4, 5, 6] : [undefined];
      for (const size of sizes) {
        attempt(`${name} ${String(value)} ${size}`, () => `${into[name](value, 1, size)} ${into.toString('hex')}`);
      }
    }
    for (const offset of OFFSETS) {
      const into = Buffer.alloc(4) as Any;
      attempt(`${name} at ${offset}`, () => into[name](name.includes('Big') ? 1n : 1, offset, 3));
    }
  }
}

function searching(): void {
  const text = Buffer.from('abcabcabc');
  const wide = Buffer.from('abcabcabc', 'utf16le');
  const needles: Any[] = ['abc', 'c', '', 'cab', 'zz', 98, 98.7, -158, Buffer.from('bc'), new Uint8Array(0), {}, undefined];
  const offsets: Any[] = [undefined, 0, 1, 4, 8, 9, 20, -1, -4, -20, 2.7, NaN, null, {}, '3', 'hex', 2 ** 40];
  for (const needle of needles) {
    for (const offset of offsets) {
      const label = `${typeof needle} ${String(needle)} ${String(offset)}`;
      attempt(`${label} first`, () => text.indexOf(needle, offset));
      attempt(`${label} last`, () => text.lastIndexOf(needle, offset));
      attempt(`${label} wide`, () => [wide.indexOf(needle, offset, 'utf16le'), wide.lastIndexOf(needle, offset, 'utf16le')].join());
    }
  }
  attempt('latin1', () => Buffer.from('caf\xe9', 'latin1').indexOf('\xe9', 0, 'latin1'));
  attempt('includes', () => text.includes('bca', 2));
  attempt('unknown', () => text.indexOf('a', 0, 'nope' as Any));
}

function changing(): void {
  const fills: Any[][] = [
    ['ab'], ['ab', 1], ['ab', 1, 5], ['6162', 'hex'], ['6162', 2, 'hex'], ['6162', 1, 4, 'hex'], [''], ['zz', 'hex'],
    [7], [7, 2, 4], [257.9], [-1], ['é'], ['é', 0, 5, 'latin1'], [Buffer.from('xyz')], [new Uint8Array(0)], [true], [null], [{}],
    ['a', 0, 5, 'nope'], ['a', 0, 5, 5], ['a', -1], ['a', 0, 99], ['a', 3, 2], ['a', 'nope'], [1, '1'],
  ];
  for (const own of fills) attempt(`fill ${inspect(own)}`, () => (Buffer.alloc(8) as Any).fill(...own));
  const writes: Any[][] = [
    ['hey'], ['hey', 1], ['hey', 1, 1], ['686579', 'hex'], ['686579', 1, 'hex'], ['686579', 1, 2, 'hex'], ['hey', 9],
    ['hey', 7, 5], ['hey', 0, 9], ['hey', 1.5], ['hey', '1'], [5], [5, 1], ['hey', 0, 3, 'nope'], ['hey', undefined, 1],
    ['€€€', 0, 5], ['ab', 0, 3, 'utf16le'], ['hey', null], ['aGV5', 0, 2, 'base64'],
  ];
  for (const own of writes) {
    const into = Buffer.alloc(8);
    attempt(`write ${inspect(own)}`, () => `${(into as Any).write(...own)} ${into.toString('hex')}`);
  }
  const source = Buffer.from('0123456789');
  const copies: Any[][] = [
    [], [2], [2, 3], [2, 3, 5], [20], [-1], [0, -1], [0, 11], [0, 10], [0, 0, -1], [0, 0, 99], [1.7, 2.2, '5'], [NaN], [null, 4, 2],
  ];
  for (const own of copies) {
    const into = Buffer.alloc(6);
    attempt(`copy ${inspect(own)}`, () => `${(source as Any).copy(into, ...own)} ${into.toString('hex')}`);
  }
  attempt('copy to words', () => {
    const words = new Uint32Array(2);
    return [source.copy(words as Any, 1), words];
  });
  attempt('copy to nothing', () => source.copy({} as Any));
  console.log(source.copy(source, 2, 0, 5), source.toString());
  for (const size of [2, 4, 8]) {
    attempt(`swap ${size}`, () => (Buffer.from('0123456789abcdef') as Any)[`swap${size * 8}`]().toString());
    attempt(`swap ${size}`, () => (Buffer.from('abc') as Any)[`swap${size * 8}`]());
  }
}

function parts(): void {
  const own = Buffer.from('hello world');
  const ranges: Any[][] = [[], [1], [1, 4], [-5], [-5, -2], [4, 1], [0, 99], [1.9, 3.9], ['2', '4'], [NaN], [null, 3], [undefined, 3], [99]];
  for (const range of ranges) {
    const slice = (own as Any).slice(...range);
    const part = (own as Any).subarray(...range);
    console.log(range, slice.toString(), part.toString(), part.byteOffset - own.byteOffset, (own as Any).toString('utf8', ...range));
  }
  console.log(own.subarray(2).subarray(1).toString(), own.subarray(2).parent === own.buffer, own.subarray(2).offset - own.byteOffset);
  const compares: Any[][] = [[], [0], [0, 3], [1, 3, 1, 3], [3, 1], [0, 3, 3, 1], [3, 1, 3, 1], [-1], [0, 99], [0, 3, 0, 99]];
  for (const range of compares) attempt(`compare ${range}`, () => (own as Any).compare(Buffer.from('help'), ...range));
  attempt('compare', () => own.compare('x' as Any));
  attempt('equals', () => [own.equals(Buffer.from(own)), own.equals(new Uint8Array(3)), own.equals(own)]);
  attempt('equals', () => own.equals('x' as Any));
  attempt('toString', () => own.toString('nope' as Any));
  attempt('toString', () => own.toString(null as Any));
  attempt('toString', () => own.toString(undefined, 6));
}

function sources(): void {
  const { buffer: memory } = new Uint8Array([1, 2, 3, 4, 5]);
  const all: Any[][] = [
    [memory], [memory, 2], [memory, 2, 2], [memory, 9], [memory, 2, 9], [memory, 2, -4], [memory, NaN], [memory, '1', '2'],
    [[1, 2.5, -1, 300, '7', 'x', null]], [{ length: 3, 0: 1, 2: 5 }], [{ length: 'x' }], [{ length: -1 }], [{ type: 'Buffer', data: [1, 2] }],
    [{ type: 'Buffer', data: 'x' }], [new String('boxed')], [{ valueOf: () => 'value' }], [{ valueOf: () => [1, 2] }],
    [{ [Symbol.toPrimitive]: () => 'primitive' }], [{ [Symbol.toPrimitive]: () => 5 }], [new Uint16Array([1, 256, 300])],
    [new DataView(memory)], [{}], [() => 1], [true], [Symbol('a')], [undefined], [5n], ['6162', 'hex'], ['ab', ''], ['ab', 5],
    ['ab', 'nope'], [new SharedArrayBuffer(3)], [new Date(0)], [new Map()], [Buffer.from('copy')], [{ buffer: memory }],
  ];
  for (const own of all) attempt(`from ${inspect(own)}`, () => (Buffer as Any).from(...own));
  const views: Any[][] = [
    [new Uint16Array([1, 2, 3])], [new Uint16Array([1, 2, 3]), 1], [new Uint16Array([1, 2, 3]), 1, 1], [new Uint8Array(0)],
    [new Uint8Array(3), 5], [new Uint8Array(3), -1], [new Uint8Array(3), 0, 1.5], [new DataView(memory)], [[1]],
  ];
  for (const own of views) attempt(`copyBytesFrom ${inspect(own)}`, () => (Buffer as Any).copyBytesFrom(...own));
  const allocations: Any[][] = [[3], [3, 1], [3, 'ab'], [4, '6162', 'hex'], [0, 'a'], [2, ''], [2, Buffer.alloc(0)], [-1], [NaN], ['3'], [2.7], [3, 'a', 'nope']];
  for (const own of allocations) attempt(`alloc ${inspect(own)}`, () => (Buffer as Any).alloc(...own));
  attempt('unsafe', () => [Buffer.allocUnsafe(4).length, Buffer.allocUnsafeSlow(5).length, SlowBuffer(6).length]);
  attempt('unsafe', () => Buffer.allocUnsafe(-4));
  attempt('of', () => (Buffer as Any).of(1, '2', 300, NaN));
  const lists: Any[][] = [
    [[]], [[Buffer.from('ab'), new Uint8Array(1)]], [[Buffer.from('ab')], 1], [[Buffer.from('ab')], 4], [[], 5], ['ab'], [[1]],
    [['ab']], [[null]], [[Buffer.from('ab')], -1], [[Buffer.from('ab')], 'x'],
  ];
  for (const own of lists) attempt(`concat ${inspect(own)}`, () => (Buffer as Any).concat(...own));
  for (const own of ['a', 'é', '€🦀', '', 'YWI=', 'YQ==', '\ud800']) {
    for (const encoding of ['utf8', 'latin1', 'ucs2', 'hex', 'base64', 'base64url', 'nope', '', undefined, null] as Any[]) {
      attempt(`byteLength ${own} ${encoding}`, () => Buffer.byteLength(own, encoding));
    }
  }
  attempt('byteLength', () => [Buffer.byteLength(memory), Buffer.byteLength(new DataView(memory, 1)), Buffer.byteLength(new Uint16Array(3))]);
  attempt('byteLength', () => Buffer.byteLength(5 as Any));
  attempt('old', () => [(Buffer as Any)(3), new (Buffer as Any)('ab'), new (Buffer as Any)([1, 2])]);
  attempt('old', () => (Buffer as Any)(3, 'utf8'));
}

function showing(): void {
  const long = Buffer.alloc(60, 1);
  console.log(long, Buffer.alloc(51), Buffer.alloc(0));
  buffer.INSPECT_MAX_BYTES = 3;
  console.log(long, buffer.INSPECT_MAX_BYTES);
  attempt('INSPECT_MAX_BYTES', () => (buffer.INSPECT_MAX_BYTES = 'x' as Any));
  attempt('INSPECT_MAX_BYTES', () => (buffer.INSPECT_MAX_BYTES = -1));
  buffer.INSPECT_MAX_BYTES = 50;
  const own = Object.assign(Buffer.from('ab'), { name: 'x', nested: { a: [1] } });
  console.log(own, inspect(own, { showHidden: true }), Object.assign(Buffer.alloc(0), { a: 1 }));
  const named = Object.defineProperty(Buffer.alloc(2), 'constructor', { value: class Named {} });
  console.log((named as Any).inspect(), JSON.stringify(own), own.toJSON());
}

function shapes(): void {
  const text = Buffer.from('ab');
  console.log(Buffer.name, Buffer.length, Imported === Buffer, Object.getPrototypeOf(Buffer) === Uint8Array);
  console.log(Object.keys(Buffer), Buffer.poolSize, (Buffer as Any)[Symbol.species].name);
  console.log(Object.keys(Buffer.prototype).length, text.constructor === Buffer, Object.prototype.toString.call(text));
  console.log(text.map((byte) => byte + 1) instanceof Buffer, text.filter(Boolean), Buffer.isBuffer(Object.create(text)));
  console.log(Buffer.isBuffer(new Uint8Array(1)), Buffer.isBuffer(null), Buffer.isBuffer(Buffer.prototype));
  for (const name of ['copy', 'toString', 'toLocaleString', 'write', 'fill', 'subarray', 'slice', 'utf8Slice', 'parent']) {
    const property = Object.getOwnPropertyDescriptor(Buffer.prototype, name)!;
    console.log(name, property.enumerable, property.configurable, property.writable, property.value?.name);
  }
  console.log(constants, Object.keys(buffer).sort(), text.parent === text.buffer, Object.create({ __proto__: Buffer.prototype }) instanceof Buffer);
  console.log(isUtf8(Buffer.from('é')), isUtf8(new Uint8Array([0xc3])), isAscii(Buffer.from('é')), isAscii(new ArrayBuffer(2)));
  attempt('isUtf8', () => isUtf8('x' as Any));
  attempt('isAscii', () => isAscii(new DataView(new ArrayBuffer(1)) as Any));
  for (const [from, to] of [['utf8', 'latin1'], ['utf8', 'ascii'], ['utf8', 'ucs2'], ['latin1', 'utf8'], ['ucs2', 'utf8'], ['ascii', 'latin1'], ['utf8', 'hex'], ['utf8', 'nope']] as Any[]) {
    attempt(`transcode ${from} ${to}`, () => transcode(Buffer.from('a€é🦀'), from, to));
  }
  attempt('transcode', () => transcode('x' as Any, 'utf8', 'latin1'));
  const patched = Buffer.prototype as Any;
  const { indexOf, subarray } = patched;
  patched.indexOf = () => 7;
  patched.subarray = function own(this: Buffer, ...range: Any[]) {
    return subarray.call(this, ...range).reverse();
  };
  console.log(text.includes('zz'), text.slice(0, 2).toString());
  Object.assign(patched, { indexOf, subarray });
}

export function main(): void {
  numbers();
  searching();
  changing();
  parts();
  sources();
  showing();
  shapes();
}
