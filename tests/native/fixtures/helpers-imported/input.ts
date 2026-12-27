// Small functions of other modules, which are copied to where they are called.
import otherwise, {
  callsSoFar,
  change,
  changing,
  counted,
  depth,
  digits as decimal,
  first,
  given,
  kind,
  last,
  or,
  pair as makePair,
  template, twice,
} from "./utils.js";
import { describe, lastOf } from "./barrel.js";
import { early, hoisted, isMain } from "./cycle.js";
import { size } from "./shadowed.js";

interface Point {
  x: number;
  y: number;
}

function resolve(base: string, to: string): string {
  let segments: string[];
  segments = base.split("/");
  while (segments.length > 1 && last(segments) === "") segments.pop();
  for (const part of to.split("/")) {
    if (part === "..") segments.length > 1 ? segments.pop() : (segments = [""]);
    else if (part !== ".") segments.push(part);
  }
  return segments.join("/") || "/";
}

function inside(list: number[]): number {
  // Names here that the helpers use too.
  const more = 1;
  const n = 2;
  return twice(more + n) + twice(last(list)!);
}

export function main(): void {
  const points: Point[] = [{ x: 1, y: 2 }, { x: 3, y: 4 }];
  console.log(last(points)?.y, last([] as Point[])?.y, lastOf(["a", "b"]), first(points)?.x);
  console.log(resolve("/a/b/", "../c"), resolve("/", ".."), resolve("a", "./b/../c"));
  console.log(inside([1, 2, 3]), makePair(1, "b"), makePair(1, 2) === makePair(1, 2));
  console.log(counted("a"), counted("b"), callsSoFar());
  console.log(template() === template(), given());
  console.log(or(undefined), or(null, "x"), or(undefined, "x", 1, 2), otherwise(0), or(undefined, undefined));
  console.log(changing(), (change(), changing()));
  console.log(describe([1, 2]), describe(-0), describe(null), depth([[[]]]), kind("a"), kind(1), decimal(120));
  console.log(early(1), hoisted(1), isMain(main), size("four"));
  try {
    last(undefined as unknown as string[]);
  } catch (error) {
    console.log((error as Error).name);
  }
  let order = "";
  const note = (name: string, value: unknown[]): unknown[] => ((order += name), value);
  console.log(makePair(note("a", [1]), last(note("b", [note("c", [])]))), order);
}
