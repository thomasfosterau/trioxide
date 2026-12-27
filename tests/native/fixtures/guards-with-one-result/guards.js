// Untyped code that asks what it got, as anything could call it. Here all calls pass the same
// types, so most of the questions have one answer. The others must still be asked.

function parts(path) {
  if (Array.isArray(path)) return [...path];
  if (typeof path !== 'string') throw new Error('Path must be a string.');
  const found = [];
  for (const part of path.split('.')) {
    found.push(/^\d+$/.test(part) ? Number(part) : part);
  }
  return found;
}

function get(from, path) {
  return parts(path).reduce((now, part) => (now == null ? now : now[part]), from);
}

// The path may be missing: then it isn't an array, but may not be a string.
function partsOf(path) {
  if (Array.isArray(path)) return ['array'];
  if (typeof path !== 'string') return ['none'];
  return path.split('/');
}

// The branch that never runs declares what the rest uses.
function hoisted(value) {
  if (typeof value === 'object') {
    var kept = 'object';
    function named() {
      return 'named';
    }
  }
  return String(kept) + typeof named;
}

// What follows the `return` that always happens is used before it.
function later(value) {
  const read = () => (value > 1 ? 'more' : text());
  if (typeof value === 'number') return read();
  function text() {
    return 'less';
  }
  return 'never';
}

function call(it, ...rest) {
  if (typeof it !== 'function') return 'not a function';
  return typeof it === 'function' && rest.length > 0 ? it(rest[0]) : it(0);
}

function either(value) {
  return typeof value === 'string' ? value.length : typeof value === 'number' ? value * 2 : -1;
}

function negated(value) {
  if (!(typeof value == 'string') || 'text' != typeof value) {
    if (typeof value === 'string') return `${value}!`;
    else return 'other';
  } else return 'impossible';
}

// Asking has no result here, as the variable has none.
function early(value) {
  const failures = [];
  const attempt = (run) => {
    try {
      failures.push(run());
    } catch (error) {
      failures.push(error.name);
    }
  };
  attempt(() => typeof late);
  let late = 'late';
  attempt(() => typeof late);
  attempt(() => {
    const own = typeof own === 'string' ? 'a' : 'b';
    return own;
  });
  attempt(() => {
    switch (value) {
      case 0:
        let skipped = 'skipped';
        return skipped;
      default:
        return typeof skipped === 'string' ? 'text' : 'none';
    }
  });
  const usual = `${value}`;
  if (typeof usual === 'string') attempt(() => typeof usual);
  return failures.join();
}

function defaults(first = typeof second === 'string' ? 'a' : 'b', second = 'c') {
  return first + second;
}

function changed(value) {
  const before = typeof value === 'string';
  value = value.length;
  return `${before} ${typeof value === 'number'} ${typeof value === 'string'}`;
}

function labelled(value) {
  let count = 0;
  outer: for (let index = 0; index < 3; index++) {
    if (Array.isArray(value)) continue outer;
    if (typeof value === 'string') {
      count += index;
      if (index === 1) break outer;
    }
    count += 10;
  }
  return count;
}

function list(items) {
  if (!Array.isArray(items)) return 'not a list';
  if (typeof items !== 'object') return 'not an object';
  return items.map((item) => item + 1).join();
}

// What is called through a test that always holds still has no `this`, and functions no name.
function apart(value, holder) {
  const named = typeof value === 'string' && (() => 'nameless');
  const read = typeof value === 'string' ? holder.read : null;
  return [
    (typeof value === 'string' && holder.read)(),
    (typeof value === 'string' ? holder.read : null)(),
    named.name === '',
    read(),
    typeof (typeof value === 'string' && value),
  ].join();
}

export function run() {
  const data = { people: [{ name: 'a' }, { name: 'b' }], more: { deep: 5 } };
  console.log(get(data, 'people.1.name'), get(data, 'more.deep'), get(data, 'none.at.all'));
  console.log(parts('a.1.b'), partsOf('a/b'), partsOf(undefined));
  console.log(hoisted(1), hoisted(2), later(1), later(2));
  console.log(call((it) => it + 1), call((it) => it * 2, 4));
  console.log(either('four'), either('five!'), negated('a'), negated('b'));
  console.log(early(1));
  try {
    console.log(defaults());
  } catch (error) {
    console.log(error.name);
  }
  console.log(defaults('x'), changed('abc'), labelled('a'), list([1, 2, 3]));
  const holder = {
    own: 1,
    read() {
      return this === undefined;
    },
  };
  console.log(apart('a', holder), holder.read());
}
