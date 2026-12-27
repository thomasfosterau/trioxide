import { main } from "./input.js";

// `input.ts` calls these while this module hasn't run.
export const early = (n: number): number => n + 1;
export function hoisted(n: number): number {
  return n - 1;
}
export const isMain = (value: unknown): boolean => value === main;
