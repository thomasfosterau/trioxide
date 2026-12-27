function show(...a: unknown[]) { console.log(...a); }
export function main() {
  const a: number[] = [1, 2]; a.length = 4; for (const x of a) show(x % 2, x);
  const b: number[] = [1, 2]; b[5] = 7; for (const x of b) show(x % 2, x);
  const c: number[] = new Array(3); c[1] = 4; for (const x of c) show(x % 2, x);
  for (const [i, x] of c.entries()) show(i, x % 2, x);
  const d: (number | undefined)[] = [1, undefined, 3]; for (const x of d) show(x, x === undefined ? 'no' : x % 2);
  const e = [5, 6, -7, -4]; for (let x of e) { x += 3; show(x, x % 2, () => x); }
  const f = [0, -0, 3]; for (const x of f) show(Object.is(x, -0), x % 2);
  const g = [1, 2, 3, 4]; const fs: (() => number)[] = []; for (const x of g) { fs.push(() => x * 2); if (x === 2) g.pop(); } show(fs.map((h) => h()));
  for (let x of [2147483647, 5]) { x = x + 1; show(x, x % 7); }
  let sum = 0; for (const [i, x] of g.entries()) sum += i * (x % 2); show(sum);
  const zero = f.length - 3;
  const stack = [9, -8, 0, -3, 6];
  while (stack.length > 0) {
    const x = stack.pop()!;
    show(x % 2, x % 3, x % -2, x % zero, Object.is(x % 2, -0));
    if (x === 9) stack.push(x >> 1);
    if (x === 4) break;
  }
  show(stack.pop()! % 2, g[0] % 2, g[99] % 2, g[1] % zero);
}
