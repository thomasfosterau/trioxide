import { late, other } from './second.js';
import './third.js';

export const early = other(1);
export const area = (it: { side: number }) => it.side + late;
export const sizes = function (sides: number[]) {
  return sides.map((side) => area({ side })).join();
};
const own = (n: number) => n * 2;
// Hoisted, so that it can run before `own` has its value.
export function through(n: number) {
  return own(n);
}
