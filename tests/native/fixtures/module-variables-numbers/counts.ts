/** Read by another module while this one changes it. */
export let shared = 1n;
let calls = 0;
export function bump(): number {
  shared = BigInt.asUintN(64, shared * 3n);
  return ++calls;
}
