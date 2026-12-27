// Functions that can't throw return their value, not a completion.
type Shape = { kind: 'circle'; r: number } | { kind: 'rect'; w: number; h: number };

export function area(s: Shape): number {
  if (s.kind === 'circle') {
    const squared = s.r * s.r;
    return squared * 3;
  }
  return s.w * s.h;
}

// It calls only such functions, also from a closure.
export function difference(a: Shape, b: Shape, scales: number[]): number {
  const between = area(a) - area(b);
  let total = 0;
  scales.forEach((it) => {
    total += area(a) * it;
  });
  return total + between;
}

// This one could use up the stack, and this one throws.
export function halvings(n: number): number {
  return n < 1 ? 0 : 1 + halvings(n / 2);
}
export function checked(s: Shape): number {
  if (area(s) < 0) throw new RangeError('negative');
  return area(s);
}

export function main(): string {
  const first: Shape = { kind: 'circle', r: 2 };
  const second: Shape = { kind: 'rect', w: 3, h: 4 };
  return [area(first), difference(first, second, [1, 2]), halvings(9), checked(second)].join();
}
