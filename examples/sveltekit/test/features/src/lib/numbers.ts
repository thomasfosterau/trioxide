// The only callers trioxide's analysis sees pass integers.
export function half(value: number): number {
  return value / 2;
}

export function add(a: number, b: number): number {
  return a + b;
}

export function isEven(value: number): boolean {
  return value % 2 === 0;
}

export function sum(): number {
  let total = 0;
  for (const value of [1, 2, 3]) total = add(total, value);
  return total + half(4);
}
