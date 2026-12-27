export function one(value: number | number[]): number {
  return Array.isArray(value) ? value.length : value;
}
