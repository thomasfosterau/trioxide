// @ts-nocheck
// Rest parameters that are only passed on or read, which need no array, and some that do.

const log = [];

function show(...values) {
  log.push(values.map((value) => (value === undefined ? "undefined" : JSON.stringify(value))).join(" "));
}

const target = {
  name: "target",
  join(...parts) {
    return `${this.name}:${parts.length}:${parts.join("|")}`;
  },
  first(a, b: any = "default") {
    return [this === target, a, b, arguments.length];
  },
};

// Unknown functions, as members, parameters and results.
const wrap = (original) => (...args) => original(...args);
const bound = (original, self) => function (...args) {
  return original.apply(self, args);
};
const partial = (original, ...bound) => (...args) => original(...bound, ...args);
const around = (original) => (...args) => original("before", ...args, "after", ...args);

function forward(callee, ...args) {
  return callee(...args);
}
function forwardTwice(callee, ...args) {
  return [forward(callee, ...args), forward(callee, 0, ...args), forward(callee, ...args, ...args)];
}

function counted(...args) {
  return args.length > 1 ? args[1] : args.length;
}
function sum(...args) {
  let total = 0;
  for (let index = 0; index < args.length; index += 1) total += args[index];
  return total;
}
function odd(key, ...args) {
  return [args[key], args[-1], args[0.5], args[99], args["1"], args.length];
}

class Emitter {
  handlers = [];
  on(handler) {
    this.handlers.push(handler);
    return this;
  }
  emit(name, ...args) {
    for (const handler of this.handlers) handler.call(this, name, ...args);
    for (const handler of this.handlers) handler.apply(this, args);
    return args.length;
  }
  make(Class, ...args) {
    return new Class(...args);
  }
}

class Pair {
  constructor(...args) {
    this.values = [...args];
    this.copy = { ...args };
    this.mixed = [0, ...args, , ...args];
  }
}
class Triple extends Pair {
  constructor(...args) {
    super(...args, "third");
  }
}
class Same extends Pair {
  constructor(...args) {
    super(...args);
  }
}
class Failure extends Error {
  constructor(...args) {
    super(...args);
    this.count = args.length;
  }
}

// These need the array.
function kept(...args) {
  return args;
}
function changed(...args) {
  args[0] = "changed";
  args.push("more");
  return target.join(...args);
}
function captured(...args) {
  return () => args.length + target.join(...args);
}
function assigned(...args) {
  args = args.slice(1);
  return target.join(...args);
}
function* generated(...args) {
  yield target.join(...args);
  yield args.length;
}
async function later(...args) {
  await null;
  return target.join(...args);
}
function defaulted(...[first, second = "none"]) {
  return target.join(first, second);
}

// The callee gets a copy, whatever it does with it.
function meddle(...args) {
  const seen = (function () {
    arguments[0] = "other";
    return arguments.length;
  })(...args);
  const list = kept(...args);
  list[0] = "list";
  return [seen, args[0], target.join(...args)];
}

function reassigns(value) {
  const call = (...args) => {
    value = "after";
    return target.join(...args);
  };
  return [call(value, value), value];
}

function letters() {
  return new Set(["x", "y"]);
}

function attempt(run) {
  try {
    return run();
  } catch (error) {
    return `${error.name}: ${error.message}`;
  }
}

function deep(depth, ...args) {
  return depth === 0 ? target.join(...args) : deep(depth - 1, ...args, depth);
}

export async function main() {
  show(wrap(target.first)(1), wrap((...all) => all)(1, "two", null, undefined));
  show(bound(target.first, target)(1, 2, 3), bound(target.join, target)());
  show(partial(target.join.bind(target), 1, 2)(3, 4), partial(sum)(), partial(sum, 1)(2));
  show(around(target.join.bind(target))("x", "y"), around(kept)());
  show(forward(kept), forward(kept, 1), forward(sum, 1, 2, 3), forwardTwice(kept, "a", "b"));
  show(forward(Math.max, 3, 9, 4), forward(target.join.bind(target), ...letters(), ..."zw"));
  show(counted(), counted(1), counted(1, "second"), sum(), sum(1, 2, 3.5));
  show(odd(0, "a", "b"), odd("length", "a"), odd("nothing"), typeof odd("map", 1)[0]);

  const emitter = new Emitter();
  emitter.on((...args) => show("arrow", ...args)).on(function (name, ...args) {
    show("function", this === emitter, name, args);
  });
  show(emitter.emit("event"), emitter.emit("event", { a: 1 }, [2]));
  show(emitter.make(Pair, 1, 2), emitter.make(Date, 0), emitter.make(Triple));
  show(new Triple("one", "two"), new Same("s"), new Pair(...letters()));

  const failure = new Failure("message", { cause: "reason" });
  show(failure.message, failure.cause, failure.count, new Failure().message);

  show(kept(1, 2), changed("a", "b"), captured("a", "b")(), assigned("a", "b"));
  show([...generated(1, 2)], await later("a", "b"), defaulted("a"), defaulted());
  show(meddle("a", "b"), reassigns("first"), deep(3, "end"));

  show(attempt(() => wrap(undefined)(1)), attempt(() => forward({ a: 1 }, 1, 2)));
  show(attempt(() => bound(3, null)(1)), attempt(() => forward(kept, ...null)));
  show(wrap.length, forward.length, wrap(kept).length, emitter.emit.length);
  console.log(log.join("\n"));
}
