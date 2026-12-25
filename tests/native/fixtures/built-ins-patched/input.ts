// What built-ins look up themselves, before and after the program changes it. Each part puts
// back what it changed.

const log: string[] = [];
const flush = () => console.log(log.splice(0).join(' '));

function regexps() {
  const text = 'a1b22c333';
  const run = () => [
    text.replace(/\d+/g, '<$&>'), text.replace(/\d/, '#'), text.replace(/([a-z])(\d)/g, '$2$1$$'),
    text.replace(/(?<letter>[a-z])(\d+)/g, '$<letter>'), text.replace(/x*/g, '-'),
    text.replace(/(\d)(x)?/g, (...all) => all.slice(0, 4).join('|')),
    text.replace(/(?<n>\d+)/g, (...all) => JSON.stringify(all.at(-1))),
    text.match(/\d+/g), text.match(/z/g), text.match(/(\d)\d/), text.split(/\d+/), text.split(/(\d)/),
    text.split(/\d+/, 2), text.split(/(?:)/), ''.split(/x/), ''.split(/(?:)/), text.search(/2/), /b/.test(text),
    'é1ü2'.replace(/\d/g, 'é'), '😀a😀'.replace(/(?:)/gu, '-'), '😀a😀'.replace(/(?:)/g, '-').length, '😀a'.split(/(?:)/u),
    'aXbxc'.split(/x/i), 'a\nb'.match(/^b$/m), 'aBc'.replace(/b/i, (it) => it.toUpperCase() + it),
  ];
  const results = run();
  const statics = [RegExp.$1, RegExp.lastMatch, RegExp['$`'], RegExp["$'"], RegExp.input];
  console.log(results, statics);
  const sticky = /\d/gy;
  console.log(text.replace(sticky, '#'), '12a3'.replace(sticky, '#'), sticky.lastIndex, '12a3'.match(sticky), 'a1'.split(/\d/y));
  const global = /\d/g;
  global.lastIndex = 5;
  console.log(text.replace(global, '#'), global.lastIndex);
  global.lastIndex = 5;
  console.log(global.test(text), global.lastIndex, global.exec(text)?.index, text.match(global), global.lastIndex);
  const strange: any = /\d/g;
  strange.lastIndex = { valueOf: () => (log.push('lastIndex'), 3) };
  console.log(strange.exec(text).index, strange.lastIndex);
  flush();
  const frozen = Object.freeze(/\d/g);
  for (const use of [() => frozen.test(text), () => text.replace(frozen, '#'), () => text.match(frozen)]) {
    try {
      console.log(use());
    } catch (error) {
      console.log((error as Error).name);
    }
  }
  // Own properties and subclasses.
  const own: any = /\d/g;
  own.exec = function (this: RegExp, it: string) {
    log.push('exec');
    return RegExp.prototype.exec.call(this, it);
  };
  console.log(text.replace(own, '#'), text.match(own), own.test(text));
  flush();
  class Loud extends RegExp {
    exec(it: string) {
      log.push(`loud${this.lastIndex}`);
      return super.exec(it);
    }
  }
  console.log(text.replace(new Loud('\\d', 'g'), '#'), text.split(new Loud('\\d')), new Loud('c').test(text));
  flush();
  // The prototype.
  const original = Object.getOwnPropertyDescriptors(RegExp.prototype);
  for (const name of ['exec', 'global'] as const) {
    const { value, get } = original[name] as PropertyDescriptor;
    const patched = function (this: unknown, ...rest: unknown[]) {
      log.push(name);
      return (value ?? get).apply(this, rest);
    };
    Object.defineProperty(RegExp.prototype, name, { ...original[name], ...(value ? { value: patched } : { get: patched }) });
    console.log(text.replace(/\d/g, '#'), text.match(/\d/g)?.length, text.split(/\d/).length, /\d/.test(text));
    flush();
    Object.defineProperty(RegExp.prototype, name, original[name]);
  }
  const species = Object.getOwnPropertyDescriptor(RegExp, Symbol.species)!;
  Object.defineProperty(RegExp, Symbol.species, { get: () => (log.push('species'), RegExp), configurable: true });
  console.log(text.split(/\d/));
  flush();
  Object.defineProperty(RegExp, Symbol.species, species);
  console.log(text.split(/\d/).length, text.replace(/\d/g, '#'));
}

function json() {
  const shared = { b: 1, a: 'x"y', c: undefined, d: () => 1, e: null, f: [1, , undefined, 'é\u2028\ud800'], 2: 'two', 1: 'one' };
  const hidden = Object.defineProperty({ shown: 1 }, 'hidden', { value: 2, enumerable: false });
  const symbols = { [Symbol('s')]: 1, plain: NaN };
  const getter = { before: 1, get now() { log.push('now'); return 2; }, after: 3 };
  console.log(JSON.stringify([shared, hidden, symbols, getter, new Date(0), Object(1n - 1n === 0n), new Map(), Object.create({ inherited: 1 })]));
  flush();
  const changing: any = { get first() { delete this.second; this.fourth = 4; this.third = 'new'; return 1; }, second: 2, third: 3 };
  console.log(JSON.stringify(changing), JSON.stringify(changing));
  const holes = [1, , 3];
  (Array.prototype as any)[1] = 'inherited';
  console.log(JSON.stringify(holes));
  delete (Array.prototype as any)[1];
  const shrinking: any[] = [{ toJSON() { shrinking.length = 1; return 'gone'; } }, 2, 3];
  console.log(JSON.stringify(shrinking));
  (Object.prototype as any).toJSON = function (key: string) { log.push(`toJSON(${key})`); return this === top ? { ...top } : 'patched'; };
  const top = { x: { y: 1 }, z: 1 };
  console.log(JSON.stringify([top]));
  delete (Object.prototype as any).toJSON;
  flush();
  console.log(JSON.stringify(top, null, 2), JSON.stringify(top, ['z', 'x']), JSON.stringify(top, (key, value) => (key === 'y' ? 'why' : value)));
}

