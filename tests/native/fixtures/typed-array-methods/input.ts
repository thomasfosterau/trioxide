/** What the methods of typed arrays and buffers do when code of the program runs in between. */

function show(name: string, result: () => unknown): void {
  try {
    console.log(name, result());
  } catch (error) {
    console.log(name, String(error));
  }
}

/** The methods use the real length, not a property that is in front of it. */
class Short extends Uint8Array {
  override get length(): number {
    return 2;
  }
}

function overridden(): void {
  const short = Short.from([1, 2, 3, 4]);
  const reads: Record<string, () => unknown> = {
    join: () => short.join(),
    toString: () => String(short),
    toLocaleString: () => short.toLocaleString(),
    at: () => short.at(-1),
    indexOf: () => [short.indexOf(4), short.lastIndexOf(4), short.includes(3)],
    find: () => [short.find((x) => x > 2), short.findIndex((x) => x > 2)],
    findLast: () => [short.findLast((x) => x < 9), short.findLastIndex((x) => x < 9)],
    reduce: () => [short.reduce((a, b) => a + b), short.reduceRight((a, b) => a * 10 + b, 0)],
    every: () => [short.every((x) => x < 4), short.some((x) => x > 3)],
    keys: () => [[...short.keys()], [...short]],
    slice: () => [short.slice(), short.subarray(1), short.map((x) => x * 2), short.filter((x) => x > 1)],
    sorted: () => [short.toReversed(), short.toSorted((a, b) => b - a), short.with(3, 1)],
    generic: () => Array.prototype.join.call(short),
    copy: () => [new Uint8Array(short), Array.from(short), Array.prototype.slice.call(short)],
    reverse: () => short.reverse(),
    copyWithin: () => short.copyWithin(0, 2),
    fill: () => short.fill(9, 3),
  };
  for (const [name, read] of Object.entries(reads)) show(`.${name}`, read);
  let visited = 0;
  short.forEach((x) => (visited += x));
  console.log(visited, short.length);
}

/** An array whose buffer `after` can shrink or detach. */
function resizable(): [Uint8Array, ArrayBuffer] {
  const buffer = new ArrayBuffer(4, { maxByteLength: 8 });
  const array = new Uint8Array(buffer);
  array.set([1, 2, 3, 4]);
  return [array, buffer];
}

function convertedTo<T>(value: number, effect: () => T): any {
  return { valueOf: () => (effect(), value) };
}

function shrinking(): void {
  show("every", () => {
    const [array, buffer] = resizable();
    const seen: unknown[] = [];
    array.every((x, i) => (i === 1 && buffer.resize(2), seen.push(x)));
    array.forEach((x) => seen.push(x));
    return seen;
  });
  show("reduce", () => {
    const [array, buffer] = resizable();
    return array.reduce((all, x, i) => (i === 1 && buffer.resize(2), `${all} ${x}`), "");
  });
  show("fill", () => {
    const [array, buffer] = resizable();
    array.fill(convertedTo(3, () => buffer.resize(2)));
    buffer.resize(4);
    return array;
  });
  show("copyWithin", () => {
    const [array, buffer] = resizable();
    array.copyWithin(0, convertedTo(1, () => buffer.resize(3)));
    return array;
  });
  show("with", () => {
    const [array, buffer] = resizable();
    return array.with(0, convertedTo(9, () => buffer.resize(2)));
  });
  show("with", () => {
    const [array, buffer] = resizable();
    return array.with(3, convertedTo(9, () => buffer.resize(2)));
  });
  show("slice", () => {
    const [array, buffer] = resizable();
    return array.slice(0, convertedTo(4, () => buffer.resize(2)));
  });
  show("slice", () => {
    const [array, buffer] = resizable();
    return array.slice(convertedTo(3, () => buffer.resize(2)));
  });
  show("atomics", () => {
    const [array, buffer] = resizable();
    return Atomics.add(array, 3, convertedTo(1, () => buffer.resize(4))) + Atomics.load(array, 3);
  });
}

