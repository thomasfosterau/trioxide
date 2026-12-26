// Functions that modules export as constants, called by others.
import triple, { add, plus, twice, vector, type Vector } from './all.js';
import { change, changing, count, depth, early, later, length, problems, scale, total } from './vector.js';
import * as cyclic from './cyclic.js';

const show = (it: Vector) => `(${it.x}, ${it.y})`;

export async function main() {
  let sum = vector(0);
  for (let i = 0; i < 4; i++) sum = add(sum, vector(i, i * 2));
  console.log(show(sum), length(plus(vector(3, 0), vector(0, 4))), count());
  console.log([vector(1), vector(2, 3)].map(scale).map(show).join());
  console.log(depth(50), problems.join('; '), early(4));
  console.log(await later(Promise.resolve(7)), total(1, 2, 3), triple(5), twice('ab'));
  console.log(changing(1));
  change();
  console.log(changing(1), changing.length, typeof twice);
  console.log(cyclic.even(10), cyclic.first);
}
