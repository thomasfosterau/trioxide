import { before, half, nameNow } from "./cycle.js";

// Functions that read a `var` before its declaration runs, in this module and in a cycle of them.

export function show(count: number): string {
  for (let index = 0; index < count; index++) if (index === 7) return "no";
  return `label is ${label} ${typeof label} ${typeof total} ${total}`;
}

const first = show(3);
var label: string | undefined = "tree" + first.length;
var total: number | undefined = first.length;

export const early = half(9);
export const cycle = nameNow();

/** The function gets the variable from a call before its declaration. */
function passed(): string {
  function read() {
    return later;
  }
  const own = read();
  var later = 1;
  return `${own} ${read() + 1}`;
}

/** The `var` of a function, which one inside reads before and after. */
function inside(count: number): unknown[] {
  function read(): number {
    return value;
  }
  const all: unknown[] = [read()];
  if (count === 0) return all;
  var value = count;
  all.push(read());
  return all;
}

export function main(): void {
  console.log([0, 1, 2].map((count) => inside(count)));
  console.log(before, first, passed());
  console.log(show(4), show(2));
  console.log(early, cycle, nameNow());
  // Now nothing is known of the methods of Strings.
  const text = Object.getPrototypeOf("text");
  text.shout = function (this: string) {
    return `${this}!`;
  };
  console.log((label as unknown as { shout(): string }).shout());
  delete text.shout;
}
