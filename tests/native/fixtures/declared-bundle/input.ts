// A bundle whose source map leads to files with types. `bundle.js` was made with
// `rolldown src/index.js --file bundle.js --sourcemap`.
import { cast, format, guessed, named, plus, repeat, search, source, welcome } from './bundle.js';

export function main(): void {
  console.log(format({ amount: 3, currency: 'AUD' }), format({ amount: 1.005, currency: 'EUR', note: 'x' }, 1));
  console.log(guessed(3), guessed(null), guessed([1, 2]));
  console.log(repeat('a', 3, false), repeat('b', 2, true), repeat('c', 1));
  console.log(cast('7'), cast({ size: 'big' }));
  console.log(plus(), plus(2), plus('a', 'b'), plus(1, 'c'), plus(null, true));
  console.log(welcome({ name: 'Ada' }), welcome({ name: null }));
  console.log(named('a').length + named('b') + named('c'), named('d'), search('a'), search('e'));
  console.log(source());
  // A module that only calls these would get copies of them.
  console.log([cast, guessed, plus].length);
}
