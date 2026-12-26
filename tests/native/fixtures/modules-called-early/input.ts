// Constants with functions that other modules call before they have their values.
import { area, early, sizes } from './first.js';
import { other, results } from './second.js';

export function main() {
  console.log(results.join('\n'));
  console.log(area({ side: 3 }), early, sizes([1, 2]), other(4));
}
