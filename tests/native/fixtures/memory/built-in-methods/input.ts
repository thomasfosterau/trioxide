// Calls remember where they found a built-in method, until a program changes it.
export function main(): void {
  const push = (value: any, item: unknown): unknown => value.push(item);
  const get = (value: any, key: unknown): unknown => value.get(key);
  const lists: any[] = [[1], [2, 3], Object.assign([4], { push: () => 'own' }), new (class extends Array {})()];
  for (let round = 0; round < 2; round++) {
    for (const list of lists) {
      console.log(push(list, round), push(list, round), list.length);
    }
  }
  const map = new Map<unknown, unknown>([['a', 1]]);
  console.log(get(map, 'a'), get(map, 'b'), get(new Map([['b', 2]]), 'b'), map.size);

  const original = Array.prototype.push;
  Array.prototype.push = function (...items: unknown[]): number {
    return -original.apply(this, items);
  };
  console.log(push(lists[0], 5), lists[0]);
  Object.defineProperty(Array.prototype, 'push', { get: () => () => 'getter', configurable: true });
  console.log(push(lists[0], 6), lists[0].length);
  delete (Array.prototype as Partial<unknown[]>).push;
  try {
    push(lists[0], 7);
  } catch (error) {
    console.log((error as Error).name);
  }
  (Object.prototype as any).push = () => 'from Object';
  console.log(push(lists[0], 8), push(lists[2], 8));
  delete (Object.prototype as any).push;
  Object.defineProperty(Array.prototype, 'push', { value: original, writable: true, configurable: true });
  console.log(push(lists[0], 9), lists[0]);

  class Counted extends Map<unknown, unknown> {
    override get(key: unknown): unknown { return `counted ${String(super.get(key))}`; }
  }
  console.log(get(new Counted([['a', 1]]), 'a'), get(map, 'a'));
  const list: any = [];
  Object.setPrototypeOf(list, [7, 8]);
  console.log(push(list, 1), list[1], list.length);
  Object.setPrototypeOf(list, null);
  try {
    push(list, 2);
  } catch (error) {
    console.log((error as Error).name);
  }
}
