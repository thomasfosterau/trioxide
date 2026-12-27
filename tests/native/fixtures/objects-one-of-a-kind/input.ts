// Reads, assignments and calls through the same few places of the program, while built-in objects and
// objects with many properties change in between.
const log = (...parts: unknown[]) => console.log(...parts);

const max = (of: any) => of.max;
const call = (of: any) => of.max(3, 1, 2);
const assign = (of: any, value: unknown) => {
  of.max = value;
};

function builtIns() {
  const original = Math.max;
  for (let i = 0; i < 40; i++) {
    if (max(Math) !== original || call(Math) !== 3) throw new Error("Math.max");
  }
  assign(Math, () => "assigned");
  log(call(Math), max(Math) === original);
  delete (Math as any).max;
  log(max(Math), "max" in Math);
  Object.defineProperty(Object.prototype, "max", { value: () => "inherited", configurable: true });
  log(call(Math), call({}), call({ max: () => "own" }));
  delete (Object.prototype as any).max;
  log(max(Math), max({}));
  let reads = 0;
  Object.defineProperty(Math, "max", {
    get() {
      reads++;
      return original;
    },
    configurable: true,
  });
  for (let i = 0; i < 5; i++) call(Math);
  log(reads);
  Object.defineProperty(Math, "max", { value: original, writable: false, configurable: true });
  for (let i = 0; i < 5; i++) {
    try {
      assign(Math, 1);
      log("assigned");
    } catch (error) {
      if (i === 4) log((error as Error).name, max(Math) === original);
    }
  }
  Object.defineProperty(Math, "max", { value: original, writable: true, enumerable: false });
  log(call(Math), Object.keys(Math));
}

function manyProperties(count: number) {
  const make = () => {
    const made: any = {};
    for (let i = 0; i < count; i++) made["key" + i] = i;
    made.max = (...numbers: number[]) => numbers.length + count;
    return made;
  };
  const objects = [make(), make(), make()];
  for (let round = 0; round < 20; round++) {
    for (const object of objects) call(object);
  }
  delete objects[0].key1;
  objects[1].another = 1;
  Object.freeze(objects[2]);
  assign(objects[0], () => "first");
  assign(objects[1], () => "second");
  try {
    assign(objects[2], () => "third");
  } catch (error) {
    log((error as Error).name);
  }
  for (const object of objects) {
    const keys = Object.keys(object);
    log(call(object), keys.length, keys[1], keys.at(-1), object.key2, object.key1, object.another);
  }
  delete objects[1].max;
  log(max(objects[1]), objects[1].key3);
}

// prettier-ignore
const literal = () => ({
  a0: 0, a1: 1, a2: 2, a3: 3, a4: 4, a5: 5, a6: 6, a7: 7, a8: 8, a9: 9,
  b0: 0, b1: 1, b2: 2, b3: 3, b4: 4, b5: 5, b6: 6, b7: 7, b8: 8, b9: 9,
  c0: 0, c1: 1, c2: 2, c3: 3, c4: 4, c5: 5, c6: 6, c7: 7, c8: 8, c9: 9,
  d0: 0, d1: 1, d2: 2, d3: 3, d4: 4, d5: 5, d6: 6, d7: 7, d8: 8, d9: 9,
  e0: 0, e1: 1, e2: 2, e3: 3, e4: 4, e5: 5, e6: 6, e7: 7, e8: 8, e9: 9,
  f0: 0, f1: 1, f2: 2, f3: 3, f4: 4, f5: 5, f6: 6, f7: 7, f8: 8, f9: 9,
  g0: 0, g1: 1, g2: 2, g3: 3, g4: 4, max: (...numbers: number[]) => numbers.length,
}) as any;

function manyInALiteral() {
  const objects = [literal(), literal(), literal(), literal()];
  for (const object of objects) object.a0 = call(object);
  delete objects[0].b0;
  objects[1].h0 = 1;
  assign(objects[2], () => "assigned");
  Object.freeze(objects[3]);
  for (const object of objects) {
    log(call(object), Object.keys(object).length, object.a0, object.b0, object.b1, object.h0);
  }
}

export function main() {
  builtIns();
  for (const count of [5, 63, 64, 65, 200]) manyProperties(count);
  manyInALiteral();
}
