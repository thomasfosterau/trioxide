// Properties whose names the program computes, read and assigned so often that they are remembered.

type Bag = Record<string, any>;

const mine = Symbol('mine');
const names: any[] = ['id', 'price', 'length', '7', '-0', '1.5', 'toString', '__proto__', 'a name that is much longer than those of most properties', mine, Symbol('other'), Symbol.iterator, Symbol.toStringTag, Symbol.hasInstance];

function read(bag: any, name: any): any {
  return bag[name];
}

function show(value: unknown): string {
  return typeof value === 'function' || (typeof value === 'object' && value !== null) ? typeof value : String(value);
}

function shapes(): void {
  const bags: any[] = [
    { id: 1, price: 2 },
    { price: 3, id: 4 },
    { length: 5, 7: 'seven', [mine]: 'under a symbol' },
    [1, 2, 3],
    'text',
    new Float64Array(2),
    Object.create({ id: 'inherited' }, { price: { get() { return this.id + '!'; } } }),
    Object.assign(() => 1, { id: 'of a function' }),
    new Proxy({ id: 6 }, { get: (_, name) => `proxy ${String(name)}`, has: () => true }),
  ];
  for (const name of names) {
    const found: string[] = [];
    for (let round = 0; round < 6; round++) {
      found.length = 0;
      for (const bag of bags) {
        const isIn = typeof bag === 'string' ? '-' : name in bag;
        found.push(`${show(read(bag, name))} ${isIn} ${Object.prototype.hasOwnProperty.call(bag, name)} ${Object.hasOwn(bag, name)}`);
      }
    }
    console.log(name, found.join(' | '));
  }
}

function assigning(): void {
  const parent: Bag = {};
  const log: string[] = [];
  for (let round = 0; round < 8; round++) {
    if (round === 5) Object.defineProperty(parent, 'price', { set(value) { log.push(`set ${value}`); }, configurable: true });
    if (round === 6) Object.defineProperty(parent, 'price', { value: 'fixed', writable: false });
    const bags: Bag[] = [{}, Object.create(parent), Object.create(null), Object.freeze({ id: 0 }), Object.preventExtensions({}), []];
    const results = bags.map((bag) => {
      const written: string[] = [];
      for (const name of ['id', 'price', 'length', mine] as any[]) {
        try {
          bag[name] = round;
          bag[name] += 1;
          written.push(`${String(name)}=${bag[name]}`);
        } catch (error) {
          written.push((error as Error).message);
        }
      }
      return `${written.join()} [${Reflect.ownKeys(bag).map(String)}]`;
    });
    if (round > 3) console.log(round, results.join(' | '));
  }
  console.log(log.join());
}

function changing(): void {
  const parent: Bag = { kind: 'parent' };
  const child: Bag = Object.create(parent);
  const seen: unknown[] = [];
  for (const step of ['', '', '', '', '', 'own', 'gone', 'parent gone', 'getter', 'new prototype']) {
    if (step === 'own') child['kind'] = 'own';
    if (step === 'gone') delete child['kind'];
    if (step === 'parent gone') delete parent['kind'];
    if (step === 'getter') Object.defineProperty(child, 'kind', { get: () => 'got', configurable: true });
    if (step === 'new prototype') {
      delete child['kind'];
      Object.setPrototypeOf(child, { kind: 'other' });
    }
    for (const name of ['kind']) seen.push(read(child, name), name in child, Object.hasOwn(child, name));
  }
  console.log(seen.join());
}

// More names than are remembered, some of them made anew each time.
function many(): void {
  const bag: Bag = {};
  let sum = 0;
  for (let round = 0; round < 6; round++) {
    for (let i = 0; i < 3000; i++) bag[`key ${i}`] = (bag[`key ${i}`] ?? 0) + i;
    for (const name of Object.keys(bag)) sum += bag[name];
  }
  console.log(sum, Object.keys(bag).length, bag['key 2999']);
  const small: Bag[] = [];
  for (let i = 0; i < 400; i++) {
    const one: Bag = {};
    for (let k = 0; k < 3; k++) for (let again = 0; again < 5; again++) one[names[(i + k) % names.length]!] = i;
    small.push(one);
  }
  console.log(small.reduce((total, one) => total + Object.keys(one).length, 0));
}

function errors(): void {
  for (const value of [null, undefined]) {
    for (let round = 0; round < 6; round++) {
      try {
        read(value, 'id');
      } catch (error) {
        if (round === 5) console.log((error as Error).message);
      }
    }
  }
}

export function main(): void {
  shapes();
  assigning();
  changing();
  many();
  errors();
}
