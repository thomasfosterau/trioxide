// Loops over a Map or Set go through it without an iterator object, unless something could tell.

const unknown = <T>(value: T): any => JSON.parse('{"it":1}').it === 1 ? value : undefined;

function loops(): void {
  const map = unknown(new Map<any, any>([['a', 1], ['b', { two: 2 }], [NaN, 'n'], [-0, 'zero']]));
  const set = unknown(new Set<any>(['x', 2, null]));
  for (const [key, value] of map) console.log(key, value);
  for (const entry of map) console.log(entry, Array.isArray(entry));
  for (const [key] of map) console.log(key);
  for (const [key, value, more] of map) console.log(key, value, more);
  for (const [, value = 'none'] of map) console.log(value);
  for (const [first, ...others] of map) console.log(first, others);
  for (const value of set) console.log(value);
  console.log([...map], [...set], [...map.keys(), ...map.values()]);
  console.log(Array.from(map), Array.from(set, (it: any) => String(it)));
  const [first, second] = map;
  const [one, , three, four] = set;
  console.log(first, second, one, three, four);
  console.log(new Map(map), new Set(set), new Set(map), new Map(new Map()));
  console.log(Object.fromEntries(map), Math.max(...unknown(new Set([3, 9, 4]))));
}

function changes(): void {
  const map = unknown(new Map<string, number>([['a', 1], ['b', 2], ['c', 3]]));
  const seen: string[] = [];
  for (const [key, value] of map) {
    seen.push(key);
    if (key === 'a') map.delete('b');
    if (key === 'c') map.set('d', 4);
    if (key === 'd') map.set('a', value);
  }
  console.log(seen.join(), [...map]);
  // Enough deletions that the table drops them while loops are in it.
  const many = unknown(new Set<number>());
  for (let i = 0; i < 200; i++) many.add(i);
  let sum = 0;
  let count = 0;
  for (const value of many) {
    for (const inner of many) {
      if (inner % 3 === 0) many.delete(inner);
      if (inner > value + 5) break;
    }
    if (value === 100) for (let i = 200; i < 230; i++) many.add(i);
    sum += value;
    count++;
  }
  console.log(sum, count, many.size);
  for (const [key] of map) {
    if (key === 'c') map.clear();
    console.log(key, map.size);
  }
}

function* pairs(map: any): Generator<string> {
  for (const [key, value] of map) yield `${key}=${value}`;
}

function leaving(): void {
  const map = unknown(new Map<string, number>([['a', 1], ['b', 2], ['c', 3]]));
  outer: for (const [key] of map) {
    for (const [other] of map) {
      if (other === 'b') continue outer;
      if (key === 'c') break outer;
      console.log(key, other);
    }
  }
  try {
    for (const [key] of map) throw new Error(key);
  } catch (error) {
    console.log((error as Error).message);
  }
  const some = pairs(map);
  console.log(some.next(), some.return('end'), some.next(), [...pairs(map)]);
}

function entries(): void {
  const params = new URLSearchParams('a=1&b=2&a=3');
  console.log(Object.fromEntries(params), new Map(params), new Map(params.entries()));
  for (const [name, value, more] of params) console.log(name, value, more);
  const seen: string[] = [];
  for (const [name] of params) {
    seen.push(name);
    if (seen.length < 3) params.append(`${name}${name}`, 'x');
  }
  console.log(seen.join());
  const given: any[] = [
    [['a', 1], ['b', 2]],
    [['a'], []],
    [[, 1], ['b', 2, 3]],
    [{ 0: 'k', 1: 'v' }],
    [new Uint8Array([7, 8])],
    [Object.assign([], { 1: 'later' })],
    ['ab'],
    [['a', 1], null],
    [5],
  ];
  for (const list of given) {
    for (const make of [Object.fromEntries, (it: any) => new Map(it)]) {
      try {
        console.log(make(list));
      } catch (error) {
        console.log((error as Error).name, (error as Error).message);
      }
    }
  }
}

function padded(): void {
  const texts = ['', '7', '42', 'é', '✓', 'a longer text than what is padded'];
  for (const text of texts.map(unknown) as string[]) {
    console.log([
      text.padStart(2, '0'), text.padStart(3), text.padStart(5, 'ab'), text.padStart(4, '→'),
      text.padStart(3, ''), text.padStart(-1, '0'), text.padStart(NaN, '0'), text.padStart(3.9, 'ÿ'),
      text.padStart(40, '.'), text.padStart(33, '.').length, text.padEnd(4, '-'),
    ]);
  }
}

function days(): void {
  const times = [0, -1, 951782400000, 951868800000, 4107542400000, -62198755200000, -8.64e15, 8.64e15, -2208988800000];
  for (const time of times) {
    const date = new Date(time);
    console.log(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate(), date.getUTCDay(),
      date.getUTCHours(), date.getUTCMinutes(), date.getUTCSeconds(), date.getUTCMilliseconds(), date.toISOString());
  }
  const invalid = new Date(NaN);
  console.log(invalid.getUTCHours(), invalid.getMonth());
}

export function main(): void {
  loops();
  changes();
  leaving();
  entries();
  padded();
  days();
}
