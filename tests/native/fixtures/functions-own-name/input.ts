// Functions that use the constant that holds them get themselves from the call, and don't refer
// to themselves through that constant.

const out: unknown[] = [];
const log = (...values: unknown[]) => out.push(values.map(String).join(" "));

type Listener = (value: any) => void;
const listeners = new Map<string, Set<any>>();
function on(name: any, listener: any) {
  if (!listeners.has(name)) listeners.set(name, new Set());
  listeners.get(name)!.add(listener);
}
function off(name: any, listener: any) {
  return listeners.get(name)!.delete(listener);
}
function emit(name: any, value: any) {
  for (const it of [...(listeners.get(name) ?? [])]) it(value);
}

/** Removes itself, and is returned too. */
function once(name: any, then: any): any {
  const cancel: any = (value: any) => {
    log("removed", off(name, cancel));
    then(value);
  };
  on(name, cancel);
  return cancel;
}

/** Passed as a value to a method, and called by a function below it. */
function walk(value: any): any {
  const seen: any[] = [];
  function visit(it: any, index?: any): any {
    seen.push(it);
    if (Array.isArray(it)) it.forEach(visit);
    const again = () => visit;
    return again;
  }
  const result: any = visit(value);
  return [seen.length, result() === visit];
}

/** Two that use each other, and themselves. */
function pair(n: any): any {
  const even: any = (it: any) => (it === 0 ? [even, odd] : odd(it - 1));
  const odd: any = (it: any) => (it === 0 ? [odd, even] : even(it - 1));
  const [first, second] = even(n);
  return [first === even, second === odd, first === odd, second === even];
}

/** One per round, which calls a function outside it that uses the variable too. */
function rounds(): any {
  const all: any[] = [];
  for (let i = 0; i < 3; i++) {
    const self: any = () => [i, all.indexOf(self), find()];
    const find = () => all.indexOf(self);
    all.push(self);
  }
  return all.map((it) => it());
}

/** Reads it too early, from a function around it that doesn't call it. */
function early(): any {
  const peek = () => self;
  let name;
  try {
    peek();
  } catch (error: any) {
    name = error.name;
  }
  const self: any = () => self;
  return [name, peek() === self, self() === self];
}

/** Has another value later, so it isn't always the function that runs. */
function replaced(): any {
  let self: any = () => self;
  const first = self;
  self = () => "other";
  return [first() === first, first()()];
}

function replacedDeclaration(): any {
  function self(): any {
    return self;
  }
  const first: any = self;
  // @ts-expect-error
  self = 5;
  return first();
}

/** Parameters and variables of the same name hide it. */
function hidden(): any {
  const self: any = (self: any) => self;
  const other: any = () => {
    const inner = other;
    {
      const other = 1;
      return [inner === self, inner(1) === undefined, other];
    }
  };
  const third: any = (stop: any) => (stop ? 3 : [typeof third, third(true)]);
  return [self(7), third()];
}

/** `this`, `arguments` and `new` don't change which function it is. */
function bound(): any {
  function Part(this: any, value: any): any {
    if (!(this instanceof (Part as any))) return new (Part as any)(value);
    this.value = value;
    this.isPart = (it: any) => it instanceof (Part as any);
    return undefined;
  }
  const make: any = Part;
  const part = make(3);
  const method: any = function (this: any) {
    return [this?.name, arguments.length, method.length, method.tag];
  };
  method.tag = "tag";
  const other = method.bind({ name: "bound" });
  return [part.value, part.isPart(part), part.isPart({}), method.call({ name: "a" }, 1), other()];
}

/** Functions below it use it. */
function deep(): any {
  const self: any = (depth: any) => {
    const inner = () => () => (depth ? self(depth - 1) : self);
    return inner()();
  };
  return self(4) === self;
}

/** Async functions and generators, which use it after they waited. */
async function waiting(): Promise<any> {
  const steps: any[] = [];
  const next: any = async (left: any) => {
    steps.push(left);
    await null;
    if (left > 0) return Promise.resolve(left - 1).then(next);
    const same = async () => (await null, next);
    return (await same()) === next;
  };
  const done = await next(3);
  const generate: any = function* (left: any): any {
    yield left;
    if (left > 0) yield* generate(left - 1);
    yield typeof generate;
  };
  const stream: any = async function* (left: any): any {
    yield left;
    await null;
    if (left > 0) yield* stream(left - 1);
  };
  const streamed: any[] = [];
  for await (const it of stream(2)) streamed.push(it);
  return [steps, done, [...generate(2)], streamed];
}

/** Repeats itself with a timer. */
function repeat(times: any): Promise<any> {
  return new Promise((resolve) => {
    let count = 0;
    const tick: any = () => {
      if (++count === times) resolve(count);
      else setTimeout(tick, 0);
    };
    setTimeout(tick, 0);
  });
}

/** One among many variables that functions share. */
function many(listener: any): any {
  let a: any = 1, b: any = 2, c: any = 3, d: any = 4;
  const remove: any = () => off("many", remove);
  let e: any = 5, f: any = 6, g: any = 7, h: any = 8, i: any = 9;
  const change: any = () => {
    [a, b, c, d, e, f, g, h, i] = [b, c, d, e, f, g, h, i, a];
    listener(change);
    return [a, b, c, d, e, f, g, h, i].join("");
  };
  on("many", remove);
  return [change(), remove(), remove(), change()];
}

/** Classes with methods that use the class, and functions in object literals. */
function members(): any {
  const api: any = {
    start(value: any) {
      const stop: any = () => (api.stopped = [value, stop === api.stop]);
      api.stop = stop;
      return stop;
    },
  };
  api.start(5)();
  return api.stopped;
}

/** Code that is evaluated sees and changes the variables. */
function evaluated(): any {
  const self: any = (code: any) => eval(code);
  function other(code: any): any {
    eval(code);
    return other;
  }
  const first: any = other;
  return [self("self") === self, first("other = 5"), typeof other];
}

export async function main() {
  const first = once("a", (value: any) => log("a", value));
  emit("a", 1);
  emit("a", 2);
  on("a", first);
  emit("a", 3);
  log(JSON.stringify(walk([1, [2, 3], []])));
  log(pair(3), pair(4));
  log(JSON.stringify(rounds()));
  log(early(), replaced(), replacedDeclaration());
  log(hidden(), JSON.stringify(bound()), deep());
  log(members());
  log(many(() => {}));
  log(JSON.stringify(evaluated()));
  log(JSON.stringify(await Promise.all([waiting(), repeat(3)])));
  return out;
}
