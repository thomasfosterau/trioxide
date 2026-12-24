// Exports that other modules get in different ways, and some that none gets.
import { counted, count, Renamed as Named } from './named.js';
import * as whole from './whole.js';
import fallback, { starred, viaStar } from './barrel.js';

// Exported, but nothing imports it.
export class Local {
  value = 1;
  next: Local | null = null;
}

export let total = 0;

export function add(amount: number): number {
  total += amount;
  return total;
}

export function main(): void {
  const first = new Local();
  first.next = new Local();
  first.next.value = 4;
  console.log(add(first.value), add(first.next.value), total);

  counted();
  counted();
  console.log(count, new Named('x').name);

  console.log(Object.keys(whole), new whole.Whole().size, whole.list.length);
  whole.grow();
  console.log(whole.list, whole.level);

  console.log(fallback(), starred.name, viaStar());
}
