// Properties whose names are variables that always hold the same text.
import { area, change, changed, index, plain, size, special, TypeId } from './names.js';
import * as names from './names.js';

const Local = '~local' as const;
const own = Symbol('own');

interface Shape {
  [key: string]: unknown;
}

const Prototype: Shape = {
  [TypeId]: TypeId,
  [area](this: Shape) {
    return (this[size] as number) ** 2;
  },
  get [Local]() {
    return `local ${this[size]}`;
  },
};

function make(value: number): Shape {
  const shape = Object.create(Prototype);
  shape[size] = value;
  shape[names.plain] = [value];
  return shape;
}

class Tagged {
  [TypeId] = 'field';
  static [area] = 'static';
  static [plain] = 'static plain';
  #private = 1;
  [size]() {
    return `method ${this.#private}`;
  }
  static [own]() {
    return own.description;
  }
  set [Local](value: string) {
    this[TypeId] = value;
  }
}

const isShape = (value: unknown): value is Shape =>
  typeof value === 'object' && value !== null && TypeId in value;

function message(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

function early() {
  return { value: 1 }[late as 'value'];
}
const tooEarly = message(early);
const late = 'value';

export function main() {
  const shape = make(3);
  const all = [];
  for (const each of [shape, make(4)]) {
    all.push((each[area] as () => number)(), each[Local], each[TypeId], each.plain);
  }
  shape[size] = 5;
  (shape[size] as number)++;
  shape[plain] ??= 'not';
  const tagged = new Tagged();
  const before = tagged[TypeId];
  tagged[Local] = 'set';
  console.log(all, shape[size], shape[plain], Object.keys(shape));
  console.log(before, tagged[TypeId], tagged[size](), Tagged[area], Tagged[plain], Tagged[own]());
  console.log(tagged, Prototype);

  console.log([shape, tagged, {}, null, 1, new Proxy({}, { has: (_, key) => key === TypeId })].map(isShape));
  console.log(area in shape, Local in {}, 'length' in [], plain in Tagged, message(() => TypeId in (1 as never)));
  delete shape[size];
  console.log(size in shape, delete (Prototype as Shape)[area], area in shape);
  Object.setPrototypeOf(shape, { [area]: 'new' });
  console.log(area in shape, TypeId in shape, isShape(shape));

  const table: Shape = { [changed]: 1, '~other': 2, [index]: 'index' };
  const old = table[changed];
  change();
  console.log(old, table[changed], table[index], ['a', 'b'][index as never], index in table, index in []);
  const list: unknown[] = [];
  list[index as never] = 'twelfth';
  console.log(list.length, { [special]: 1 }, ({} as Shape)[special] === Object.prototype);
  const { [plain]: taken, [TypeId]: id, ...rest } = { ...tagged, [plain]: 'taken', left: 1 } as Shape;
  console.log(taken, id, rest);

  console.log(tooEarly, early().toFixed());
  const wrong = {} as Record<string, () => void>;
  console.log(message(() => wrong[names.area]!()));
  console.log(message(() => wrong['~quoted']!()));
  console.log(message(() => (undefined as unknown as Shape)[TypeId]));
  console.log(message(() => (null as unknown as Shape)[area] = 1));
}
