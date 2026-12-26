import * as halves from './halves.js';

export function size(it: { side: number }): number {
  return it.side > 9 ? halves.half(it.side) : it.side ** 2;
}
export default halves;
