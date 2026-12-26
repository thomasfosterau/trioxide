// Elements on `Array.prototype`, which adding and moving elements finds.
const prototype = Array.prototype as unknown[];

function watch(index: number, change: () => unknown): void {
  const seen: unknown[] = [];
  Object.defineProperty(prototype, index, {
    configurable: true,
    set(value: unknown) {
      seen[seen.length === 0 ? 100 : 101] = value;
    },
  });
  const result = change();
  delete prototype[index];
  console.log(index, JSON.stringify(result), Object.values(seen));
}

export function main(): void {
  const add = (list: unknown[]): unknown => (list.push("new"), list.length);
  watch(0, () => add([]));
  watch(1, () => add([1]));
  watch(0, () => [, "reverse"].reverse().length);
  watch(0, () => [, "shift"].shift());
  watch(0, () => ([] as unknown[]).splice(0, 0, "splice"));
  watch(0, () => ([] as unknown[]).unshift("unshift"));
  watch(2, () => [1, 2].unshift("unshift"));
  watch(0, () => ([] as unknown[]).concat("concat").length);

  const list: unknown[] = [];
  Object.defineProperty(prototype, 0, { configurable: true, set: () => Object.freeze(list) });
  try {
    list.push(1);
  } catch (error) {
    console.log((error as Error).name, list.length);
  }
  delete prototype[0];
  list.length === 0 && console.log(add([]));
}
