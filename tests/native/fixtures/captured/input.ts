// Variables that functions capture, whose types are known.

let calls = 0;
let last = "none";
let isOpen = false;
export let exported = 1;

function record(name: string): number {
  calls++;
  last = name;
  isOpen = !isOpen;
  exported += calls;
  return calls;
}

// Held, so that these are function objects or structs rather than plain functions.
const actions: (() => unknown)[] = [];
const run = () => actions.splice(0).map((action) => action());

function constants(factor: number, name: string, isOn: boolean, missing?: number, note?: string): void {
  const doubled = factor * 2;
  const text = `${name}!`;
  const first = [1, 2, 3][factor];
  const letter = text[factor];
  const flag = isOn && factor > 1;
  actions.push(
    () => [factor, name, isOn, missing, note],
    () => [doubled + 1, text.length, text + doubled, first, letter, flag, !flag],
    () => () => `${doubled}${text}${first ?? "none"}${letter ?? "none"}${missing ?? "none"}${note ?? "none"}`,
  );
  console.log(...run().map((it) => (typeof it === "function" ? it() : it)));
}

function counters(): void {
  let total = 0;
  let text = "";
  let isEven = true;
  let maybe: number | undefined;
  let word: string | undefined;
  const add = (by: number) => {
    total += by;
    text += by;
    isEven = !isEven;
    if (by > 1) maybe = (maybe ?? 0) + by;
    if (by > 2) word = `${word ?? ""}${by}`;
    return total++;
  };
  actions.push(() => add(1), () => add(2), () => add(3), () => --total);
  const before = [total, text, isEven, maybe, word];
  console.log(before, run(), total, text, isEven, maybe, word);
  total = NaN;
  console.log(add(1), total, Object.is((total = -0), -0), total);
}

function loops(): void {
  for (let i = 0; i < 3; i++) actions.push(() => i++, () => i);
  for (const name of ["a", "b"]) actions.push(() => name + name.length);
  for (const key in { x: 1, y: 2 }) actions.push(() => key);
  for (var shared = 0; shared < 2; shared++) actions.push(() => shared);
  console.log(run());
  // Each round has its own copy, which only what is before and after its body changes.
  for (let i = 0, text = "", half: number | undefined; i++ < 3; text += i, half = i / 2) {
    actions.push(() => [i, text, half], () => () => text + i);
    if (i === 2) continue;
    [i].forEach((it) => actions.push(() => it + i));
  }
  for (let [i, end] = [0, 3]; i < end; [i, end] = [i + 2, end + 1]) actions.push(() => [i, end], () => new (class { at = i })().at);
  // These see changes: one made in the body, and one made by a function of the head.
  for (let i = 0; i < 4; i++) {
    actions.push(() => i);
    if (i === 1) i++;
  }
  for (let i = 0, next = () => i++; i < 3; next(), i++) actions.push(() => i);
  // Functions of the head hold the first copy.
  for (let i = 0, first = () => i; i < 2; i++) actions.push(() => i, first);
  console.log(run().map((it) => (typeof it === "function" ? it() : it)));
}

function early(): void {
  const read = () => later;
  actions.push(read);
  try {
    run();
  } catch (error) {
    console.log(String(error));
  }
  let later = 1;
  actions.push(read, () => hoisted);
  console.log(run());
  later = 2;
  var hoisted = 3;
  actions.push(read, () => hoisted);
  console.log(run());
}

function* generated(limit: number): Generator<number> {
  let sum = 0;
  const add = (it: number) => (sum += it);
  actions.push(() => sum);
  for (let i = 0; i < limit; i++) yield add(i);
}

async function later(step: number): Promise<number> {
  let sum = step;
  const add = () => {
    sum += step;
    return sum;
  };
  actions.push(add);
  await null;
  run();
  return sum;
}

function classes(step: number, unit: string): void {
  let made = 0;
  class Counter {
    static unit = unit;
    readonly id = ++made;
    value = step;
    next = () => `${(this.value += step)}${unit}`;
    get made(): number {
      return made;
    }
  }
  const counters = [new Counter(), new Counter()];
  actions.push(() => counters.map((it) => [it.id, it.next(), it.made]), () => Counter.unit);
  console.log(run());
}

// The value isn't what its type says, and only `any` can bring it here.
function chained(list: Map<string, { size: () => number }>): number {
  let total = 0;
  const add = (name: string) => {
    total += list.get(name)?.size() ?? 100;
  };
  actions.push(() => add("a"), () => add("b"));
  run();
  return total;
}

export async function main(): Promise<void> {
  console.log(record("one"), record("two"), calls, last, isOpen, exported);
  constants(1, "ab", true);
  constants(2, "", false, 5, "note");
  counters();
  loops();
  early();
  console.log([...generated(4)], run());
  console.log(await later(2));
  classes(3, "px");
  console.log(chained(new Map([["a", { size: () => 7 }]])));
}
