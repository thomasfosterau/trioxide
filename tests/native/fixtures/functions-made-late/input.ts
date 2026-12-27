// Function declarations that are values too are only made where something first needs them.

import * as declared from "./declared.js";

interface Counter {
  add(x: number): void;
  total(): number;
  each(call: (x: number) => void): void;
}

function counter(start: number): Counter {
  const list: number[] = [start];
  let sum = start;
  const limit = start * 3;
  function add(x: number): void {
    if (x < limit) list.push(x);
    sum += x;
  }
  function total(): number {
    return sum + list.length;
  }
  function each(call: (x: number) => void): void {
    for (const x of list) call(x);
  }
  return { add, total, each };
}

/** The first of these uses the second, which uses a constant. */
function chained(log: (...args: unknown[]) => void): void {
  const words: string[] = ["a", "b"];
  function outer(prefix: string): string[] {
    return words.map((it) => prefix + inner(it));
  }
  function inner(word: string): string {
    return word + words.length;
  }
  const both: ((it: string) => unknown)[] = [outer, inner];
  log(both.map((it) => String(it("x"))).join(" "));
}

function early(log: (...args: unknown[]) => void): void {
  const calls: (() => string)[] = [];
  const attempt = (): string => {
    try {
      return calls[0]!();
    } catch (error) {
      return (error as Error).name;
    }
  };
  calls.push(text);
  log(attempt());
  const constant: string = "constant";
  function text(): string {
    return constant;
  }
  log(attempt());
}

function each(run: (log: (...args: unknown[]) => void) => unknown): string {
  const lines: string[] = [];
  run((...args) => lines.push(args.join(" ")));
  return lines.join(" | ");
}

export async function main(): Promise<unknown> {
  const count = counter(3);
  for (let i = 0; i < 12; i++) count.add(i);
  let seen = 0;
  count.each((x) => {
    seen += x;
  });
  const shared = { a: 1 };
  const [text, function_] = declared.walks({ x: shared, y: [shared, 2] }) as [string, (it: unknown) => string];
  let failure = "";
  try {
    declared.walks({ p: { q: null } });
  } catch (error) {
    failure = String(error);
  }
  const call = (it: () => unknown): unknown => it();
  const waited: string[] = [];
  await declared.waits((...args: unknown[]) => waited.push(args.join(" ")));
  const garbage: unknown[] = [];
  const collect = (): void => {
    for (let i = 0; i < 5000; i++) {
      const it: { self?: unknown } = {};
      it.self = it;
      garbage[i % 10] = it;
    }
  };
  const last = await declared.waitsInTurn((...args: unknown[]) => waited.push(args.join(" ")), collect);
  waited.push(last().join());
  for await (const it of declared.yieldsInTurn(3)) waited.push(String(it));
  return {
    count: [count.total(), seen],
    walks: [text, function_(shared), function_([1, { b: 2 }]), failure],
    chained: each(chained),
    early: each(early),
    usedFirst: each(declared.usedFirst),
    tooEarly: each((log) => declared.tooEarly(log, call)),
    sameStatement: each((log) => declared.sameStatement(log, call)),
    throughOthers: each(declared.throughOthers),
    identity: declared.identity(),
    leaves: [each((log) => declared.leaves(true, log)), each((log) => declared.leaves(false, log))],
    loops: each(declared.loops),
    mutual: each(declared.mutual),
    replaced: each(declared.replaced),
    twice: each(declared.twice),
    fields: each((log) => new (declared.fields as unknown as new (log: unknown) => object)(log)),
    waited,
    yields: [...declared.yields()],
    evaluated: each(declared.evaluated),
    switches: [each((log) => declared.switches("a", log)), each((log) => declared.switches("b", log))],
  };
}
