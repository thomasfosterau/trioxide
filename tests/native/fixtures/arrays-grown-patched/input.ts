// The same where the prototype of arrays has elements, or arrays are iterated differently.
export function main() {
  const log: unknown[] = [];
  const add = (it: any, index: number, value: unknown) => {
    it[index] = value;
    return it.length;
  };
  const prototype: any = Array.prototype;
  console.log(add([], 0, 'before'));
  Object.defineProperty(prototype, 1, { configurable: true, set: (it) => log.push(it), get: () => 'inherited' });
  console.log(add([], 0, 'a'), add(['a'], 1, 'b'), add(['a'], 2, 'c'), log);
  delete prototype[1];
  Object.defineProperty(Object.prototype, 2, { configurable: true, value: 'fixed', writable: false });
  try {
    add([], 2, 'c');
  } catch (error) {
    console.log((error as Error).message);
  }
  delete (Object.prototype as any)[2];
  console.log(add([1, 2], 2, 'c'));

  const original = prototype[Symbol.iterator];
  prototype[Symbol.iterator] = function* () {
    yield 'patched';
    yield this.length;
  };
  const seen: unknown[] = [];
  for (const [index, value] of ['x'].entries() as any) seen[seen.length] = `${index} ${value}`;
  prototype[Symbol.iterator] = original;
  const steps = Object.getPrototypeOf([].entries());
  const next = steps.next;
  steps.next = function () {
    const result = next.call(this);
    return result.done ? result : { done: false, value: [result.value[1], result.value[0]] };
  };
  for (const [index, value] of ['y'].entries() as any) seen[seen.length] = `${index} ${value}`;
  steps.next = next;
  console.log(seen);
}
