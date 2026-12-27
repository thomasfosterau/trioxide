// Results of one type that are passed on as results of another once a test found out that they have
// no value, which must not make both types one.
type Result<T, E = string> = { ok: true; value: T } | { ok: false; error: E };
const ok = <T,>(value: T): Result<T, never> => ({ ok: true, value });
const err = <E,>(error: E): Result<never, E> => ({ ok: false, error });

class Item {
  constructor(
    readonly name: string,
    readonly price: number,
    readonly count: number,
  ) {}
  total() {
    return this.price * this.count;
  }
}
class Order {
  constructor(readonly items: Item[]) {}
  total() {
    return this.items.reduce((sum, item) => sum + item.total(), 0);
  }
}

function parseCount(text: string): Result<number> {
  const value = Number(text);
  if (Number.isNaN(value)) return err(`${text} is not a number`);
  return ok(value);
}
function parseItem(line: string): Result<Item> {
  const [name, price, count] = line.split(" ");
  const amount = parseCount(count ?? "none");
  if (!amount.ok) return amount;
  const cost = parseCount(price!);
  return cost.ok ? ok(new Item(name!, cost.value, amount.value)) : cost;
}
function parseOrder(text: string): Result<Order> {
  const items: Item[] = [];
  for (const line of text.split("\n")) {
    const item = parseItem(line);
    if (item.ok === false) {
      return item;
    } else {
      items.push(item.value);
    }
  }
  return ok(new Order(items));
}

// Tags that are texts, tests with `in`, chains, and more than one literal left.
type Answer<T> =
  | { kind: "data"; data: T; at: number }
  | { kind: "failed"; reason: string; code: number }
  | { kind: "waiting"; since: number };
function numbers(n: number): Answer<number> {
  if (n % 3 === 0) return { kind: "failed", reason: `no ${n}`, code: n };
  if (n % 3 === 1) return { kind: "waiting", since: n };
  return { kind: "data", data: n, at: n * 2 };
}
function items(n: number): Answer<Item> {
  const found = numbers(n);
  if (found.kind === "failed") return found;
  if ("since" in found) return found;
  return { kind: "data", data: new Item("n", found.data, 2), at: found.at };
}
function either(n: number): Answer<Item> {
  const found = numbers(n);
  if (found.kind !== "data") return found;
  return { kind: "data", data: new Item("e", found.data, 3), at: found.at };
}
const arrow = (n: number): Answer<Item> => {
  const found = numbers(n);
  return found.kind === "data"
    ? { kind: "data", data: new Item("a", found.data, 4), at: 0 }
    : found.kind === "waiting"
      ? found
      : found;
};
function tell(answer: Answer<Item>): string {
  switch (answer.kind) {
    case "data":
      return `${answer.data.name} ${answer.data.total()} ${answer.at}`;
    case "failed":
      return `${answer.reason} ${answer.code}`;
    case "waiting":
      return `since ${answer.since}`;
  }
}

// Objects that the program compares or changes stay the same ones.
type Step<T> = { done: false; value: T } | { done: true; note: string };
const end: Step<never> = { done: true, note: "end" };
function first(n: number): Step<number> {
  return n > 1 ? end : { done: false, value: n };
}
function second(n: number): Step<Item> {
  const step = first(n);
  if (step.done) return step;
  return { done: false, value: new Item("s", step.value, 1) };
}
type Try<T> = { good: true; value: T } | { good: false; tries: number };
const shared: { good: false; tries: number } = { good: false, tries: 0 };
function start(n: number): Try<number> {
  return n > 0 ? { good: true, value: n } : shared;
}
function next(n: number): Try<Item> {
  const found = start(n);
  if (!found.good) return found;
  return { good: true, value: new Item("t", found.value, 1) };
}

// The properties and their order are the same.
type Shown<T> = { ok: true; value: T } | { ok: false; error: string; at: number };
function parseShown(text: string): Shown<number> {
  const value = Number(text);
  if (Number.isNaN(value)) return { ok: false, error: text, at: 3 };
  return { ok: true, value };
}
class Seen {
  constructor(readonly count: number) {}
}
function show(text: string): Shown<Seen> {
  const found = parseShown(text);
  if (!found.ok) return found;
  return { ok: true, value: new Seen(found.value) };
}

// A function that is declared below a test can run before it.
function early(n: number): string {
  const found = parseCount(n > 1 ? "x" : "4");
  const before = tellFound();
  if (!found.ok) return `${before} ${found.error}`;
  return `${before} ${found.value}`;
  function tellFound() {
    const again: Result<Item | number> = found;
    return again.ok ? "fine" : again.error;
  }
}

export function main() {
  const lines = ["pen 2 3\nink 5 1", "pen 2 x\nink", "pen two 3", "cap 1"];
  for (const text of lines) {
    const order = parseOrder(text);
    console.log(order.ok ? order.value.total() : order.error);
  }
  for (let n = 0; n < 6; n++) console.log(tell(items(n)), tell(either(n)), tell(arrow(n)));
  for (const text of ["7", "seven"]) {
    const shown = show(text);
    console.log(Object.keys({ ...shown }).join(), JSON.stringify(shown));
  }
  console.log(second(2) === end, second(3) === second(4), second(1) === end);
  const held = next(0);
  if (!held.good) held.tries++;
  const other = next(-1);
  console.log(other.good || other.tries, shared.tries, next(2).good);
  console.log(early(1), early(2));
}
