import { early, show } from "./input.js";

export var name: string | undefined = "cycle";

// The other module has not run yet.
export const before = show(3);

export function nameNow(): string {
  return `name is ${name} ${typeof name}, early ${typeof early}`;
}

export function half(n: number): number {
  return Math.floor(n / 2);
}
