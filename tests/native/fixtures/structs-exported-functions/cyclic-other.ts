import { even } from './cyclic.js';

export const odd = (n: number): boolean => n !== 0 && even(n - 1);
export const first = (() => {
  try {
    return String(even(0));
  } catch (error) {
    return String(error);
  }
})();
