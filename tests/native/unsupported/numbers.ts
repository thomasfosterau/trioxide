export function sum(xs: number[]): number {
  let total = 0;
  for (const x of xs) total += x;
  return total;
}

export function shout(text: string): string {
  return text.toUpperCase();
}

export function double(n: number): number {
  return n * 2;
}

console.log("a side effect");
