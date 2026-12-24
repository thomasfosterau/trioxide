let calls = 0;

/** Counts its calls, which each thread does on its own. */
export function add(a: number, b: number) {
  calls += 1;
  return `${a + b} after ${calls}`;
}
