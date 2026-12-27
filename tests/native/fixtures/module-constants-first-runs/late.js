// Constants after the class whose methods read them, as in the `long` library.

export class Amount {
  constructor(value) {
    this.value = value;
  }
  negate() {
    return this.value === MIN ? LOWEST : new Amount(-this.value);
  }
  isZero() {
    return this === ZERO || this.value === ZERO.value;
  }
  plus(other) {
    return from(this.value + other.value);
  }
}

function from(value) {
  return value === 0 ? ZERO : new Amount(value);
}

/** Runs while the module starts, but reads no constant. */
function start(value) {
  return new Amount(value * 2);
}

const MIN = -128;
var ZERO = new Amount(0);
var ONE = start(0.5);
var LOWEST = start(MIN / 2);
const names = [ONE, LOWEST].map((it) => it.value).join();

Amount.ZERO = ZERO;
Amount.ONE = ONE;
export { from, names, LOWEST };
