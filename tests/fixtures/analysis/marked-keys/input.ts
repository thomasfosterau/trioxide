// What `trioxide` writes into native programs: the calls are their second argument.
export function siftDown(list: number[]) {
  const heap = list.slice();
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
  return trioxide$declared("n", sum, "trioxide$end");
}
