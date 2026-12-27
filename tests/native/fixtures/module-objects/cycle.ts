import * as other from './cycle-other.js';

export function size(it: { side: number }): number {
  return it.side > 9 ? other.shrink(it) : it.side ** 2;
}
export const early = (() => {
  try {
    return other.late;
  } catch (error) {
    return String(error);
  }
})();
export const unknown = [0, 1, 2, 3, 4].map(() => {
  try {
    return (Object(other) as { late: unknown }).late;
  } catch (error) {
    return String(error);
  }
});
export const area = (side: number) => size({ side }) + other.late;
