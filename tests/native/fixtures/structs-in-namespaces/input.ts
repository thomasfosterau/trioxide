// The objects that exported functions get stay structs, though modules import them as `* as x`.
import * as squares from './squares.js';
import { count, describe, load } from './texts.js';

export async function main() {
  let sum = 0;
  for (let side = 1; side <= 12; side++) sum += squares.size({ side });
  console.log(sum, squares.default.half(10));
  console.log(describe({ value: 5 }), describe({ value: () => 5 }), (await load()).late(1), count(1, 2));
}
