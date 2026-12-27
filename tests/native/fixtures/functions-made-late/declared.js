// Function declarations in functions, used as values: they exist from the start.

export function walks(value) {
  const seen = new Set();
  const names = new Map();
  const keys = [];
  function fail(message) {
    throw new Error(`${message} at ${keys.join(".")}`);
  }
  function walk(it) {
    if (it === null) fail("null");
    if (typeof it !== "object") return;
    if (seen.has(it)) {
      names.set(it, `name${names.size}`);
      return;
    }
    seen.add(it);
    for (const key of Object.keys(it)) {
      keys.push(key);
      walk(it[key]);
      keys.pop();
    }
  }
  let count = 0;
  [value].forEach(walk);
  const out = [];
  function text(it) {
    count++;
    return names.get(it) ?? (typeof it === "object" ? Object.values(it).map(text).join() : String(it));
  }
  out.push(text(value), count, keys.length);
  return [out.join(";"), text];
}

export function usedFirst(log) {
  const early = later;
  const name = "constant";
  function later() {
    return name;
  }
  log(early(), later === early, later.name, later.length);
}

export function tooEarly(log, call) {
  try {
    call(read);
  } catch (error) {
    log(String(error));
  }
  const value = [1, 2];
  function read() {
    return value;
  }
  log(call(read).length);
}

export function sameStatement(log, call) {
  let value = 1,
    result = attempt(call, read);
  function read() {
    return value;
  }
  log(result, call(read));
  function attempt(call, it) {
    try {
      return call(it);
    } catch (error) {
      return error.name;
    }
  }
}

export function throughOthers(log) {
  log(first()());
  const constant = "late";
  function first() {
    return second;
  }
  function second() {
    try {
      return constant;
    } catch (error) {
      return error.name;
    }
  }
  log(first()(), second());
}

export function identity() {
  const made = [];
  for (let i = 0; i < 3; i++) made.push(same);
  const value = {};
  function same() {
    return value;
  }
  same.count = 1;
  made.push(same);
  return made.every((it) => it === same && it.count === 1 && it() === value);
}

export function leaves(early, log) {
  if (early) return log("left");
  const list = [1, 2, 3];
  function double(it) {
    return it * list.length;
  }
  return log(list.map(double).join(), [double].length);
}

export function loops(log) {
  const out = [];
  for (let i = 0; i < 2; i++) {
    const own = i * 10;
    out.push(inner);
    function inner() {
      return own + i;
    }
  }
  const total = out.map((it) => it());
  log(total.join());
}

export function mutual(log) {
  const depth = 5;
  function isEven(n) {
    return n === 0 ? true : run(isOdd, n - 1);
  }
  function isOdd(n) {
    return n === 0 ? false : run(isEven, n - 1);
  }
  function run(it, n) {
    return it(Math.min(n, depth));
  }
  log(isEven(4), run(isOdd, 4), run(isEven, 9));
}

export function replaced(log) {
  const before = change;
  function change() {
    return "declared";
  }
  change = () => "assigned";
  log(before(), change());
}

export function twice(log) {
  log(same());
  function same() {
    return "first";
  }
  const it = same;
  function same() {
    return "second";
  }
  log(it());
}

export function fields(log) {
  const label = "fields";
  this.first = describe;
  this.second = 2;
  const extra = "!";
  this.third = shout;
  function describe() {
    return label;
  }
  function shout() {
    return label + extra;
  }
  log(this.first(), this.second, this.third());
}

export async function waits(log) {
  const before = "before";
  await null;
  const after = "after";
  function both() {
    return before + after;
  }
  log([both].map((it) => it()).join());
}

/** The functions keep objects alive while nothing else does. */
export async function waitsInTurn(log, collect) {
  const list = [{ name: "a" }, { name: "b" }];
  await null;
  collect();
  for (const it of list) {
    await null;
    log(it.name);
  }
  const suffix = { text: "!" };
  function name(it) {
    return it.name + suffix.text;
  }
  function last() {
    return [list[1]].map(name);
  }
  for (let i = 0; i < 2; i++) {
    collect();
    await null;
    log(list.map(name).join(), [last].map((it) => it()).join());
  }
  return last;
}

export async function* yieldsInTurn(count) {
  const list = [];
  for (let i = 0; i < count; i++) {
    list.push({ i });
    yield i;
  }
  function read(it) {
    return it.i + list.length;
  }
  yield list.map(read).join();
  await null;
  yield [read, read].map((it) => it(list[0])).join();
}

export function* yields() {
  const before = 1;
  yield before;
  const after = 2;
  function both() {
    return before + after;
  }
  yield [both][0]();
}

export function evaluated(log) {
  const value = "seen";
  function hidden() {
    return value;
  }
  log(eval("[hidden][0]()"));
}

export function switches(kind, log) {
  switch (kind) {
    case "a":
      log([made][0]());
      break;
    case "b":
      const value = "b";
      function made() {
        try {
          return value;
        } catch (error) {
          return error.name;
        }
      }
      log([made][0]());
  }
}
