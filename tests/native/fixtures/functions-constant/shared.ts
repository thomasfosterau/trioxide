export const area = (width: number, height: number) => width * (height ?? 10);
export const twice = (f: (a: number, b: number) => number) => (a: number, b: number) =>
  f(f(a, b), b);
export const half = (n: number) => n / 2;
export const held = { half };
export const countdown = (n: number): string => (n > 0 ? `${n} ${countdown(n - 1)}` : "end");
