// `var`s that functions declared next to them use, which exist before the `var`s have a value.

/** As bundlers write constants: only called once both have a value. */
function flatten(value: any): string {
  var parts: string[] = [];
  var places = new Map<string, number[]>();
  function append(part: string): void {
    var index = parts.length;
    parts.push(part);
    var others = places.get(part);
    if (others) others.push(index);
    else places.set(part, [index]);
  }
  function visit(it: any): void {
    if (typeof it === "string") append(it);
    else for (var i = 0; i < it.length; i++) visit(it[i]);
  }
  visit(value);
  return parts.join(" ") + [...places.values()].join("|");
}

function calledBefore(): unknown[] {
  var out: unknown[] = [read()];
  var value = 1;
  function read(): unknown {
    return typeof value;
  }
  out.push(read());
  return out;
}

/** `through` is what is called too early. */
function calledBeforeByAnother(): unknown[] {
  var first = through();
  var value = "set";
  function read(): unknown {
    return value ?? "nothing yet";
  }
  function through(): unknown {
    return read();
  }
  return [first, through()];
}

function calledByItsValue(): unknown[] {
  var value: unknown = [inner(), 1];
  function inner(): unknown {
    return value;
  }
  return [value, inner() === value];
}

/** Given away before the variable has a value, and called before and after. */
function passedOn(): unknown[] {
  var reads = [read];
  var before = reads.map((it) => it());
  var value = 5;
  function read(): unknown {
    return value;
  }
  return [before, reads.map((it) => it())];
}

/** Each round starts with the value of the one before. */
function inRounds(): unknown[] {
  var out: unknown[] = [];
  for (var i = 0; i < 3; i++) {
    var last = keep(i);
  }
  function keep(it: number): number {
    out.push(last);
    return it * 2;
  }
  return out;
}

function changedByBoth(): unknown[] {
  var count = 0;
  function add(): number {
    count += 1;
    return count < 5 ? add() : count;
  }
  count = 2;
  add();
  count *= 10;
  return [count, add(), count, typeof never];
  var never = 1;
  function unused(): unknown {
    return never;
  }
}

function onlyInOneCase(kind: number): unknown {
  switch (kind) {
    case 0:
      var value: string = "given";
      return read();
    default:
      return read();
  }
  function read(): unknown {
    return value;
  }
}

/** The functions are kept, so they share the variables with the call that made them. */
function kept(): { next(): number; reset(): void; all: () => number[] } {
  var numbers: number[] = [];
  var next = 1;
  function advance(): number {
    numbers.push(next);
    return next++;
  }
  function reset(): void {
    next = 1;
  }
  return { next: advance, reset, all: () => numbers };
}

async function awaited(): Promise<unknown[]> {
  var seen: unknown[] = [];
  var later = Promise.resolve().then(note);
  await later;
  var done = "done";
  function note(): void {
    seen.push(done);
  }
  note();
  return seen;
}

/** What minifiers make of a bundler's modules: only some of a `var`'s variables are constants. */
function modules(name: string): unknown {
  var other,
    made: Record<string, (module: any, load: any) => void> = {
      one(module) {
        module.exports = 1;
      },
      two(module, load) {
        module.exports = load("one") + 1;
      },
    },
    cache: Record<string, { exports: unknown }> = {};
  function load(it: string): unknown {
    var found = cache[it];
    if (found !== undefined) return found.exports;
    var module = (cache[it] = { exports: {} });
    made[it]!(module, load);
    return module.exports;
  }
  load.count = 0;
  return [other, load(name), Object.keys(cache).length, (other = 2)];
}

/** Functions that use their own name in others that they make. */
function named(list: unknown[]) {
  return function visit(it: any, depth: number): any {
    if (Array.isArray(it)) return it.map((item) => () => visit(item, depth + 1));
    list.push([it, depth, visit.name, visit.length]);
    return depth;
  };
}

export async function main(): Promise<void> {
  console.log(flatten(["a", ["b", ["a"]], "c"]), flatten("x"));
  console.log(calledBefore(), calledBeforeByAnother(), calledByItsValue(), passedOn());
  console.log(inRounds(), changedByBoth(), onlyInOneCase(0), onlyInOneCase(1));
  const counter = kept();
  counter.next();
  counter.next();
  counter.reset();
  console.log(counter.next(), counter.all());
  console.log(modules("two"), modules("one"));
  console.log(await awaited());
  const seen: unknown[] = [];
  const visit = named(seen);
  const makers = visit(["a", ["b"]], 0);
  console.log(makers[0](), makers[1]()[0](), seen, visit(1, 7));
}
