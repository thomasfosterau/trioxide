import * as sys from 'node:sys';
import * as util from 'node:util';
import * as types from 'node:util/types';

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    const { code, message, name } = error as NodeJS.ErrnoException;
    console.log(name, code, message);
  }
}

function parsing(): void {
  const options = {
    file: { type: 'string', short: 'f' },
    verbose: { type: 'boolean', short: 'v' },
    include: { type: 'string', short: 'I', multiple: true },
    level: { type: 'string', default: '3' },
    color: { type: 'boolean', default: true },
  } as const;
  const parse = (args: string[], more: object = {}) =>
    attempt(() => util.parseArgs({ args, options, allowPositionals: true, ...more } as never));
  parse(['-vf', 'a.txt', '--include=x', '-Iy', 'rest', '--', '--not', '-v']);
  parse(['--no-color', '--no-verbose'], { allowNegative: true });
  parse(['-vfz', '--level', '-1'], { tokens: true, strict: false });
  parse(['-fabc', '--file=q', 'p', '--', 'r'], { tokens: true });
  parse(['--unknown']);
  parse(['--unknown'], { allowPositionals: false });
  parse(['--file']);
  parse(['--verbose=1']);
  parse(['-f', '-v']);
  parse(['--file', '--verbose']);
  parse(['stray'], { allowPositionals: false });
  parse(['-', '-x', '--=y', '--a=b=c'], { strict: false });
  attempt(() => util.parseArgs({ args: [], options: { a: { type: 'number' } } } as never));
  attempt(() => util.parseArgs({ args: [], options: { a: { type: 'string', short: 'ab' } } }));
  attempt(() => util.parseArgs({ args: 'x' } as never));
}

function kinds(): void {
  const values: Record<string, unknown> = {
    fake: Object.create(Map.prototype),
    map: new Map(),
    set: new Set(),
    iterator: new Map().keys(),
    members: new Set().values(),
    weak: new WeakSet(),
    date: new Date(),
    error: new TypeError('x'),
    boxed: Object(1n),
    text: Object('s'),
    symbol: Object(Symbol.iterator),
    bytes: new Uint8Array(1),
    floats: new Float64Array(1),
    view: new DataView(new ArrayBuffer(1)),
    shared: new SharedArrayBuffer(1),
    proxy: new Proxy(new Map(), {}),
    async: async () => {},
    generator: function* () {},
    asyncGenerator: async function* () {},
    running: (function* () {})(),
    promise: Promise.resolve(),
    arguments: (function (..._rest: unknown[]) {
      return arguments;
    })(1),
    nothing: null,
  };
  for (const [name, value] of Object.entries(values)) {
    const holds = Object.entries(util.types)
      .filter(([, check]) => (check as (value: unknown) => boolean)(value))
      .map(([check]) => check);
    console.log(name, holds.sort().join(' '));
  }
  console.log(types.isMap(values.map), types.isUint8Array(values.bytes), Object.keys(util.types).length);
}

function equality(): void {
  const equal = util.isDeepStrictEqual;
  const loop = () => {
    const own: Record<string, unknown> = { a: 1 };
    own.self = own;
    return own;
  };
  console.log(
    equal({ a: [1, { b: 2 }] }, { a: [1, { b: 2 }] }),
    equal([1, , 3], [1, undefined, 3]),
    equal(NaN, NaN),
    equal(0, -0),
    equal(1, '1'),
    equal(new Set([{ a: 1 }, 2]), new Set([2, { a: 1 }])),
    equal(new Map([[{ k: 1 }, 1]]), new Map([[{ k: 1 }, 2]])),
    equal(new Date(1), new Date(1)),
    equal(/a/g, /a/),
    equal(loop(), loop()),
    equal(new Error('a'), new Error('b')),
    equal(Object(1), Object(2)),
    equal(new Uint8Array([1]), new Uint8Array([1])),
    equal({ [Symbol.for('x')]: 1 }, { [Symbol.for('x')]: 2 }),
    equal(Object.create(null), {}),
    equal([1], { 0: 1, length: 1 }),
  );
}

function media(): void {
  attempt(() => new util.MIMEType('Text/HTML; charset=UTF-8; q="a\\"b;c" ;x; =1;charset=again').toString());
  const type = new util.MIMEType('application/json');
  type.params.set('version', '1 2');
  type.params.set('empty', '');
  type.subtype = 'LD+json';
  console.log(`${type}`, type.essence, JSON.stringify({ type }), [...type.params], type.params.get('none'));
  type.params.delete('empty');
  console.log(type.params.has('empty'), `${type.params}`);
  attempt(() => new util.MIMEType('nothing'));
  attempt(() => new util.MIMEType('a b/c'));
  attempt(() => new util.MIMEType('a/'));
  attempt(() => type.params.set('é', '1'));
  attempt(() => type.params.set('a', '\u0100'));
  attempt(() => (type.type = '/'));
}

export function main(): void {
  parsing();
  kinds();
  equality();
  media();
  const plain = { validateStream: false };
  console.log(JSON.stringify(util.styleText('red', 'a', plain)));
  console.log(JSON.stringify(util.styleText(['bold', 'underline'], `x${util.styleText('dim', 'y', plain)}z`, plain)));
  console.log(JSON.stringify(util.styleText('none', 'a', plain)), util.inspect.colors.red, util.inspect.styles.number);
  attempt(() => util.styleText('nope' as never, 'a'));
  attempt(() => util.styleText('red', 1 as never));
  console.log(util.getSystemErrorName(-2), util.getSystemErrorMap().get(-13), util.getSystemErrorName(-999));
  attempt(() => util.getSystemErrorName(1));
  console.log(util.getSystemErrorMap().size, (util as never as { getSystemErrorMessage: Function }).getSystemErrorMessage(-2));
  console.log(util.toUSVString('a\ud800'), sys.inspect({ a: 1 }));
  attempt(() => util.parseEnv('A=1\n#c\nexport B = "x\\ny" # z\nC=\'q w\'#\n\nD=un quoted # c\nE=`a\nb`\nF\nG="open\n=x'));
  const { diff } = util as never as { diff: (a: unknown, b: unknown) => unknown };
  console.log(diff('abcd', 'axcd'), diff(['a', 'b'], ['b', 'c']), diff('a', 'a'));
  attempt(() => diff([1], ['a']));
  const log = util.debuglog('fixture');
  log('hidden %d', 1);
  console.log(log.enabled, util.debug === util.debuglog);
  attempt(() => util.formatWithOptions(1 as never, 'a'));
}
