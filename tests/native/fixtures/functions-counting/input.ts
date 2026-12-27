// @ts-nocheck
// Functions without objects that read `arguments.length`.
const UNSET = Symbol();

function derived(get) {
  let value = UNSET;
  return function (next) {
    if (arguments.length > 0) value = next;
    return value === UNSET ? get() : value;
  };
}

function row(product) {
  const available = derived(() => product.stock > 0);
  const label = derived(() => (available() ? `${product.stock} left` : "sold out"));
  const before = label();
  label(undefined);
  const missing = label();
  label("custom");
  return [before, missing, label(), available(1, 2, 3), available()];
}

/** A kind of which only some functions count. */
function pick(kind) {
  let last = 0;
  if (kind === 0) {
    return function (a) {
      last += arguments.length;
      return a === undefined ? last : last + a;
    };
  }
  if (kind === 1) return (a) => (a === undefined ? -1 : a * 2);
  return function (a, b) {
    return arguments.length * 100 + (b ?? 0) + (a ?? 0);
  };
}

/** In fields, on objects and in arrays. */
class Box {
  constructor(log) {
    this.size = function () {
      log.push(arguments.length);
      return arguments.length;
    };
    this.next = null;
  }
}

function counter(start: number) {
  return {
    total: start,
    add: function (by: number) {
      this.total += arguments.length === 0 ? 1 : by;
      return this.total;
    },
  };
}

function nested() {
  return function () {
    const outer = arguments.length;
    const inner = function (x) {
      return outer * 10 + arguments.length + (x ?? 0);
    };
    return inner() + inner(5) + inner(5, 6);
  };
}

function twice(f) {
  return f() + f(1) + f(undefined, 2);
}

/** Defaults and rest parameters don't count, and neither does what the callee ignores. */
function lengths() {
  const order = [];
  const f = function (a) {
    return `${arguments.length}:${a}`;
  };
  const list = [f(), f((order.push("a"), 1)), f(1, (order.push("b"), 2), (order.push("c"), 3))];
  return [list, order];
}

function optional(f) {
  return f?.() ?? "none";
}

export function main() {
  const log = [];
  const box = new Box(log);
  const sized = [box.size(), box.size(1), box.size(1, 2)];
  const kinds = [0, 1, 2].map((kind) => {
    const f = pick(kind);
    return [f(), f(3), f(3, 4)];
  });
  const total = counter(5);
  const counting = function (x) {
    return x + arguments.length;
  };
  const mapped = [1, 2, 3].map(counting);
  const sorted = [3, 1, 2].sort(function (a, b) {
    return arguments.length === 2 ? a - b : 0;
  });
  const reduced = [1, 2, 3].reduce(function (a, b) {
    return a + b + arguments.length;
  }, 0);
  const some: any = { f: derived(() => 7) };
  const key = "f";
  const others = new Map<string, any>([["sum", (...all) => all.length * 100], ["max", Math.max]]);
  return {
    rows: [row({ stock: 0 }), row({ stock: 3 })],
    kinds,
    sized,
    log,
    totals: [total.add(), total.add(3), total.add(undefined)],
    nested: [nested()(), nested()(1, 2)],
    twice: twice(counting),
    twiceArrow: twice((x) => (x === undefined ? 0 : x)),
    twiceOther: [twice(others.get("sum")), twice(others.get("max"))],
    lengths: lengths(),
    optional: [optional(undefined), optional(derived(() => 1))],
    mapped,
    sorted,
    reduced,
    dynamic: [some[key](), some[key](4), some[key]()],
    applied: [counting.apply(null, [1, 2, 3]), counting.call(null, 1), Reflect.apply(counting, null, [])],
    spread: counting(...[1, 2, 3, 4]),
    length: derived(() => 1).length,
  };
}
