// Functions that constants at the top of a module hold, and that something needs the object of.
import { area, countdown, half, held, twice } from "./shared.js";

const isEven = (n: number): boolean => n === 0 || !isEven(n - 1);
const describe = function (value: any, suffix: any) {
  return `${typeof value}${suffix}` + (isEven(4) ? later(value) : "");
};

function early() {
  const errors: string[] = [];
  for (const attempt of [() => describe(1, "!"), () => typeof later, () => later(1)]) {
    try {
      errors.push(String(attempt()));
    } catch (error) {
      errors.push(String(error));
    }
  }
  return errors;
}
const before = early();
const later = (value: any) => `<${value}>`;
const { length } = later;

// The dead zone comes before the arguments are evaluated.
const order: string[] = [];
const note = (text: string) => {
  order.push(text);
  return text;
};
try {
  last(note("argument"));
} catch (error) {
  order.push((error as Error).name);
}
const last = (text: string) => text;

export function main() {
  console.log(before, length, order);
  const all: any[] = [isEven, describe, later, note, last, area, twice];
  console.log(all.map((it) => `${it.name}/${it.length}`));
  console.log(describe("a", 1), describe(undefined, null), new (describe as any)(1, 2));
  console.log(area(2, 3), (area as any)(2), all[5](4, 5), twice(area)(1, 2), half(3), held.half === half);
  console.log([5, 6].map(isEven), countdown(3), "prototype" in describe, "prototype" in later);
  (later as any).extra = 1;
  console.log(Object.keys(later), later === all[2], last("z"));
}
