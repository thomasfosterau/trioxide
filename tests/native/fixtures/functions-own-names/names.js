// Names and orders that few programs depend on, and calls that replace the one that makes them.

function attempt(label, run) {
  try {
    console.log(label, run());
  } catch (error) {
    console.log(label, error.name, error.message);
  }
}

// A class has a constant of its own with its name.
class Replaced {
  static name2 = 'replaced';
  own() {
    return Replaced;
  }
}
const first = Replaced;
Replaced = null;

// Defaults can't read later parameters.
const laterFirst = (a = b, b = 1) => a + b;
const ownFirst = (a = a) => a;

class Base {
  constructor(value) {
    this.value = value;
  }
}
class Early extends Base {
  constructor(isEarly) {
    if (isEarly) this.value = 1;
    super(2);
  }
}

function count(n, total = 0) {
  return n === 0 ? total : count(n - 1, total + n);
}
function sum(n, total) {
  if (n === 0) return total;
  return sum(n - 1, total + n);
}
function swapped(a, b, steps) {
  if (steps === 0) return `${a} ${b}`;
  return swapped(b, a, steps - 1);
}
// Each call has a variable that its function keeps.
function collect(n, all) {
  all.push(() => n);
  if (n > 0) return collect(n - 1, all);
  return all.map((read) => read()).join(' ');
}
function resets(n) {
  var seen;
  if (seen !== undefined) return 'kept';
  seen = n;
  return n > 0 && resets(n - 1);
}
function fallsThrough(n) {
  if (n > 0) return fallsThrough(n - 1);
}
function inParts(n) {
  switch (n % 3) {
    case 0:
      if (n === 0) return 'done';
      return (0, inParts(n - 1));
    case 1:
      for (const step of [1]) {
        if (step) return inParts(n - 1);
      }
    default:
      try {
        throw n;
      } catch (caught) {
        return null ?? inParts(caught - 1);
      }
  }
}
// Its value goes through `finally` first.
function guarded(n, log) {
  try {
    if (n === 0) return 'end';
    return guarded(n - 1, log);
  } finally {
    log.push(n);
  }
}

export function main() {
  console.log(Replaced, new first().own() === first, first.name, first.name2);
  attempt('later', () => laterFirst());
  attempt('own', () => ownFirst());
  console.log(laterFirst(1), ownFirst(2));
  attempt('early', () => new Early(true));
  console.log(new Early(false).value);

  let named, anonymous, late;
  named = () => {};
  (anonymous) = () => {};
  (late) ??= class {};
  console.log([named.name, anonymous.name, late.name]);

  console.log(count(1000), sum(1000, 0), swapped('a', 'b', 3));
  console.log(collect(4, []), resets(2), fallsThrough(100), inParts(300));
  const log = [];
  console.log(guarded(3, log), log.join(' '));

  console.log(String(sum.bind(null)), Object.getOwnPropertyNames(sum).join());
  attempt('caller', () => sum.caller);
  attempt('proxy', () => Set.prototype.add.call(new Proxy({}, { getOwnPropertyDescriptor: () => console.log('trap') }), 1));
  attempt('long', () => 'a'.repeat(1 << 20).replace(/(.+)/, '$1'.repeat(1 << 16)).length);
}
