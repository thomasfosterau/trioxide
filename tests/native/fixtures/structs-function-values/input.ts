// @ts-nocheck
import { Pair, aliased, all, either, fromBits, fromNumber, later, made, parse } from './pairs.js';

function total(count) {
  let sum = 0;
  for (let index = 0; index < count; index++) {
    sum += fromNumber(index).add(1).sum();
    sum += Pair.fromNumber(index).sum() - aliased(index).high;
  }
  return sum;
}

export async function main() {
  console.log(total(5000));
  console.log(String(fromBits(1, 2)), String(Pair.ZERO), String(fromNumber(NaN)), fromNumber(NaN) === Pair.ZERO);
  console.log(parse(''), String(parse('2003')), parse('7')?.sum());
  try {
    console.log(parse('').sum());
  } catch (error) {
    console.log(error instanceof TypeError);
  }

  // As values.
  const { fromBits: other } = made;
  console.log(String(other(3, 4)), other === fromBits, other.name, other.length);
  console.log([1, 2002, 3003].map(made.fromNumber).map(String), ['', '5'].map(parse).map(String));
  console.log(Object.keys(made).map((name) => typeof made[name]).join());
  const own = fromNumber(4004);
  own.extra = 'own';
  console.log(JSON.stringify(own), own instanceof Pair, own.extra, Object.keys(own));

  console.log(String(await later(5005)), later(1) instanceof Promise, String(await made.later(6)));
  console.log([...all(3)].map(String), String(made.all(1).next().value));
  console.log(either(-1), String(either(8008)), made.either(0));
}
