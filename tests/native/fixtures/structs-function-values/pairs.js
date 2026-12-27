// Functions that this module and others call, and that are also values, as in the `long` library.

export class Pair {
  constructor(low, high) {
    this.low = low | 0;
    this.high = high | 0;
  }

  add(low) {
    return fromBits(this.low + low, this.high);
  }

  sum() {
    return this.low + this.high;
  }

  toString() {
    return `${this.high}:${this.low}`;
  }
}

function fromBits(low, high) {
  return new Pair(low, high);
}

function fromNumber(value) {
  if (value !== value) return ZERO;
  return fromBits(value % 1000, value / 1000);
}

/** A pair, or nothing. */
function parse(text) {
  if (text === '') return null;
  return fromNumber(Number(text));
}

/** Its result is a promise or a generator, not what it returns. */
async function later(value) {
  return fromNumber(value);
}

function* all(count) {
  for (let index = 0; index < count; index++) yield fromNumber(index * 1001);
}

/** Different kinds of results. */
function either(value) {
  return value > 0 ? fromNumber(value) : value;
}

Pair.fromBits = fromBits;
Pair.fromNumber = fromNumber;
Pair.parse = parse;

const ZERO = fromBits(0, 0);
Pair.ZERO = ZERO;

export const made = { fromBits, fromNumber, parse, later, all, either };
export { all, either, fromBits, fromNumber, later, parse };
export { fromNumber as aliased };
