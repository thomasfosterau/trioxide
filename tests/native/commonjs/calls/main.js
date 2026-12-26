// What sloppy functions say about their calls, and the text of functions, in a program without
// `eval`.

function called() {
  const { caller } = called;
  return [caller && caller.name, called.arguments && [...called.arguments]];
}
function outer(value) {
  return called(value, 1);
}
function strict() {
  'use strict';
  return called();
}
console.log(called.caller, called.arguments, outer(5), strict(), [1].map(called)[0][1].length);
console.log(called.caller, called.arguments);

function counts(n) {
  return n === 0 ? counts.caller === counts : counts(n - 1);
}
console.log(counts(0) === false, counts(2));

function changed(a) {
  arguments[0] = 'changed';
  return [a, changed.arguments.length];
}
console.log(changed(1, 2, 3));
function throws() {
  throw new Error(String(throws.arguments[0]));
}
try {
  throws('given');
} catch (error) {
  console.log(error.message, throws.arguments);
}
for (const it of [strict, () => {}, class {}, { method() {} }.method]) {
  try {
    console.log(it.caller);
  } catch (error) {
    console.log(error.name);
  }
}

// Parameters that aren't plain names leave `arguments` alone.
function defaults(a, b = 2) {
  arguments[0] = 'other';
  a = a + b;
  return [a, arguments[0], arguments.length];
}
console.log(defaults(1), defaults(1, 5));

// Text.
function add(a, /* the second */ b) {
  return a + b;
}
const arrow = async (x) => await x;
class Point {
  #x = 1;
  get x() { return this.#x; }
}
console.log(add.toString());
console.log(String(arrow), `${Point}`);
console.log('' + function* () { yield 1; });