async function promises() {
  const order = async (name: string, promise: PromiseLike<unknown>) => {
    try {
      log.push(`${name}:${await promise}`);
    } catch (error) {
      log.push(`${name}!${error}`);
    }
  };
  const ticks = async (count: number) => {
    for (let tick = 0; tick < count; tick++) {
      await undefined;
      log.push(String(tick));
    }
  };
  const all = () => Promise.all([
    ticks(6),
    order('plain', Promise.resolve(1)),
    order('nested', Promise.resolve(1).then(() => Promise.resolve(2))),
    order('new', new Promise((resolve) => resolve(Promise.resolve(3)))),
    order('rejected', new Promise((resolve) => resolve(Promise.reject(4)))),
    order('async', (async () => Promise.resolve(5))()),
    order('finally', Promise.resolve(6).finally(() => 7)),
    order('thenable', Promise.resolve({ then: (resolve: (value: unknown) => void) => resolve(8) })),
    order('race', Promise.race([new Promise(() => {}), Promise.resolve(10)])),
    order('any', Promise.any([Promise.reject(1), Promise.resolve(11)])),
  ]);
  await all();
  flush();
  // Resolving twice, and to itself.
  const { promise, resolve, reject } = (Promise as any).withResolvers();
  resolve(Promise.resolve('first'));
  resolve('second');
  reject('third');
  await order('once', promise);
  const cycle: any = (Promise as any).withResolvers();
  cycle.resolve(cycle.promise);
  await order('cycle', cycle.promise);
  flush();
  // Changes between resolving with a promise and the job that calls its `then`.
  const inner = Promise.resolve('inner');
  const outer = new Promise((done) => done(inner));
  (inner as any).then = () => log.push('too late');
  (inner as any).constructor = { [Symbol.species]: function (executor: any) { log.push('species'); executor(() => {}, () => {}); } };
  await order('outer', outer);
  flush();
  class Sub<T> extends Promise<T> {}
  const sub = Sub.resolve(1);
  console.log(sub instanceof Sub, sub.then(() => 1) instanceof Sub, Promise.resolve(sub) === sub, Sub.resolve(sub) === sub);
  const { then } = Promise.prototype;
  Promise.prototype.then = function (this: Promise<unknown>, ...rest: any[]) {
    log.push('then');
    return then.apply(this, rest as any);
  } as any;
  await all();
  Promise.prototype.then = then;
  flush();
  await all();
  flush();
}

function iterators() {
  const { next } = Object.getPrototypeOf([][Symbol.iterator]());
  const prototype = Object.getPrototypeOf([][Symbol.iterator]());
  const sum = () => { let total = 0; for (const it of [1, 2, 3]) total += it; const [a, b] = [4, 5]; return [total, a, b, Math.max(...[6, 7])]; };
  console.log(sum());
  prototype.next = function () { log.push('next'); return next.call(this); };
  console.log(sum());
  flush();
  prototype.next = next;
  console.log(sum(), Object.entries([1][Symbol.iterator]().next()), new Map([[1, 2]]).entries().next());
}

function views() {
  const attempt = (action: () => unknown) => {
    try { return action(); } catch (error: any) { return `${error.name}: ${error.message}`; }
  };
  const read = (view: any) => {
    const numbers = [];
    for (let i = 0; i < 2; i++) numbers.push(view.getInt32(i * 4, true), view.getUint16(i), view.getFloat64(0));
    return numbers.map(String).join(' ');
  };
  const view: any = new DataView(new ArrayBuffer(12), 2, 9);
  view.setUint32(0, 0xfedcba98, true);
  view.setInt16('4', '-2');
  view.setFloat32(5, 1.5);
  console.log(read(view), view.getInt8({ valueOf: () => 1 }), view.getUint8(null, 1), view.setUint8(1.9, 300, true), view.getUint8(1));
  console.log(view.getInt16(1, false), view.getInt16(-0, true), view.getFloat32(5, false), view.getFloat64(1, true), view.getUint32(NaN, false));
  console.log(new DataView(new SharedArrayBuffer(4)).getInt32(0, true), attempt(() => view.getInt32(6, true)), attempt(() => view.getInt8(0.5 - 2, true)));
  console.log(attempt(() => view.getInt8(9)), attempt(() => view.getInt32(-1)), attempt(() => view.getInt16(2 ** 40)));
  console.log(attempt(() => view.getInt32({ valueOf() { throw new SyntaxError('mine'); } })), attempt(() => view.getInt32(Symbol())));
  console.log(attempt(() => (null as any).getInt32(0)), attempt(() => ({} as any).getInt32(0)), attempt(() => view.setFloat64(1)));
  console.log(read({ getInt32: (...given: any[]) => given.length, getUint16: String, getFloat64() { return this === undefined; } }));

  class Shifted extends DataView {
    getInt32(offset: number) { return super.getInt32(offset + 1, true); }
  }
  console.log(read(new Shifted(view.buffer)));
  const { getInt32 } = DataView.prototype;
  DataView.prototype.getInt32 = function (this: DataView, ...given: any) { log.push('getInt32'); return getInt32.apply(this, given); };
  console.log(read(view));
  flush();
  DataView.prototype.getInt32 = getInt32;
  view.getInt32 = () => 'own';
  console.log(read(view));
  delete view.getInt32;
  console.log(read(view));
  structuredClone(view.buffer, { transfer: [view.buffer] });
  console.log(attempt(() => view.getInt32(0)));
}

export async function main() {
  views();
  regexps();
  json();
  iterators();
  await promises();
}
