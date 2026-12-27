// Constants that are read before they have a value, each in another way.

export const log = [];

function attempt(name, run) {
  let result;
  try {
    result = String(run());
  } catch (error) {
    result = error instanceof ReferenceError ? `ReferenceError: ${error.message}` : error.name;
  }
  log.push(`${name}: ${result}`);
}

class Reader {
  read() {
    return A;
  }
  get got() {
    return B;
  }
  toString() {
    return `C is ${C}`;
  }
  valueOf() {
    return D === undefined ? 1 : 2;
  }
  [Symbol.iterator]() {
    log.push(`iterator: ${E}`);
    return [1][Symbol.iterator]();
  }
  static make() {
    return F;
  }
  [Symbol.toPrimitive](hint) {
    return hint === 'number' ? this.valueOf() : this.toString();
  }
}

const reader = new Reader();
attempt('method', () => reader.read());
const name = 'read';
attempt('computed', () => reader[name]());
attempt('getter', () => reader.got);
attempt('text', () => `${reader}`);
attempt('number', () => +reader);
attempt('spread', () => [...reader].length);
attempt('static', () => Reader.make());

var A = 'a';
var B = 'b';
var C = 'c';
var D = 'd';
var E = 'e';
var F = 'f';

function direct() {
  return G;
}
attempt('direct', direct);
const values = { direct: () => H, nested: { it: () => I } };
attempt('in an object', () => values.direct());
attempt('nested', () => values.nested.it());
attempt('passed on', () => [1].map(() => J)[0]);
attempt('replacer', () => 'x'.replace(/x/, () => K));
attempt('called', () => direct.call(null));
attempt('field', () => new (class {
  field = L;
})().field);
attempt('tag', () => ((texts) => texts[0] + M)`t`);
attempt('has instance', () => 1 instanceof { [Symbol.hasInstance]: () => (log.push(`N is ${N}`), true) });
attempt('sort', () => [2, 1].sort((a, b) => (log.push(`O is ${O}`), a - b)));
attempt('to JSON', () => JSON.stringify({ toJSON: () => `P is ${P}` }));
attempt('default', () => ((value = Q) => value)());

const G = 'g';
const H = 'h';
let I = 'i';
const J = 'j';
const K = 'k';
const L = 'l';
const M = 'm';
var N = 'n';
var O = 'o';
var P = 'p';
var Q = 'q';

export function now() {
  return [direct(), values.direct(), values.nested.it(), reader.read(), reader.got, `${reader}`, J, K, L, M, N, O, P, Q]
    .map(String)
    .join();
}