function detaching(): void {
  const transfer = (buffer: ArrayBuffer) => () => buffer.transfer();
  for (const name of ["fill", "copyWithin"] as const) {
    show(name, () => {
      const [array, buffer] = resizable();
      return array[name](convertedTo(0, transfer(buffer)), 1);
    });
  }
  show("set", () => {
    const [array, buffer] = resizable();
    return new Uint8Array(8).set(array, convertedTo(0, transfer(buffer)));
  });
  show("species", () => {
    const buffer = new ArrayBuffer(4);
    class Detaching extends Uint8Array {
      static get [Symbol.species]() {
        buffer.transfer();
        return Uint8Array;
      }
    }
    return new Detaching(buffer).slice();
  });
  show("some", () => {
    const [array, buffer] = resizable();
    const seen: unknown[] = [];
    array.some((x) => (buffer.detached || buffer.transfer(), seen.push(x), false));
    return seen;
  });
  const [array, buffer] = resizable();
  const view = new DataView(buffer);
  buffer.transfer();
  show("detached", () => array.at(0));
  show("detached", () => array.values());
  show("detached", () => view.byteLength);
  show("detached", () => buffer.slice(0));
}

function setting(): void {
  show("in order", () => {
    const array = new Uint8Array(3);
    const source = {
      length: 3,
      0: 1,
      get 1() {
        return array[0]! + 5;
      },
      get 2(): number {
        throw new Error(array.join());
      },
    };
    return array.set(source as unknown as ArrayLike<number>);
  });
  const never = convertedTo(0, () => {
    throw new Error("not used");
  });
  show("empty", () => [new Uint8Array().includes(1, never), new Uint8Array().indexOf(1, never)]);
  show("empty", () => [([] as number[]).includes(1, never), ([] as number[]).lastIndexOf(1, never)]);
}

function lengths(): void {
  const failing = convertedTo(0, () => {
    throw new Error("converted");
  });
  show("length", () => new Uint8Array(-1));
  show("length", () => new Uint8Array(Symbol() as unknown as number));
  show("length", () => new Uint8Array({ length: 2 ** 53 }));
  show("length", () => new Uint8Array({ length: 2, 0: 7, 1: 8 }));
  show("length", () => new ArrayBuffer(-1));
  show("length", () => new ArrayBuffer(failing));
  show("length", () => new ArrayBuffer(0, { maxByteLength: 2 ** 52 }));
  show("offset", () => new DataView(new ArrayBuffer(1), failing));
  show("offset", () => new Uint16Array(new ArrayBuffer(4), failing));
  show("index", () => Atomics.load(new Uint8Array(1), failing));
}

function species(): void {
  class Own extends ArrayBuffer {}
  show("buffer", () => {
    const part = new Own(4).slice(1);
    return [part instanceof Own, part.byteLength];
  });
  const returning = (result: unknown) => {
    class Other extends ArrayBuffer {
      static get [Symbol.species]() {
        return function () {
          return result;
        };
      }
    }
    return new Other(4);
  };
  show("buffer", () => returning(new ArrayBuffer(1)).slice(0));
  show("buffer", () => returning(new ArrayBuffer(6)).slice(0).byteLength);
  show("buffer", () => returning({}).slice(0));
}

/** Copies are of their own bytes, also when the target is part of the same buffer. */
function copying(): void {
  const numbers = new Uint16Array([1, 2, 3, 4, 5, 6]);
  const view = numbers.subarray(1, 5);
  const copies = [view.slice(), view.slice(1, 3), view.slice(-1), view.slice(3, 1), new Uint16Array(view)];
  numbers.fill(9);
  for (const copy of copies) show("copy", () => [copy.join(), copy.byteOffset, copy.buffer.byteLength]);
  const bytes = new Uint8Array([1, 2, 3, 4, 5, 6]);
  bytes.set(bytes.subarray(0, 4), 2);
  show("forward", () => bytes.join());
  bytes.set(bytes.subarray(2), 0);
  show("back", () => bytes.join());
  bytes.set(new Uint8Array([7, 8]), 4);
  show("other", () => bytes.join());
  show("empty", () => bytes.set(new Uint8Array(0), 6));
  show("own", () => Short.from([1, 2, 3]).slice(1) instanceof Short);
  const shared = new Uint8Array(new SharedArrayBuffer(4)).fill(3);
  show("shared", () => [shared.slice(1).join(), shared.slice(1).buffer instanceof SharedArrayBuffer]);
  const resizable = new ArrayBuffer(4, { maxByteLength: 8 });
  const tracking = new Uint8Array(resizable);
  const shrink = { valueOf: () => (resizable.resize(2), 1) };
  show("resized", () => tracking.slice(shrink as unknown as number).join());
}

export function main(): void {
  copying();
  overridden();
  shrinking();
  detaching();
  setting();
  lengths();
  species();
}
