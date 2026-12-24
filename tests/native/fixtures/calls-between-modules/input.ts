// Functions of other modules, called directly where that can't be told from calling their objects.
import { add, changing, greet, isEven as even, optional, replaceChanging, total } from './math.js';
import { count, tick } from './reexports.js';
import { ping } from './ping.js';
import counter from './default.js';
import * as math from './math.js';

function order(text: string): number {
  console.log(text);
  return text.length;
}

export function main(): void {
  let sum = 0;
  for (let i = 0; i < 1000; i++) sum = add(sum, i);
  console.log(sum, add(order('first'), order('second')), total);
  console.log(even(3), even(4), greet('you'), greet());
  console.log(changing(), (replaceChanging(), changing()));
  console.log(optional(1), optional(1, 'two'), (optional as any)(1, 'two', 3));
  console.log((add as any)('a', 'b'), add.name, add.length, [1, 2].map(even));
  console.log(add(...([4, 5] as [number, number])), math.add(1, 1), add === math.add);
  tick();
  tick();
  console.log(count, ping(5), counter(2));
  try {
    math.fail('no');
  } catch (error) {
    console.log(String(error));
  }
}
