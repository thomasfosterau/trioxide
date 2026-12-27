export type OneOrMany<T> = T | readonly T[];

export function toArray<T>(value: T | T[]): T[] {
  return Array.isArray(value) ? value : [value];
}
export const size = (value: OneOrMany<string>, more?: OneOrMany<number>): number => {
  const count = more === undefined ? 0 : Array.isArray(more) ? more.length : 1;
  return (Array.isArray(value) ? value.length : -1) * 100 + count;
};
export default function first(value: number | number[]) {
  return Array.isArray(value) ? value[0] : value;
}
// Several signatures.
export function wrap(value: string): string;
export function wrap(value: string[]): string[];
export function wrap(value: string | string[]): string | string[] {
  return Array.isArray(value) ? value.map((it) => `<${it}>`) : `<${value}>`;
}
