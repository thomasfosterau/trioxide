// A module gets `Array` from the keys of a map and changes what arrays inherit.
import { patch } from "./patch.js";

const kinds = new Map<Function, unknown>();

function note(it: object): void {
  kinds.set(it.constructor, it);
}

class Point {
  constructor(readonly x: number) {}
}

export function main(): void {
  note([1]);
  note(new Point(1));
  const list: number[] = [1];
  list.push(2);
  console.log(list, Array.of(1, 2));
  for (const kind of kinds.keys()) if (kind !== Point) patch(kind);
  list.push(3);
  console.log(list, Array.of(1, 2));
}

main();
