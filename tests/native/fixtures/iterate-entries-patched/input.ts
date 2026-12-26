// Loops over entries and pairs once the program changed how arrays are iterated.

function show(name: string): void {
  const seen: unknown[] = [];
  for (const [key, value] of Object.entries({ a: 1, b: 2 })) seen.push(key, value);
  for (const [key, value] of new Map<any, any>([['c', 3], ['d', 4]])) seen.push(key, value);
  for (const [first, second] of new Set<any>(['e']).entries()) seen.push(first, second);
  for (const value of new Map<any, any>([['f', 5]]).values()) seen.push(value);
  console.log(name, seen.join());
}

export function main(): void {
  show('before');

  const mapIterator = Object.getPrototypeOf(new Map().entries());
  const mapNext = mapIterator.next;
  mapIterator.next = function (): any {
    const result = mapNext.call(this);
    return result.done ? result : { done: false, value: Array.isArray(result.value) ? ['key', result.value[1]] : 'value' };
  };
  show('next of maps');
  mapIterator.next = mapNext;
  show('as before');

  const arrayIterator = Object.getPrototypeOf([].values());
  const arrayNext = arrayIterator.next;
  let steps = 0;
  arrayIterator.next = function (): any {
    steps++;
    return arrayNext.call(this);
  };
  show('next of arrays');
  arrayIterator.next = arrayNext;
  console.log(steps);

  const values = Array.prototype[Symbol.iterator];
  let calls = 0;
  Array.prototype[Symbol.iterator] = function (this: any[]): any {
    calls++;
    return values.call(this);
  };
  show('arrays');
  Array.prototype[Symbol.iterator] = values;
  console.log(calls);

  const entries = Object.entries;
  Object.entries = ((value: object) => entries(value).reverse()) as any;
  show('Object.entries');
  Object.entries = entries;

  const iterate = Map.prototype[Symbol.iterator];
  Map.prototype[Symbol.iterator] = function (): any {
    return [['x', 'y']].values();
  };
  show('maps');
  Map.prototype[Symbol.iterator] = iterate;
  show('after');
}
