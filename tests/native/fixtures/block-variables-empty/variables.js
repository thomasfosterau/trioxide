// `var x;` without a value, which is like `let x;` only where it can't run again and nothing
// else declares the name.

class Point {
  constructor(x) {
    this.x = x;
  }
  twice() {
    return this.x * 2;
  }
}

const cache = {};

function cached(value) {
  var made, found, isSmall;
  if ((isSmall = value >= 0 && value < 16)) {
    found = cache[value];
    if (found) return found;
  }
  made = new Point(value);
  if (isSmall) cache[value] = made;
  return made;
}

/** The variable keeps its value in the next turn of the loop. */
function inLoop(count) {
  const all = [];
  for (let index = 0; index < count; index++) {
    var last;
    all.push(last);
    last = index;
  }
  return all;
}

function inWhile(count) {
  let text = '';
  do {
    var seen;
    text += seen;
    seen = count;
  } while (count-- > 0);
  return text;
}

/** The label makes no loop, but the `switch` in one runs again. */
function inSwitch(values) {
  const all = [];
  for (const value of values) {
    switch (value) {
      case 1:
        var kept;
        all.push(kept);
        kept = value;
        break;
      default:
        all.push(kept);
    }
  }
  return all;
}

function sameAsParameter(value) {
  var value;
  return value;
}

function sameAsFunction() {
  var inner;
  return typeof inner;
  function inner() {}
}

function twice() {
  var both = 1;
  var both;
  return both;
}

function assignedBefore() {
  early = 5;
  var early;
  return early;
}

function readBefore() {
  const first = typeof unset;
  var unset;
  unset = 3;
  return [first, unset];
}

function captured() {
  const read = () => shared;
  const before = read();
  var shared;
  const after = read();
  shared = 'set';
  return [before, after, read()];
}

function capturedAndSet() {
  const write = () => (shared = 'early');
  write();
  var shared;
  return shared;
}

function inBlock(flag) {
  if (flag) {
    var block;
    block = 'in';
  }
  return block;
}

function inCatch() {
  try {
    throw 'thrown';
  } catch (error) {
    var error;
    return error;
  }
}

function* inGenerator() {
  var got;
  got = yield got;
  yield got;
}

/** A jump past the declaration. */
function inCases(value) {
  switch (value) {
    case 0:
      var some;
    case 1:
      some = value;
  }
  return some;
}

top = 'top';
var top;

export function run() {
  let sum = 0;
  for (let round = 0; round < 100; round++) sum += cached(round % 32).twice();
  console.log(sum, cached(3) === cached(3), cached(20) === cached(20));
  console.log(inLoop(3), inWhile(2), inSwitch([1, 1, 2]));
  console.log(sameAsParameter(1), sameAsFunction(), twice());
  console.log(assignedBefore(), readBefore(), captured(), capturedAndSet());
  console.log(inBlock(true), inBlock(false), inCatch(), inCases(0), inCases(1), inCases(2));
  const generator = inGenerator();
  console.log(generator.next().value, generator.next('sent').value, top);
}
