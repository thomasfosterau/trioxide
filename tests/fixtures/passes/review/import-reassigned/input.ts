// The module that exports `current` assigns it, so a read of it can't move past a call.
import { current, fixed, replace } from "./state.js";

function walk(): number {
  let total = 0;
  for (const item of current.list) total += item;
  for (const item of [current][0]!.list) {
    if (total < 20) replace(item + 5);
    total += item;
  }
  return total;
}

function lengths(): number {
  let count = 0;
  for (let i = 0; i < current.list.length; i++) {
    if (count === 0) replace(4);
    count++;
  }
  return count;
}

export function main() {
  const later = (state: { value: number }, old: number) => state.value * 100 + old + current.value;
  const same = (state: { value: number }, old: number) => state.value * 100 + old;
  const moved = later(current, replace(2));
  const kept = same(fixed, replace(3));
  return [moved, kept, walk(), lengths(), current.value];
}
