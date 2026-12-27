// What `trioxide` writes into native programs: the calls are their second argument.
import "./marks.js";

declare function trioxide$writes(what: string, key: number): number;
declare function trioxide$declared(type: string, value: number, end: string): number;

function siftDown(size: number) {
  const heap: number[] = [];
  for (let k = size; k > 0; k--) heap.push(k);
  let i = 0;
  for (;;) {
    const child = 2 * i + 1;
    if (child >= heap.length) break;
    heap[trioxide$writes("#", i)] = heap[child];
    i = child;
  }
  const counts = [3, 1, 2];
  let sum = 0;
  for (let j = 0; j < counts.length; j++) {
    counts[trioxide$writes("#", j)] = j;
    sum += counts[j];
  }
  return trioxide$declared("n", sum + heap[0], "trioxide$end");
}

export function main() {
  console.log(siftDown(9), siftDown(2));
}
