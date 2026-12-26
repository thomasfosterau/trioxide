export let current = { list: [1, 2], value: 1 };
export const fixed = { list: [3], value: 5 };

export function replace(value: number): number {
  const old = current.value;
  current = { list: [value, value, value], value };
  return old;
}
