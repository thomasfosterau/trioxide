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

export function main(): void {
  console.log(before, first);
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
