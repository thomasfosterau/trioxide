export const shared = new Uint16Array([1, 2, 3, 5, 8, 13, 21]);
export const counts = new Uint32Array(4);
export let limit = 3;
const weights = new Float32Array([0.5, 0.25]);
export function total(): number {
  limit++;
  let sum = 0;
  for (let i = 0; i < weights.length; i++) sum += weights[i]! * limit;
  return sum;
}
